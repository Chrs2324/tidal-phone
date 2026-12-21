//! Signing in to TIDAL with the official OAuth 2.1 flow (authorization code + PKCE), as
//! developer.tidal.com describes it. The player's own client is not used: the user registers an
//! app of their own and puts its Client ID (and Secret) in config.json.
//!
//! Tokens are kept in %LOCALAPPDATA%\tidal-phone\auth.bin, encrypted for this Windows user.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::store::{b64url, data_dir, dec, enc, now_s, random_bytes};
use crate::winutil;

pub const AUTHORIZE_URL: &str = "https://login.tidal.com/authorize";
pub const TOKEN_URL: &str = "https://auth.tidal.com/v1/oauth2/token";
/// What the app reads: the account (country), My Collection, the user's playlists, search,
/// personal mixes. Nothing that writes.
pub const SCOPES: &str = "user.read collection.read playlists.read search.read recommendations.read";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub client_id: String,
    pub client_secret: String,
    /// The port of http://localhost:<port>/callback, the redirect URI registered with TIDAL.
    pub redirect_port: u16,
    /// Push TIDAL's window back down when a link brings it up during the game.
    pub keep_tidal_minimized: bool,
    /// Used when the account's country is not known yet (ISO 3166-1 alpha-2).
    pub country: String,
    /// The scopes asked for at sign-in. Each must be enabled for the app on developer.tidal.com,
    /// or TIDAL's login page fails (error 1002). Empty = all of SCOPES.
    pub scopes: String,
    /// When TIDAL pauses by itself during the game: any of "pause" (the game is paused),
    /// "radio" (the car radio or headphones play) and "missions" (a story mission or a
    /// cutscene). Empty = never.
    pub pause_for: String,
    /// Play again when what paused TIDAL is over (only what this paused).
    pub resume_after: bool,
    /// Pause TIDAL when the game closes (or crashes).
    pub pause_when_game_closes: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { client_id: String::new(), client_secret: String::new(), redirect_port: 47823, keep_tidal_minimized: true, country: String::new(), scopes: String::new(), pause_for: "pause radio missions".into(), resume_after: true, pause_when_game_closes: true }
    }
}

impl Config {
    /// pause_for as game::R_* bits.
    pub fn pause_reasons(&self) -> u32 {
        let mut r = 0;
        for w in self.pause_for.to_ascii_lowercase().replace(',', " ").split_whitespace() {
            r |= match w {
                "pause" | "paused" => crate::game::R_PAUSED,
                "radio" | "headphones" => crate::game::R_RADIO,
                "mission" | "missions" | "cutscene" | "cutscenes" => crate::game::R_MISSION,
                _ => 0,
            };
        }
        r
    }

    pub fn path(dir: &Path) -> PathBuf {
        dir.join("config.json")
    }

    /// Reads config.json beside the bridge, writing a blank one when there is none.
    pub fn load(dir: &Path) -> Self {
        let p = Self::path(dir);
        match std::fs::read_to_string(&p) {
            Ok(t) => serde_json::from_str(t.trim_start_matches('\u{feff}')).unwrap_or_else(|e| {
                crate::log(format!("config.json is not valid JSON ({e}); using defaults"));
                Self::default()
            }),
            Err(_) => {
                let c = Self::default();
                let _ = std::fs::write(&p, serde_json::to_string_pretty(&c).unwrap());
                c
            }
        }
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://localhost:{}/callback", self.redirect_port)
    }

    /// The configured scopes, space-separated; all of SCOPES when none are set.
    pub fn scopes(&self) -> String {
        let s = self.scopes.replace(',', " ").split_whitespace().collect::<Vec<_>>().join(" ");
        if s.is_empty() { SCOPES.to_string() } else { s }
    }

    pub fn configured(&self) -> bool {
        !self.client_id.trim().is_empty()
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Unix seconds.
    pub expires_at: u64,
    pub scope: String,
    pub user_id: Option<String>,
    pub country: Option<String>,
    pub username: Option<String>,
    /// The Client ID these tokens belong to: other ids' tokens are not used.
    pub client_id: String,
}

fn token_path() -> PathBuf {
    data_dir().join("auth.bin")
}

pub fn load_tokens(cfg: &Config) -> Option<Tokens> {
    let raw = std::fs::read(token_path()).ok()?;
    let plain = winutil::unprotect(&raw).ok()?;
    let t: Tokens = serde_json::from_slice(&plain).ok()?;
    (t.client_id == cfg.client_id.trim()).then_some(t)
}

pub fn save_tokens(t: &Tokens) -> Result<(), String> {
    let plain = serde_json::to_vec(t).map_err(|e| e.to_string())?;
    let sealed = winutil::protect(&plain)?;
    crate::store::write_atomic(&token_path(), &sealed).map_err(|e| e.to_string())
}

pub fn forget_tokens() {
    let _ = std::fs::remove_file(token_path());
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).user_agent("tidal-phone/0.1").build()
}

