//! tidal-phone-bridge: the PC side of the TIDAL app on the GTA VI phone.
//!
//!   tidal-phone-bridge run [--live <dir>] [--pid <game pid>]   serve the phone app (the plugin starts this)
//!   tidal-phone-bridge login                                   sign in to TIDAL in the browser
//!   tidal-phone-bridge logout                                  forget the sign-in
//!   tidal-phone-bridge status                                  what the bridge sees now
//!   tidal-phone-bridge probe <playlists|albums|artists|tracks|mixes|search:<text>|raw:<path>|rawuser:<path>|cover:<title>|<artist>|<album>>
//!   tidal-phone-bridge keys --pid <game pid>                   only the keyboard hook (keys.rs), for tests
//!
//! Music plays in the TIDAL desktop app, signed in to the user's own account: the phone asks for
//! an album, playlist, mix or artist and the bridge opens TIDAL's own `tidal://...?play=true`
//! link, which starts it. Play / pause / skip and what is playing go through Windows' media
//! controls. Lists and search come from the official TIDAL API with the user's own sign-in.

mod api;
mod auth;
mod game;
mod keys;
mod smtc;
mod store;
mod winutil;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::api::Api;
use crate::auth::Config;
use crate::store::{CmdReader, now_ms, write_atomic};

static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

fn log_line(m: String) {
    log(m);
}

/// Only the keyboard hook, until the game with this pid is gone (the plugin's tests run this).
fn cmd_keys(args: &[String]) -> i32 {
    let pid = args.iter().position(|a| a == "--pid").and_then(|i| args.get(i + 1)).and_then(|p| p.parse().ok());
    let Some(pid) = pid else {
        println!("usage: tidal-phone-bridge keys --pid <game pid>");
        return 2;
    };
    keys::start(pid, |m| println!("{m}"));
    while winutil::alive(pid) {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    0
}

pub fn log(m: impl AsRef<str>) {
    let line = format!("{} {}\n", now_ms(), m.as_ref());
    eprint!("{line}");
    if let Some(f) = LOG.lock().unwrap().as_mut() {
        let _ = f.write_all(line.as_bytes());
        let _ = f.flush();
    }
}

fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = exe_dir();
    let code = match args.first().map(String::as_str) {
        Some("run") => run(&dir, &args[1..]),
        Some("login") => cmd_login(&dir),
        Some("logout") => {
            auth::forget_tokens();
            println!("Signed out of TIDAL on this PC.");
            0
        }
        Some("status") => cmd_status(&dir),
        Some("probe") => cmd_probe(&dir, args.get(1).map(String::as_str).unwrap_or("playlists")),
        Some("keys") => cmd_keys(&args[1..]),
        _ => {
            println!("usage: tidal-phone-bridge run|login|logout|status|probe <what>");
            2
        }
    };
    std::process::exit(code);
}