/// Posts a token request; with `secret` the client also authenticates with its secret.
fn token_request(cfg: &Config, form: &[(&str, &str)], secret: bool) -> Result<Value, String> {
    let mut req = agent().post(TOKEN_URL);
    if secret && !cfg.client_secret.trim().is_empty() {
        use base64::Engine;
        let basic = base64::engine::general_purpose::STANDARD
            .encode(format!("{}:{}", cfg.client_id.trim(), cfg.client_secret.trim()));
        req = req.set("Authorization", &format!("Basic {basic}"));
    }
    match req.send_form(form) {
        Ok(r) => r.into_string().map_err(|e| e.to_string()).and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string())),
        Err(ureq::Error::Status(code, r)) => {
            let body = r.into_string().unwrap_or_default();
            Err(format!("TIDAL refused the sign-in ({code}): {}", body.chars().take(300).collect::<String>()))
        }
        Err(e) => Err(format!("could not reach TIDAL: {e}")),
    }
}

/// A token request as a public PKCE client first, then with the secret if TIDAL asks for it.
fn token_request_any(cfg: &Config, form: &[(&str, &str)]) -> Result<Value, String> {
    match token_request(cfg, form, false) {
        Ok(v) => Ok(v),
        Err(e) if !cfg.client_secret.trim().is_empty() && (e.contains("(401)") || e.contains("invalid_client")) => {
            token_request(cfg, form, true)
        }
        Err(e) => Err(e),
    }
}

fn tokens_from(cfg: &Config, v: &Value, old_refresh: Option<String>) -> Result<Tokens, String> {
    let access = v["access_token"].as_str().ok_or("TIDAL sent no access token")?.to_string();
    let expires_in = v["expires_in"].as_u64().unwrap_or(3600);
    Ok(Tokens {
        access_token: access,
        refresh_token: v["refresh_token"].as_str().map(str::to_string).or(old_refresh),
        expires_at: now_s() + expires_in,
        scope: v["scope"].as_str().map(str::to_string).unwrap_or_else(|| cfg.scopes()),
        user_id: v["user_id"].as_u64().map(|n| n.to_string()).or_else(|| v["user_id"].as_str().map(str::to_string)),
        country: None,
        username: None,
        client_id: cfg.client_id.trim().to_string(),
    })
}

pub fn refresh(cfg: &Config, t: &Tokens) -> Result<Tokens, String> {
    let rt = t.refresh_token.clone().ok_or("the sign-in has expired: sign in again on the PC")?;
    let v = token_request_any(cfg, &[
        ("grant_type", "refresh_token"),
        ("client_id", cfg.client_id.trim()),
        ("refresh_token", &rt),
    ])?;
    let mut n = tokens_from(cfg, &v, Some(rt))?;
    n.user_id = n.user_id.or(t.user_id.clone());
    n.country = t.country.clone();
    n.username = t.username.clone();
    Ok(n)
}

/// An app token (client credentials), for catalog look-ups when the app has a secret.
pub fn client_token(cfg: &Config) -> Result<(String, u64), String> {
    let v = token_request(cfg, &[("grant_type", "client_credentials")], true)?;
    let access = v["access_token"].as_str().ok_or("TIDAL sent no app token")?.to_string();
    Ok((access, now_s() + v["expires_in"].as_u64().unwrap_or(3600)))
}