fn com_init() {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn cmd_login(dir: &Path) -> i32 {
    com_init();
    let cfg = Config::load(dir);
    if !cfg.configured() {
        println!("Before signing in, put your TIDAL app's Client ID in:\n  {}\n(see README.txt).", Config::path(dir).display());
        return 1;
    }
    println!("Redirect URI this uses (register it in your app on developer.tidal.com): {}", cfg.redirect_uri());
    match auth::login(&cfg) {
        Ok(t) => {
            println!(
                "Signed in to TIDAL{}{}.",
                t.username.as_deref().map(|n| format!(" as {n}")).unwrap_or_default(),
                t.country.as_deref().map(|c| format!(" ({c})")).unwrap_or_default()
            );
            println!("The phone app picks this up by itself, even while the game runs.");
            0
        }
        Err(e) => {
            println!("Sign-in failed: {e}");
            1
        }
    }
}

fn cmd_status(dir: &Path) -> i32 {
    com_init();
    let cfg = Config::load(dir);
    let api = Api::new(cfg.clone());
    println!("config: {} (client id {})", Config::path(dir).display(), if cfg.configured() { "set" } else { "MISSING" });
    println!("auth: {}", api.status_json());
    println!("TIDAL running: {}", winutil::tidal_running());
    match smtc::Smtc::new() {
        Ok(s) => {
            let (np, thumb) = s.snapshot();
            println!("now playing: {}", serde_json::to_string_pretty(&np).unwrap());
            if let Some(t) = thumb {
                println!("cover: {} bytes", smtc::read_thumb(&t).map_or(0, |b| b.len()));
            }
        }
        Err(e) => println!("media controls unavailable: {e}"),
    }
    0
}

fn cmd_probe(dir: &Path, what: &str) -> i32 {
    com_init();
    let api = Api::new(Config::load(dir));
    // A token refresh here could leave the game's bridge with a refresh token TIDAL no longer
    // takes: when that bridge runs, only probe with a token that needs none.
    let others = winutil::pids_named("tidal-phone-bridge.exe").into_iter().filter(|&p| p != std::process::id()).count();
    if others > 0 && api.token_secs_left().is_some_and(|s| s < 300) {
        println!("the sign-in needs a refresh and the game's bridge is running: probe again after the game closes");
        return 1;
    }
    if let Some(names) = what.strip_prefix("cover:") {
        // cover:<title>|<artist>|<album>, as Windows' media controls give them
        let p: Vec<&str> = names.split('|').collect();
        let (t, a, al) = (p.first().copied().unwrap_or(""), p.get(1).copied().unwrap_or(""), p.get(2).copied().unwrap_or(""));
        let t0 = Instant::now();
        let url = api.playing_cover_url(t, a, al, api::BIG_MIN);
        let bytes = url.as_deref().and_then(|u| api.cover_bytes(u));
        println!("{:?} | {} bytes | {:.1} s", url, bytes.map_or(0, |b| b.len()), t0.elapsed().as_secs_f32());
        return if url.is_some() { 0 } else { 1 };
    }
    for (prefix, user) in [("raw:", false), ("rawuser:", true)] {
        if let Some(path) = what.strip_prefix(prefix) {
            return match api.raw(path, user) {
                Ok(v) => {
                    println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
                    0
                }
                Err(e) => {
                    println!("failed: {e}");
                    1
                }
            };
        }
    }
    let t0 = Instant::now();
    let r = match what.strip_prefix("search:") {
        Some(q) => api.search(q),
        None => api.list(what),
    };
    match r {
        Ok(sections) => {
            for s in &sections {
                println!("== {} ({} rows)", s.title, s.rows.len());
                for r in &s.rows {
                    println!(
                        "  {:8} {:40} {} | {} | art {}",
                        r.kind,
                        r.id,
                        r.title,
                        r.sub,
                        r.art.as_ref().map_or("none".into(), |a| format!("{} chars", a.len()))
                    );
                }
            }
            println!("{:.1} s", t0.elapsed().as_secs_f32());
            0
        }
        Err(e) => {
            println!("failed: {e}");
            1
        }
    }
}

/// What the page sees in state.json.
#[derive(Default)]
struct Shared {
    np: smtc::NowPlaying,
    tidal_running: bool,
    busy: Option<String>,
    resp_seq: u64,
    msg: Option<(String, u64)>,
    signing_in: bool,
}

struct Ctx {
    live: PathBuf,
    game_pid: Option<u32>,
    shared: Mutex<Shared>,
    api: Api,
}

impl Ctx {
    fn say(&self, text: impl Into<String>) {
        let text = text.into();
        log(format!("say: {text}"));
        self.shared.lock().unwrap().msg = Some((text, now_ms()));
    }

    fn respond(&self, v: Value) {
        if let Err(e) = write_atomic(&self.live.join("resp.json"), v.to_string().as_bytes()) {
            log(format!("could not write resp.json: {e}"));
        }
        self.shared.lock().unwrap().resp_seq = v["id"].as_u64().unwrap_or(0);
    }
}

fn run(dir: &Path, args: &[String]) -> i32 {
    let mut live = dir.join("live");
    let mut game_pid = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--live" => live = it.next().map(PathBuf::from).unwrap_or(live),
            "--pid" => game_pid = it.next().and_then(|p| p.parse().ok()),
            other => log(format!("unknown argument {other}")),
        }
    }
    let _ = std::fs::create_dir_all(&live);
    let log_path = dir.join("bridge.log");
    let _ = std::fs::rename(&log_path, dir.join("bridge.prev.log"));
    *LOG.lock().unwrap() = std::fs::File::create(&log_path).ok();
    log(format!("tidal-phone-bridge {} started; live {} game pid {:?}", env!("CARGO_PKG_VERSION"), live.display(), game_pid));

    // One bridge at a time (the game may be restarted while an old one still runs down).
    let _single = single_instance();
    if _single.is_none() {
        log("another bridge is running; leaving");
        return 0;
    }
    // Typing a search on the PC keyboard: the hook that keeps those keys from the game.
    if let Some(pid) = game_pid {
        keys::start(pid, log_line);
    }

    // The game going (closed, crashed, or its plugin stopping): pause TIDAL, then leave. Should
    // anything here hang, this thread ends the bridge a little later anyway.
    let game_end = game_pid.map(winutil::GameEnd::open);
    if let Some(pid) = game_pid {
        std::thread::spawn(move || {
            winutil::GameEnd::open(pid).wait();
            std::thread::sleep(Duration::from_secs(10));
            log("the game is gone and the bridge did not leave in 10 s: leaving now");
            std::process::exit(0);
        });
    }

    com_init();
    let cfg = Config::load(dir);
    if !cfg.configured() {
        log("config.json has no client_id: library and search are off until it does");
    }
    let ctx = Arc::new(Ctx { live: live.clone(), game_pid, shared: Mutex::new(Shared::default()), api: Api::new(cfg) });
    let _ = std::fs::remove_file(live.join("resp.json"));
    let mut cmds = match CmdReader::new(live.join("cmd.jsonl")) {
        Ok(c) => c,
        Err(e) => {
            log(format!("cannot use {}: {e}", live.display()));
            return 1;
        }
    };

    // Slow work (the API, links) runs on a worker so the buttons stay quick.
    let (tx, rx) = mpsc::channel::<Value>();
    {
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            com_init();
            for c in rx {
                worker(&ctx, c);
            }
        });
    }

    // The now-playing cover from TIDAL's catalog, sharper than the 150 px one Windows' media
    // controls carry: looked up by name on its own thread, newest track only.
    let (hd_ask, hd_jobs) = mpsc::channel::<(String, String, String, String)>(); // track key, title, artist, album
    let (hd_give, hd_got) = mpsc::channel::<(String, Vec<u8>)>(); // track key, picture
    {
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut known: std::collections::HashMap<(String, String, String), Option<String>> = Default::default();
            while let Ok(mut job) = hd_jobs.recv() {
                while let Ok(newer) = hd_jobs.try_recv() {
                    job = newer;
                }
                let (key, title, artist, album) = job;
                // A whole album plays from one cover: look its name up once.
                let k = (artist.clone(), album.clone(), if album.is_empty() { title.clone() } else { String::new() });
                let url = match known.get(&k) {
                    Some(u) => u.clone(),
                    None => {
                        let u = ctx.api.playing_cover_url(&title, &artist, &album, api::BIG_MIN);
                        if u.is_none() {
                            log(format!("no TIDAL cover found for {artist} - {album} / {title}"));
                        }
                        known.insert(k, u.clone());
                        u
                    }
                };
                if let Some(bytes) = url.and_then(|u| ctx.api.cover_bytes(&u)) {
                    let _ = hd_give.send((key, bytes));
                }
            }
        });
    }

    let media = match smtc::Smtc::new() {
        Ok(m) => Some(m),
        Err(e) => {
            log(format!("Windows media controls unavailable: {e}"));
            None
        }
    };
    let mut track_key = String::new(); // the track the cover belongs to
    let mut track_since = Instant::now();
    let mut last_look = Instant::now() - Duration::from_secs(60);
    let mut art_key = String::new(); // the key art.txt was written with (track + picture)
    let mut sharp = false; // this track's art.txt holds the catalog's cover
    let mut last_snap = Instant::now() - Duration::from_secs(10);
    // The game's state (from the plugin) and what it pauses.
    let mut game_state: Option<game::Game> = None;
    let mut last_game = Instant::now() - Duration::from_secs(10);
    let mut last_game_open = Instant::now() - Duration::from_secs(10);
    let mut policy = game::Policy::new();
    let mut settle_until = Instant::now();
    let mut logged_reasons = u32::MAX;
    let mut last_slow = Instant::now() - Duration::from_secs(10);
    let mut last_state = String::new();
    let mut last_write = Instant::now() - Duration::from_secs(10);
    let mut auth_mtime = auth_file_mtime();

    loop {
        if let Some(why) = game_end.as_ref().and_then(winutil::GameEnd::check) {
            log(format!("{why}; leaving"));
            if ctx.api.cfg.pause_when_game_closes {
                if let Some(m) = &media {
                    let (np, _) = m.snapshot();
                    if np.present && (np.status == "playing" || np.status == "changing") {
                        match m.pause() {
                            Ok(()) => log("paused TIDAL (the game closed)"),
                            Err(e) => log(format!("could not pause TIDAL: {e}")),
                        }
                    } else {
                        log(format!("TIDAL is not playing ({}): nothing to pause", np.status));
                    }
                }
            }
            break;
        }
        let mut poke = false;
        for c in cmds.poll() {
            let op = c["op"].as_str().unwrap_or("").to_string();
            log(format!("cmd {op} {}", c["id"]));
            match op.as_str() {
                "toggle" | "next" | "prev" | "shuffle" | "repeat" | "seek" => {
                    let Some(m) = &media else {
                        ctx.say("Windows media controls are not available");
                        continue;
                    };
                    let r = match op.as_str() {
                        "toggle" => m.toggle(),
                        "next" => m.next(),
                        "prev" => m.prev(),
                        "shuffle" => m.set_shuffle(c["on"].as_bool().unwrap_or(true)),
                        "repeat" => m.set_repeat(c["mode"].as_str().unwrap_or("none")),
                        _ => m.seek(c["ms"].as_i64().unwrap_or(0)),
                    };
                    if let Err(e) = r {
                        ctx.say(e);
                    }
                    poke = true;
                }
                "hello" => poke = true,
                _ => {
                    let _ = tx.send(c);
                }
            }
        }

        if let Some(m) = &media {
            if poke || last_snap.elapsed() >= Duration::from_millis(500) {
                last_snap = Instant::now();
                let (np, thumb) = m.snapshot();
                let mut np = np;
                // The cover: TIDAL can hand it over after the title, or first hand over the last
                // track's, so it is read every look for 10 s after a track change and every 5 s
                // after that. The key the page asks for names the track and the picture, so a
                // picture that changes later is new to the page too.
                if np.art != track_key {
                    track_key = np.art.clone();
                    track_since = Instant::now();
                    last_look = Instant::now() - Duration::from_secs(60);
                    sharp = false;
                    if np.present && !np.title.is_empty() && ctx.api.cfg.configured() {
                        let _ = hd_ask.send((track_key.clone(), np.title.clone(), np.artist.clone(), np.album.clone()));
                    }
                }
                while let Ok((key, bytes)) = hd_got.try_recv() {
                    if key == track_key {
                        let k = format!("{}-{:08x}", track_key, smtc::fxhash(&bytes) as u32);
                        let text = format!("{}\n{}", k, smtc::data_url(&bytes));
                        if write_atomic(&live.join("art.txt"), text.as_bytes()).is_ok() {
                            art_key = k;
                            sharp = true;
                        }
                    }
                }
                let every = if track_since.elapsed() < Duration::from_secs(10) { 0 } else { 5000 };
                if np.present && !sharp && last_look.elapsed() >= Duration::from_millis(every) {
                    last_look = Instant::now();
                    if let Some(bytes) = thumb.as_ref().and_then(smtc::read_thumb) {
                        let key = format!("{}-{:08x}", track_key, smtc::fxhash(&bytes) as u32);
                        if key != art_key {
                            let text = format!("{}\n{}", key, smtc::data_url(&bytes));
                            if write_atomic(&live.join("art.txt"), text.as_bytes()).is_ok() {
                                art_key = key;
                            }
                        }
                    }
                }
                // Until this track has a picture the page keeps the placeholder.
                if art_key.starts_with(&track_key) && !track_key.is_empty() {
                    np.art = art_key.clone();
                }
                ctx.shared.lock().unwrap().np = np;
            }
        }

        // Pause TIDAL while the game is paused, its radio plays or a mission runs; play again after.
        if last_game.elapsed() >= Duration::from_millis(200) {
            last_game = Instant::now();
            let want = ctx.api.cfg.pause_reasons();
            if game_state.is_none() && want != 0 && last_game_open.elapsed() >= Duration::from_secs(2) {
                last_game_open = Instant::now();
                if let Some(pid) = game_pid {
                    game_state = game::Game::open(pid);
                    if game_state.is_some() {
                        log(format!("reading the game's state; pausing for: {}", game::describe(want)));
                    }
                }
            }
            if let (Some(g), Some(m)) = (&game_state, &media) {
                match g.read() {
                    None => {
                        log("the game's state is gone (plugin stopped)");
                        game_state = None;
                    }
                    Some(st) if Instant::now() >= settle_until => {
                        let r = game::reasons(&st, want);
                        if r != logged_reasons {
                            log(format!("game: {}", if r == 0 { "nothing to pause for".to_string() } else { game::describe(r) }));
                            logged_reasons = r;
                        }
                        let playing = {
                            let sh = ctx.shared.lock().unwrap();
                            sh.np.present && sh.np.status == "playing"
                        };
                        let act = policy.step(r, playing, ctx.api.cfg.resume_after);
                        let done = match act {
                            game::Act::Pause => Some(("paused", m.pause())),
                            game::Act::Resume => Some(("played", m.play())),
                            game::Act::Nothing => None,
                        };
                        if let Some((what, res)) = done {
                            match res {
                                Ok(()) => log(format!("{what} TIDAL ({})", if r == 0 { "nothing to pause for now".to_string() } else { game::describe(r) })),
                                Err(e) => log(format!("could not have TIDAL {what}: {e}")),
                            }
                            // Windows reports the new state a moment later: wait for it before
                            // judging again, and read it soon.
                            settle_until = Instant::now() + Duration::from_millis(1500);
                            last_snap = Instant::now() - Duration::from_secs(10);
                        }
                    }
                    Some(_) => {}
                }
            }
        }

        if last_slow.elapsed() >= Duration::from_secs(2) {
            last_slow = Instant::now();
            ctx.shared.lock().unwrap().tidal_running = winutil::tidal_running();
            // A sign-in made on the PC while this runs.
            let m = auth_file_mtime();
            if m != auth_mtime {
                auth_mtime = m;
                ctx.api.reload_tokens();
                log(format!("sign-in changed: {}", ctx.api.status_json()));
            }
        }

        // state.json: when something changed, and once a second so the page knows we are here.
        let state = {
            let s = ctx.shared.lock().unwrap();
            let msg = s.msg.as_ref().filter(|(_, at)| now_ms() - at < 6000).map(|(t, at)| json!({"text": t, "at": at}));
            json!({
                "v": 1,
                "np": s.np,
                "tidal": {"running": s.tidal_running},
                "auth": {"signing_in": s.signing_in, "redirect": ctx.api.cfg.redirect_uri()},
                "account": ctx.api.status_json(),
                "busy": s.busy,
                "resp": s.resp_seq,
                "msg": msg,
            })
        };
        let text = state.to_string();
        if text != last_state || last_write.elapsed() >= Duration::from_secs(1) {
            let mut with_time = state;
            with_time["now"] = json!(now_ms());
            if write_atomic(&live.join("state.json"), with_time.to_string().as_bytes()).is_ok() {
                last_state = text;
                last_write = Instant::now();
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    let _ = write_atomic(&live.join("state.json"), json!({"v": 1, "gone": true, "now": now_ms()}).to_string().as_bytes());
    0
}

fn auth_file_mtime() -> Option<std::time::SystemTime> {
    std::fs::metadata(store::data_dir().join("auth.bin")).and_then(|m| m.modified()).ok()
}

/// A named mutex: Some while this is the only bridge.
fn single_instance() -> Option<windows::Win32::Foundation::HANDLE> {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::w;
    unsafe {
        let h = CreateMutexW(None, true, w!("Local\\tidal-phone-bridge")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS { None } else { Some(h) }
    }
}

/// The deep link that makes TIDAL play something.
fn play_link(kind: &str, id: &str) -> Option<String> {
    let path = match kind {
        "album" => "album",
        "playlist" => "playlist",
        "mix" => "mix",
        "artist" => "artist",
        "track" => "track",
        _ => return None,
    };
    let ok = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then(|| format!("tidal://{path}/{id}?play=true"))
}

fn tidal_exe() -> Option<PathBuf> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("TIDAL");
    let stub = base.join("TIDAL.exe");
    stub.is_file().then_some(stub)
}

fn open_in_tidal(ctx: &Ctx, link: &str) -> Result<(), String> {
    let was_running = winutil::tidal_running();
    log(format!("open {link} (TIDAL running: {was_running})"));
    let keep_down = ctx.api.cfg.keep_tidal_minimized && ctx.game_pid.is_some();
    // The game holds its focus while TIDAL takes the link, so TIDAL can't tab out of it.
    let hold = if keep_down { ctx.game_pid.and_then(winutil::hold_focus) } else { None };
    if let Err(e) = winutil::shell_open(link) {
        drop(hold);
        return Err(e);
    }
    if keep_down {
        // A cold start takes a while before its window shows; a running TIDAL shows it at once.
        let how_long = if was_running { Duration::from_secs(4) } else { Duration::from_secs(30) };
        let pid = ctx.game_pid;
        std::thread::spawn(move || {
            let held = hold.is_some();
            let (n, took) = winutil::keep_tidal_down(pid, how_long);
            drop(hold);
            log(format!("kept TIDAL's window down {n} times; focus held: {held}; TIDAL took the focus {took} times"));
        });
    }
    Ok(())
}

fn worker(ctx: &Ctx, c: Value) {
    let id = c["id"].as_u64().unwrap_or(0);
    let op = c["op"].as_str().unwrap_or("");
    let set_busy = |b: Option<String>| ctx.shared.lock().unwrap().busy = b;
    match op {
        "list" | "search" => {
            let what = c["what"].as_str().unwrap_or("playlists").to_string();
            let q = c["q"].as_str().unwrap_or("").to_string();
            set_busy(Some(if op == "search" { format!("Searching \u{201c}{q}\u{201d}") } else { format!("Loading {what}") }));
            let t0 = Instant::now();
            let r = if op == "search" { ctx.api.search(&q) } else { ctx.api.list(&what) };
            set_busy(None);
            match r {
                Ok(sections) => {
                    log(format!("{op} {what}{q}: {} sections in {:.1} s", sections.len(), t0.elapsed().as_secs_f32()));
                    ctx.respond(json!({"id": id, "ok": true, "op": op, "what": what, "q": q, "sections": sections}));
                }
                Err(e) => {
                    log(format!("{op} {what}{q} failed: {e}"));
                    ctx.respond(json!({"id": id, "ok": false, "op": op, "what": what, "q": q, "error": e}));
                }
            }
        }
        "play" => {
            let kind = c["kind"].as_str().unwrap_or("");
            let tid = c["tid"].as_str().unwrap_or("");
            let mut link = None;
            if kind == "track" {
                // A single track: its radio (it starts with the track), else its album.
                if c["mode"].as_str() != Some("album") {
                    set_busy(Some("Starting track radio".into()));
                    link = ctx.api.track_radio(tid).and_then(|m| play_link("mix", &m));
                }
                if link.is_none() {
                    let album = c["album"].as_str().map(str::to_string).or_else(|| ctx.api.track_album(tid));
                    link = album.and_then(|a| play_link("album", &a));
                }
                set_busy(None);
            } else {
                link = play_link(kind, tid);
            }
            match link {
                Some(l) => match open_in_tidal(ctx, &l) {
                    Ok(()) => ctx.say(c["label"].as_str().map_or("Playing on TIDAL".to_string(), |t| format!("Playing {t}"))),
                    Err(e) => ctx.say(e),
                },
                None => ctx.say("TIDAL has no way to start that"),
            }
        }
        "start_tidal" => {
            if winutil::tidal_running() {
                ctx.say("TIDAL is already open");
            } else if let Some(exe) = tidal_exe() {
                let keep_down = ctx.api.cfg.keep_tidal_minimized && ctx.game_pid.is_some();
                let hold = if keep_down { ctx.game_pid.and_then(winutil::hold_focus) } else { None };
                match winutil::shell_open(&exe.to_string_lossy()) {
                    Ok(()) => {
                        ctx.say("Starting TIDAL…");
                        if keep_down {
                            let held = hold.is_some();
                            let (n, took) = winutil::keep_tidal_down(ctx.game_pid, Duration::from_secs(30));
                            log(format!("kept TIDAL's window down {n} times; focus held: {held}; TIDAL took the focus {took} times"));
                        }
                    }
                    Err(e) => ctx.say(e),
                }
                drop(hold);
            } else {
                ctx.say("The TIDAL desktop app is not installed");
            }
        }
        "login" => {
            if !ctx.api.cfg.configured() {
                ctx.say("Add your Client ID to config.json first");
                return;
            }
            ctx.shared.lock().unwrap().signing_in = true;
            ctx.say("TIDAL's sign-in page is open on your PC");
            let r = auth::login(&ctx.api.cfg);
            ctx.shared.lock().unwrap().signing_in = false;
            match r {
                Ok(_) => {
                    ctx.api.reload_tokens();
                    ctx.say("Signed in to TIDAL");
                }
                Err(e) => ctx.say(format!("Sign-in failed: {e}")),
            }
        }
        other => log(format!("unknown op {other}")),
    }
}