/// Accepts one HTTP request on either loopback listener (localhost may be ::1 or 127.0.0.1).
fn accept_any(listeners: &[TcpListener], until: Instant) -> Option<TcpStream> {
    while Instant::now() < until {
        for l in listeners {
            if let Ok((s, _)) = l.accept() {
                let _ = s.set_nonblocking(false);
                return Some(s);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

fn respond(mut s: TcpStream, status: &str, body: &str) {
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>TIDAL phone</title>\
         <body style=\"background:#000;color:#fff;font:18px system-ui;display:grid;place-items:center;height:90vh\">\
         <div style=\"max-width:520px;text-align:center\">{body}</div>"
    );
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
        page.len()
    );
}

/// The whole sign-in: opens TIDAL's login page in the browser, waits for the redirect to
/// http://localhost:<port>/callback, trades the code for tokens and reads the account.
pub fn login(cfg: &Config) -> Result<Tokens, String> {
    if !cfg.configured() {
        return Err("config.json has no client_id yet (see README.txt)".into());
    }
    let verifier = b64url(&random_bytes(48));
    let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
    let state = b64url(&random_bytes(16));
    let redirect = cfg.redirect_uri();
    let scopes = cfg.scopes();

    let mut listeners = Vec::new();
    for addr in [format!("127.0.0.1:{}", cfg.redirect_port), format!("[::1]:{}", cfg.redirect_port)] {
        if let Ok(l) = TcpListener::bind(&addr) {
            let _ = l.set_nonblocking(true);
            listeners.push(l);
        }
    }
    if listeners.is_empty() {
        return Err(format!("port {} is busy: close what uses it or change redirect_port", cfg.redirect_port));
    }

    let url = format!(
        "{AUTHORIZE_URL}?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge_method=S256&code_challenge={}&state={}",
        enc(cfg.client_id.trim()),
        enc(&redirect),
        enc(&scopes),
        challenge,
        state
    );
    println!("Opening TIDAL's sign-in page in your browser.\nIf it does not open, copy this into the browser:\n\n{url}\n");
    println!(
        "If TIDAL shows \"Something went wrong\" with a code like 1002, your app on developer.tidal.com\n\
         is not set up for this sign-in yet. Open the app's settings there and check:\n  \
         - Redirect URIs has exactly: {redirect}\n  \
         - these scopes are enabled: {scopes}\n\
         Save, wait a minute, then run this again. (If a scope can't be enabled there, remove it\n\
         from \"scopes\" in config.json.) This window keeps waiting for 10 minutes.\n"
    );
    let _ = winutil::shell_open(&url);

    let until = Instant::now() + Duration::from_secs(600);
    let code = loop {
        let Some(mut s) = accept_any(&listeners, until) else {
            return Err("no answer from the browser within 10 minutes".into());
        };
        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = vec![0u8; 8192];
        let n = s.read(&mut buf).unwrap_or(0);
        let req = String::from_utf8_lossy(&buf[..n]).to_string();
        let target = req.split_whitespace().nth(1).unwrap_or("").to_string();
        let Some(query) = target.strip_prefix("/callback?") else {
            respond(s, "404 Not Found", "Nothing here.");
            continue;
        };
        let mut got_code = None;
        let mut got_state = None;
        let mut error = None;
        for pair in query.split('&') {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            match k {
                "code" => got_code = Some(dec(v)),
                "state" => got_state = Some(dec(v)),
                "error" | "error_description" => error = Some(dec(v)),
                _ => {}
            }
        }
        if let Some(e) = error {
            respond(s, "200 OK", &format!("<h2>Sign-in failed</h2><p>{}</p>", html_escape(&e)));
            return Err(format!("TIDAL said: {e}"));
        }
        if got_state.as_deref() != Some(state.as_str()) {
            respond(s, "400 Bad Request", "<h2>That sign-in link is stale.</h2><p>Start the sign-in again.</p>");
            continue;
        }
        match got_code {
            Some(c) => {
                respond(s, "200 OK", "<h2>Signed in to TIDAL</h2><p>You can close this tab and go back to the game.</p>");
                break c;
            }
            None => respond(s, "400 Bad Request", "<h2>No code in the answer.</h2>"),
        }
    };

    let v = token_request_any(cfg, &[
        ("grant_type", "authorization_code"),
        ("client_id", cfg.client_id.trim()),
        ("code", &code),
        ("redirect_uri", &redirect),
        ("code_verifier", &verifier),
    ])?;
    let mut t = tokens_from(cfg, &v, None)?;
    // Who and where: the country decides what the catalog shows.
    if let Ok(me) = crate::api::raw_get(&agent(), "/users/me", &t.access_token) {
        let a = &me["data"]["attributes"];
        t.user_id = me["data"]["id"].as_str().map(str::to_string).or(t.user_id);
        t.country = a["country"].as_str().map(str::to_string);
        t.username = a["username"].as_str().or(a["firstName"].as_str()).map(str::to_string);
    }
    save_tokens(&t)?;
    Ok(t)
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
