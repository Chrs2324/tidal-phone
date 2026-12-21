//! The TIDAL API (openapi.tidal.com/v2, JSON:API) for the user's collection, mixes and search.
//! Lists come back as rows the phone draws: kind, id, title, subtitle and a small cover as a
//! data URL (covers are cached on disk).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use crate::auth::{self, Config, Tokens};
use crate::smtc::{data_url, fxhash};
use crate::store::{data_dir, enc, now_s};

pub const BASE: &str = "https://openapi.tidal.com/v2";
/// Rows per list: enough to scroll through, small enough to read in one go.
const MAX_ROWS: usize = 60;
/// Covers drawn at 48 CSS px (96 device px): the smallest file at least this wide.
// Row covers show at 48 CSS px on a 2x page (96 px): a 320 px file scaled down looks crisp, where
// TIDAL's 160 px files show their own compression.
const THUMB_MIN: i64 = 192;
/// The now-playing cover shows at 250 CSS px (500 px) on a page 690 px wide: 640 px files.
pub const BIG_MIN: i64 = 600;
/// The smaller row covers (160 px), used from the bottom of a list up when its covers would
/// make the answer too big for phone-kit's file reads (4 MiB).
const SMALL_MIN: i64 = 96;
const ART_BUDGET: usize = 3 << 20;

#[derive(Clone, Debug, Serialize)]
pub struct Row {
    /// album, playlist, mix, artist or track
    pub kind: String,
    pub id: String,
    pub title: String,
    pub sub: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub art: Option<String>,
    /// For tracks: the album, so "Play album" works.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
    #[serde(skip)]
    art_url: Option<String>,
    /// A smaller cover, for when a list's covers would not fit in one answer.
    #[serde(skip)]
    art_small: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Section {
    pub title: String,
    pub rows: Vec<Row>,
}

pub struct Api {
    agent: ureq::Agent,
    pub cfg: Config,
    tokens: Mutex<Option<Tokens>>,
    app_token: Mutex<Option<(String, u64)>>,
    cache: PathBuf,
}

/// GET on the API with a token; JSON:API back.
pub fn raw_get(agent: &ureq::Agent, path: &str, token: &str) -> Result<Value, (u16, String)> {
    let url = if path.starts_with("http") { path.to_string() } else { format!("{BASE}{path}") };
    let mut tries = 0;
    loop {
        tries += 1;
        let r = agent
            .get(&url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Accept", "application/vnd.api+json")
            .call();
        match r {
            Ok(r) => return r.into_string().map_err(|e| (0, e.to_string())).and_then(|s| serde_json::from_str(&s).map_err(|e| (0, e.to_string()))),
            Err(ureq::Error::Status(429, r)) if tries < 3 => {
                let wait = r.header("Retry-After").and_then(|s| s.parse::<u64>().ok()).unwrap_or(1).min(5);
                std::thread::sleep(Duration::from_secs(wait));
            }
            Err(ureq::Error::Status(code, r)) => {
                let body = r.into_string().unwrap_or_default();
                let detail = serde_json::from_str::<Value>(&body)
                    .ok()
                    .and_then(|v| v["errors"][0]["detail"].as_str().map(str::to_string))
                    .unwrap_or_else(|| body.chars().take(200).collect());
                return Err((code, detail));
            }
            Err(e) => return Err((0, format!("could not reach TIDAL: {e}"))),
        }
    }
}

/// Resources of a JSON:API document by (type, id): `data` and `included` together.
struct Doc {
    by_key: HashMap<(String, String), Value>,
}

impl Doc {
    fn new() -> Self {
        Self { by_key: HashMap::new() }
    }

    fn add(&mut self, v: &Value) {
        let mut put = |r: &Value| {
            if let (Some(t), Some(id)) = (r["type"].as_str(), r["id"].as_str()) {
                // Keep the richest copy: one with attributes beats bare linkage. Copies of one
                // resource come from different look-ups with different includes (a track
                // look-up brings its artists without their pictures), so a newer copy keeps the
                // linkage only an older one has.
                let key = (t.to_string(), id.to_string());
                let rich = r.get("attributes").is_some();
                match self.by_key.get_mut(&key) {
                    None => {
                        self.by_key.insert(key, r.clone());
                    }
                    Some(old) if rich => {
                        let mut new = r.clone();
                        if let (Some(old_rels), Some(new_obj)) = (old["relationships"].as_object(), new.as_object_mut()) {
                            let rels = new_obj.entry("relationships").or_insert_with(|| json!({}));
                            if let Some(rels) = rels.as_object_mut() {
                                for (name, rel) in old_rels {
                                    if rel.get("data").is_some() && rels.get(name).is_none_or(|r| r.get("data").is_none()) {
                                        rels.insert(name.clone(), rel.clone());
                                    }
                                }
                            }
                        }
                        *old = new;
                    }
                    Some(_) => {}
                }
            }
        };
        match &v["data"] {
            Value::Array(a) => a.iter().for_each(&mut put),
            o @ Value::Object(_) => put(o),
            _ => {}
        }
        if let Some(a) = v["included"].as_array() {
            a.iter().for_each(put);
        }
    }

    fn get(&self, t: &str, id: &str) -> Option<&Value> {
        self.by_key.get(&(t.to_string(), id.to_string()))
    }

    /// The ids a resource's relationship points at.
    fn rel(&self, r: &Value, name: &str) -> Vec<(String, String)> {
        r["relationships"][name]["data"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| Some((x["type"].as_str()?.to_string(), x["id"].as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The smallest cover file at least THUMB_MIN wide (or the biggest there is).
    fn art_url(&self, r: &Value, rel: &str) -> Option<String> {
        self.art_url_min(r, rel, THUMB_MIN)
    }

    /// The smallest cover file at least `min` wide (or the biggest there is).
    fn art_url_min(&self, r: &Value, rel: &str, min: i64) -> Option<String> {
        for (t, id) in self.rel(r, rel) {
            let Some(art) = self.get(&t, &id) else { continue };
            let Some(files) = art["attributes"]["files"].as_array() else { continue };
            let mut best: Option<(i64, String)> = None;
            let mut biggest: Option<(i64, String)> = None;
            for f in files {
                let w = f["meta"]["width"].as_i64().unwrap_or(0);
                let Some(href) = f["href"].as_str() else { continue };
                if w >= min && best.as_ref().is_none_or(|(bw, _)| w < *bw) {
                    best = Some((w, href.to_string()));
                }
                if biggest.as_ref().is_none_or(|(bw, _)| w > *bw) {
                    biggest = Some((w, href.to_string()));
                }
            }
            if let Some((_, u)) = best.or(biggest) {
                return Some(u);
            }
        }
        None
    }

    fn names(&self, r: &Value, rel: &str) -> String {
        self.rel(r, rel)
            .iter()
            .filter_map(|(t, id)| self.get(t, id)?["attributes"]["name"].as_str().map(str::to_string))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn plural(n: i64, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

impl Api {
    pub fn new(cfg: Config) -> Self {
        let tokens = auth::load_tokens(&cfg);
        let cache = data_dir().join("covers");
        let _ = std::fs::create_dir_all(&cache);
        Self {
            agent: ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).user_agent("tidal-phone/0.1").build(),
            cfg,
            tokens: Mutex::new(tokens),
            app_token: Mutex::new(None),
            cache,
        }
    }

    pub fn signed_in(&self) -> Option<(String, String)> {
        let t = self.tokens.lock().unwrap();
        t.as_ref().map(|t| (t.username.clone().unwrap_or_default(), t.country.clone().unwrap_or_default()))
    }

    /// For `probe raw:` / `probe rawuser:`: one API document as it comes.
    pub fn raw(&self, path: &str, user: bool) -> Result<Value, String> {
        if user { self.user_get(path) } else { self.catalog_get(path) }
    }

    /// Seconds the sign-in's access token has left (None when not signed in).
    pub fn token_secs_left(&self) -> Option<i64> {
        self.tokens.lock().unwrap().as_ref().map(|t| t.expires_at as i64 - now_s() as i64)
    }

    pub fn reload_tokens(&self) {
        *self.tokens.lock().unwrap() = auth::load_tokens(&self.cfg);
    }

    fn country(&self) -> String {
        let t = self.tokens.lock().unwrap();
        t.as_ref()
            .and_then(|t| t.country.clone())
            .filter(|c| !c.is_empty())
            .or_else(|| Some(self.cfg.country.clone()).filter(|c| !c.is_empty()))
            .unwrap_or_else(|| "US".into())
    }

    /// A user token that is good for at least another minute.
    fn user_token(&self) -> Result<String, String> {
        let mut guard = self.tokens.lock().unwrap();
        let t = guard.as_ref().ok_or("not signed in to TIDAL yet")?;
        if t.expires_at > now_s() + 60 {
            return Ok(t.access_token.clone());
        }
        let n = auth::refresh(&self.cfg, t)?;
        let _ = auth::save_tokens(&n);
        let token = n.access_token.clone();
        *guard = Some(n);
        Ok(token)
    }

    fn user_get(&self, path: &str) -> Result<Value, String> {
        let token = self.user_token()?;
        match raw_get(&self.agent, path, &token) {
            Ok(v) => Ok(v),
            Err((401, _)) => {
                // Expired early: refresh once and try again.
                {
                    let mut g = self.tokens.lock().unwrap();
                    if let Some(t) = g.as_mut() {
                        t.expires_at = 0;
                    }
                }
                let token = self.user_token()?;
                raw_get(&self.agent, path, &token).map_err(|(c, m)| status_text(c, &m))
            }
            Err((c, m)) => Err(status_text(c, &m)),
        }
    }

    /// Catalog look-ups: with the app's own token when it has a secret, else the user's.
    fn catalog_get(&self, path: &str) -> Result<Value, String> {
        if !self.cfg.client_secret.trim().is_empty() {
            let token = {
                let mut g = self.app_token.lock().unwrap();
                match g.as_ref() {
                    Some((t, exp)) if *exp > now_s() + 60 => Some(t.clone()),
                    _ => match auth::client_token(&self.cfg) {
                        Ok((t, exp)) => {
                            *g = Some((t.clone(), exp));
                            Some(t)
                        }
                        Err(e) => {
                            crate::log(format!("app token: {e}"));
                            None
                        }
                    },
                }
            };
            if let Some(token) = token {
                match raw_get(&self.agent, path, &token) {
                    Ok(v) => return Ok(v),
                    Err((c, m)) => crate::log(format!("catalog with the app token ({c}): {m}; trying the user's")),
                }
            }
        }
        self.user_get(path)
    }

    /// Follows `links.next` until `max` linkage entries are in. Returns the documents.
    fn pages(&self, first: &str, max: usize, user: bool) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        let mut next = Some(first.to_string());
        let mut count = 0;
        while let Some(path) = next.take() {
            let v = if user { self.user_get(&path)? } else { self.catalog_get(&path)? };
            count += v["data"].as_array().map_or(0, Vec::len);
            next = v["links"]["next"].as_str().map(|n| {
                if n.starts_with('/') { n.to_string() } else { n.trim_start_matches(BASE).to_string() }
            });
            out.push(v);
            if count >= max || out.len() >= 4 {
                break;
            }
        }
        Ok(out)
    }

    /// Batch look-ups of `kind` ids with `include`, 20 at a time, into `doc`.
    fn fill(&self, doc: &mut Doc, kind: &str, ids: &[String], include: &str) {
        let cc = self.country();
        for chunk in ids.chunks(20) {
            let mut q = format!("/{kind}?countryCode={cc}&include={}", enc(include));
            for id in chunk {
                q.push_str(&format!("&filter%5Bid%5D={}", enc(id)));
            }
            let got = if kind == "playlists" { self.user_get(&q) } else { self.catalog_get(&q) };
            match got {
                Ok(v) => doc.add(&v),
                Err(e) => crate::log(format!("look-up {kind}: {e}")),
            }
        }
    }

    /// Rows for resources (type, id) in order, after making sure each has its details and cover.
    fn rows(&self, doc: &mut Doc, refs: &[(String, String)]) -> Vec<Row> {
        let refs: Vec<_> = refs.iter().take(MAX_ROWS).cloned().collect();
        // What still lacks attributes or a cover, by type.
        let mut need: HashMap<&str, Vec<String>> = HashMap::new();
        for (t, id) in &refs {
            let ok = match doc.get(t, id) {
                Some(r) if r.get("attributes").is_some() => match t.as_str() {
                    // Search and the collection send tracks without their album and artist
                    // linkage: without it a track has no cover and no artist line.
                    "tracks" => !doc.rel(r, "albums").is_empty(),
                    _ => {
                        let rel = art_rel(t);
                        rel.is_empty() || doc.art_url(r, rel).is_some()
                    }
                },
                _ => false,
            };
            if !ok {
                if let Some(k) = known_kind(t) {
                    need.entry(k).or_default().push(id.clone());
                }
            }
        }
        for (k, ids) in need {
            let include = match k {
                "albums" => "coverArt,artists",
                "playlists" => "coverArt",
                "artists" => "profileArt",
                "tracks" => "albums,artists",
                _ => "",
            };
            self.fill(doc, k, &ids, include);
        }
        // Tracks show their album's cover: look those albums up too.
        let mut albums = Vec::new();
        for (t, id) in &refs {
            if t == "tracks" {
                if let Some(r) = doc.get(t, id) {
                    for (at, aid) in doc.rel(r, "albums").into_iter().take(1) {
                        let has = doc.get(&at, &aid).is_some_and(|a| doc.art_url(a, "coverArt").is_some());
                        if !has {
                            albums.push(aid);
                        }
                    }
                }
            }
        }
        albums.sort();
        albums.dedup();
        if !albums.is_empty() {
            self.fill(doc, "albums", &albums, "coverArt,artists");
        }

        let mut rows = Vec::new();
        for (t, id) in &refs {
            let Some(r) = doc.get(t, id) else { continue };
            let a = &r["attributes"];
            let row = match t.as_str() {
                "albums" => Row {
                    kind: "album".into(),
                    id: id.clone(),
                    title: title_with_version(a),
                    sub: join_nonempty(&[doc.names(r, "artists"), year(a["releaseDate"].as_str())]),
                    art: None,
                    album: None,
                    explicit: a["explicit"].as_bool().unwrap_or(false),
                    art_url: doc.art_url(r, "coverArt"),
                    art_small: doc.art_url_min(r, "coverArt", SMALL_MIN),
                },
                "playlists" => {
                    let mix = a["playlistType"].as_str() == Some("MIX");
                    let n = a["numberOfItems"].as_i64().unwrap_or(0);
                    Row {
                        kind: if mix { "mix" } else { "playlist" }.into(),
                        id: id.clone(),
                        title: a["name"].as_str().unwrap_or("Playlist").to_string(),
                        sub: if mix {
                            a["description"].as_str().filter(|d| !d.is_empty()).unwrap_or("Mix").to_string()
                        } else {
                            plural(n, "track")
                        },
                        art: None,
                        album: None,
                        explicit: false,
                        art_url: doc.art_url(r, "coverArt"),
                    art_small: doc.art_url_min(r, "coverArt", SMALL_MIN),
                    }
                }
                "artists" => Row {
                    kind: "artist".into(),
                    id: id.clone(),
                    title: a["name"].as_str().unwrap_or("Artist").to_string(),
                    sub: "Artist".into(),
                    art: None,
                    album: None,
                    explicit: false,
                    art_url: doc.art_url(r, "profileArt"),
                    art_small: doc.art_url_min(r, "profileArt", SMALL_MIN),
                },
                "tracks" => {
                    let album = doc.rel(r, "albums").into_iter().next();
                    let al = album.as_ref().and_then(|(at, aid)| doc.get(at, aid));
                    let art_url = al.and_then(|al| doc.art_url(al, "coverArt"));
                    let art_small = al.and_then(|al| doc.art_url_min(al, "coverArt", SMALL_MIN));
                    Row {
                        kind: "track".into(),
                        id: id.clone(),
                        title: title_with_version(a),
                        sub: doc.names(r, "artists"),
                        art: None,
                        album: album.map(|(_, aid)| aid),
                        explicit: a["explicit"].as_bool().unwrap_or(false),
                        art_url,
                        art_small,
                    }
                }
                _ => continue,
            };
            rows.push(row);
        }
        self.load_art(&mut rows);
        rows
    }

    /// Fetches the covers (6 at a time) and puts them in as data URLs.
    fn load_art(&self, rows: &mut [Row]) {
        let urls: Vec<Option<String>> = rows.iter().map(|r| r.art_url.clone()).collect();
        let mut out: Vec<Option<String>> = vec![None; rows.len()];
        std::thread::scope(|s| {
            let chunks: Vec<_> = (0..rows.len()).collect::<Vec<_>>().chunks(rows.len().div_ceil(6).max(1)).map(<[usize]>::to_vec).collect();
            let handles: Vec<_> = chunks
                .into_iter()
                .map(|idx| {
                    let urls = &urls;
                    s.spawn(move || idx.into_iter().map(|i| (i, urls[i].as_deref().and_then(|u| self.cover(u)))).collect::<Vec<_>>())
                })
                .collect();
            for h in handles {
                for (i, v) in h.join().unwrap_or_default() {
                    out[i] = v;
                }
            }
        });
        for (r, a) in rows.iter_mut().zip(out) {
            r.art = a;
        }
        if let Some((before, swapped, after)) = fit_art(rows, ART_BUDGET, |u| self.cover(u)) {
            crate::log(format!("covers: {} KB is too much for one answer; {swapped} smaller ones make it {} KB", before >> 10, after >> 10));
        }
    }

    /// One cover as a data URL, from the disk cache or TIDAL's image server.
    pub fn cover(&self, url: &str) -> Option<String> {
        self.cover_bytes(url).map(|b| data_url(&b))
    }

    /// One cover's file, from the disk cache or TIDAL's image server.
    pub fn cover_bytes(&self, url: &str) -> Option<Vec<u8>> {
        let file = self.cache.join(format!("{:016x}.img", fxhash(url.as_bytes())));
        if let Ok(b) = std::fs::read(&file) {
            return Some(b);
        }
        let mut last = String::new();
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(400 * attempt));
            }
            match self.fetch_image(url) {
                Ok(b) => {
                    let _ = std::fs::write(&file, &b);
                    return Some(b);
                }
                Err((retry, e)) => {
                    last = e;
                    if !retry {
                        break;
                    }
                }
            }
        }
        crate::log(format!("cover {url}: {last}"));
        None
    }

    /// An image from TIDAL's image server. Err((worth retrying, why)).
    fn fetch_image(&self, url: &str) -> Result<Vec<u8>, (bool, String)> {
        use std::io::Read;
        let r = match self.agent.get(url).call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, _)) => return Err((code == 429 || code >= 500, format!("HTTP {code}"))),
            Err(e) => return Err((true, e.to_string())),
        };
        let mut b = Vec::new();
        r.into_reader().take(2 << 20).read_to_end(&mut b).map_err(|e| (true, e.to_string()))?;
        if b.is_empty() {
            return Err((true, "empty answer".into()));
        }
        Ok(b)
    }

    /// A list of the user's things: playlists, albums, artists, tracks or mixes.
    pub fn list(&self, what: &str) -> Result<Vec<Section>, String> {
        let mut doc = Doc::new();
        // Covers and artists come in the same documents (nested includes): a separate look-up
        // misses what TIDAL no longer streams (older album ids in a collection answer 404),
        // while the collection still carries their covers.
        let (title, sources): (&str, Vec<String>) = match what {
            "playlists" => (
                "Playlists",
                vec!["/userCollectionPlaylists/me/relationships/items?include=items,items.coverArt&collectionView=FLAT".into()],
            ),
            "albums" => ("Albums", vec!["/userCollectionAlbums/me/relationships/items?include=items,items.coverArt,items.artists".into()]),
            "artists" => ("Artists", vec!["/userCollectionArtists/me/relationships/items?include=items,items.profileArt".into()]),
            "tracks" => (
                "Tracks",
                vec!["/userCollectionTracks/me/relationships/items?include=items,items.albums,items.albums.coverArt,items.artists".into()],
            ),
            "mixes" => (
                "Mixes",
                vec![
                    "/userDailyMixes/me/relationships/items?include=items,items.coverArt".into(),
                    "/userDiscoveryMixes/me/relationships/items?include=items,items.coverArt".into(),
                    "/userNewReleaseMixes/me/relationships/items?include=items,items.coverArt".into(),
                ],
            ),
            other => return Err(format!("unknown list {other}")),
        };
        let cc = self.country();
        let mut refs = Vec::new();
        let mut errors = Vec::new();
        for src in sources {
            let path = format!("{src}&countryCode={cc}");
            match self.pages(&path, MAX_ROWS, true) {
                Ok(pages) => {
                    for p in pages {
                        doc.add(&p);
                        for x in p["data"].as_array().into_iter().flatten() {
                            if let (Some(t), Some(id)) = (x["type"].as_str(), x["id"].as_str()) {
                                if known_kind(t).is_some() {
                                    refs.push((t.to_string(), id.to_string()));
                                }
                            }
                        }
                    }
                }
                Err(e) => errors.push(e),
            }
        }
        if refs.is_empty() && !errors.is_empty() {
            return Err(errors.join("; "));
        }
        refs.dedup();
        Ok(vec![Section { title: title.into(), rows: self.rows(&mut doc, &refs) }])
    }

    /// Search: top hits, then tracks, albums, artists and playlists.
    pub fn search(&self, q: &str) -> Result<Vec<Section>, String> {
        let q = q.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let cc = self.country();
        let path = format!(
            "/searchResults?filter%5Bquery%5D={}&countryCode={cc}&explicitFilter=INCLUDE&include=topHits,tracks,albums,artists,playlists",
            enc(q)
        );
        // Search works with the app's own token too, so a sign-in without search.read still searches.
        let v = match self.user_get(&path) {
            Ok(v) => v,
            Err(e) if e.starts_with("TIDAL (403)") && !self.cfg.client_secret.trim().is_empty() => self.catalog_get(&path)?,
            Err(e) => return Err(e),
        };
        let mut doc = Doc::new();
        doc.add(&v);
        let result = match &v["data"] {
            Value::Array(a) => a.first().cloned().unwrap_or(Value::Null),
            o => o.clone(),
        };
        let mut sections = Vec::new();
        for (rel, title, take) in [("topHits", "Top results", 6), ("tracks", "Tracks", 12), ("albums", "Albums", 10), ("artists", "Artists", 8), ("playlists", "Playlists", 8)] {
            let refs: Vec<_> = doc.rel(&result, rel).into_iter().filter(|(t, _)| known_kind(t).is_some()).take(take).collect();
            if refs.is_empty() {
                continue;
            }
            let rows = self.rows(&mut doc, &refs);
            if !rows.is_empty() {
                sections.push(Section { title: title.into(), rows });
            }
        }
        Ok(sections)
    }

    /// The cover of the album a playing track comes from, at least `min` px wide, found by the
    /// names Windows' media controls give (they carry no ids): the album by album and artist
    /// name, else the track by title and artist.
    pub fn playing_cover_url(&self, title: &str, artist: &str, album: &str, min: i64) -> Option<String> {
        let cc = self.country();
        let mut doc = Doc::new();
        let q = if album.is_empty() { format!("{title} {artist}") } else { format!("{album} {artist}") };
        let path = format!(
            "/searchResults?filter%5Bquery%5D={}&countryCode={cc}&explicitFilter=INCLUDE&include=albums,tracks",
            enc(q.trim())
        );
        let v = match self.catalog_get(&path) {
            Ok(v) => v,
            Err(e) => {
                crate::log(format!("now-playing cover search: {e}"));
                return None;
            }
        };
        doc.add(&v);
        let result = match &v["data"] {
            Value::Array(a) => a.first().cloned().unwrap_or(Value::Null),
            o => o.clone(),
        };
        let artist_n = norm(artist);
        let by_artist = |doc: &Doc, r: &Value| {
            let names = doc.names(r, "artists");
            !names.is_empty() && names.split(", ").map(norm).any(|n| !n.is_empty() && (artist_n.contains(&n) || n.contains(&artist_n)))
        };
        let same_album = |a: &Value| {
            let at = &a["attributes"];
            let want = norm(album);
            !want.is_empty()
                && [norm(at["title"].as_str().unwrap_or("")), norm(&title_with_version(at))].iter().any(|t| *t == want)
        };

        // The album, by name.
        let albums: Vec<String> = doc.rel(&result, "albums").into_iter().map(|(_, id)| id).take(10).collect();
        if !album.is_empty() && !albums.is_empty() {
            self.fill(&mut doc, "albums", &albums, "coverArt,artists");
            let mut fallback = None;
            for id in &albums {
                let Some(a) = doc.get("albums", id) else { continue };
                if !same_album(a) {
                    continue;
                }
                if by_artist(&doc, a) {
                    return doc.art_url_min(a, "coverArt", min);
                }
                fallback = fallback.or_else(|| doc.art_url_min(a, "coverArt", min));
            }
            if fallback.is_some() {
                return fallback;
            }
        }

        // The track, by title, and its album.
        let tracks: Vec<String> = doc.rel(&result, "tracks").into_iter().map(|(_, id)| id).take(10).collect();
        if tracks.is_empty() {
            return None;
        }
        self.fill(&mut doc, "tracks", &tracks, "albums,artists");
        let title_n = norm(title);
        let mut album_ids = Vec::new();
        for id in &tracks {
            let Some(t) = doc.get("tracks", id) else { continue };
            let at = &t["attributes"];
            let same = [norm(at["title"].as_str().unwrap_or("")), norm(&title_with_version(at))].iter().any(|x| *x == title_n);
            if same && by_artist(&doc, t) {
                if let Some((_, aid)) = doc.rel(t, "albums").into_iter().next() {
                    album_ids.push(aid);
                }
            }
        }
        if album_ids.is_empty() {
            return None;
        }
        self.fill(&mut doc, "albums", &album_ids, "coverArt");
        // Prefer the album whose name matches; else the first.
        let pick = album_ids.iter().find(|id| doc.get("albums", id).is_some_and(|a| same_album(a))).or(album_ids.first())?;
        doc.get("albums", pick).and_then(|a| doc.art_url_min(a, "coverArt", min))
    }

    /// The radio mix of a track (TIDAL's "track radio"), if it has one.
    pub fn track_radio(&self, track: &str) -> Option<String> {
        let cc = self.country();
        let v = self.catalog_get(&format!("/tracks/{}/relationships/radio?countryCode={cc}", enc(track))).ok()?;
        v["data"].as_array()?.first()?["id"].as_str().map(str::to_string)
    }

    /// The album of a track.
    pub fn track_album(&self, track: &str) -> Option<String> {
        let cc = self.country();
        let v = self.catalog_get(&format!("/tracks/{}/relationships/albums?countryCode={cc}", enc(track))).ok()?;
        v["data"].as_array()?.first()?["id"].as_str().map(str::to_string)
    }

    pub fn status_json(&self) -> Value {
        match self.signed_in() {
            Some((name, cc)) => json!({"configured": self.cfg.configured(), "signed_in": true, "user": name, "country": cc}),
            None => json!({"configured": self.cfg.configured(), "signed_in": false}),
        }
    }
}

/// Keeps a list's covers within `budget` bytes (phone-kit reads at most 4 MiB): smaller covers,
/// from the bottom of the list up. Some((before, swapped, after)) when it had to.
fn fit_art(rows: &mut [Row], budget: usize, cover: impl Fn(&str) -> Option<String>) -> Option<(usize, usize, usize)> {
    let mut total: usize = rows.iter().filter_map(|r| r.art.as_ref()).map(String::len).sum();
    if total <= budget {
        return None;
    }
    let before = total;
    let mut swapped = 0;
    for r in rows.iter_mut().rev() {
        if total <= budget {
            break;
        }
        let Some(small) = r.art_small.as_deref().filter(|s| Some(*s) != r.art_url.as_deref()) else { continue };
        let Some(a) = cover(small) else { continue };
        let old = r.art.as_ref().map_or(0, String::len);
        if a.len() < old {
            total = total - old + a.len();
            r.art = Some(a);
            swapped += 1;
        }
    }
    Some((before, swapped, total))
}

fn known_kind(t: &str) -> Option<&'static str> {
    match t {
        "albums" => Some("albums"),
        "playlists" => Some("playlists"),
        "artists" => Some("artists"),
        "tracks" => Some("tracks"),
        _ => None,
    }
}

fn art_rel(t: &str) -> &'static str {
    match t {
        "albums" | "playlists" => "coverArt",
        "artists" => "profileArt",
        _ => "",
    }
}

fn title_with_version(a: &Value) -> String {
    let t = a["title"].as_str().unwrap_or("").to_string();
    match a["version"].as_str().filter(|v| !v.is_empty()) {
        Some(v) if !t.contains(v) => format!("{t} ({v})"),
        _ => t,
    }
}

fn year(date: Option<&str>) -> String {
    date.and_then(|d| d.get(..4)).unwrap_or("").to_string()
}

/// Lower case letters and digits only, for comparing names ("good kid, m.A.A.d city" = "goodkidmaadcity").
fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn join_nonempty(parts: &[String]) -> String {
    parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" · ")
}

/// An API error for the phone. 403 on a user endpoint means the sign-in lacks the scope for it.
fn status_text(code: u16, detail: &str) -> String {
    if code == 403 {
        format!("TIDAL (403): your TIDAL developer app isn't allowed this; enable its scopes on developer.tidal.com and sign in again ({detail})")
    } else {
        format!("TIDAL ({code}): {detail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_copy_keeps_older_linkage() {
        let mut d = Doc::new();
        d.add(&json!({
            "data": {"type": "artists", "id": "1", "attributes": {"name": "A"},
                     "relationships": {"profileArt": {"data": [{"type": "artworks", "id": "x"}]}}},
            "included": [{"type": "artworks", "id": "x", "attributes": {"files": [{"href": "h", "meta": {"width": 160}}]}}]
        }));
        // A track look-up brings the same artist again, without its picture.
        d.add(&json!({"data": [], "included": [
            {"type": "artists", "id": "1", "attributes": {"name": "A"}, "relationships": {"profileArt": {"links": {}}}}
        ]}));
        let r = d.get("artists", "1").unwrap().clone();
        assert_eq!(d.art_url(&r, "profileArt").as_deref(), Some("h"));
    }

    fn row(big: &str, small: &str, art: usize) -> Row {
        Row {
            kind: "album".into(),
            id: big.into(),
            title: String::new(),
            sub: String::new(),
            art: Some("x".repeat(art)),
            album: None,
            explicit: false,
            art_url: Some(big.into()),
            art_small: Some(small.into()),
        }
    }

    #[test]
    fn covers_fit_the_budget_from_the_bottom_up() {
        let mut rows: Vec<Row> = (0..10).map(|i| row(&format!("b{i}"), &format!("s{i}"), 100)).collect();
        let small = |_: &str| Some("y".repeat(25));
        assert_eq!(fit_art(&mut rows, 2000, small), None); // 1000 fits: nothing changes
        let r = fit_art(&mut rows, 700, small).unwrap();
        assert_eq!(r, (1000, 4, 700)); // 4 rows at 25 instead of 100
        assert!(rows[..6].iter().all(|r| r.art.as_ref().unwrap().len() == 100));
        assert!(rows[6..].iter().all(|r| r.art.as_ref().unwrap().len() == 25));
    }

    #[test]
    fn art_url_skips_an_artwork_without_files() {
        let mut d = Doc::new();
        d.add(&json!({
            "data": {"type": "albums", "id": "1", "attributes": {"title": "T"},
                     "relationships": {"coverArt": {"data": [{"type": "artworks", "id": "a"}, {"type": "artworks", "id": "b"}]}}},
            "included": [
                {"type": "artworks", "id": "a", "attributes": {}},
                {"type": "artworks", "id": "b", "attributes": {"files": [{"href": "hb", "meta": {"width": 320}}]}}
            ]
        }));
        let r = d.get("albums", "1").unwrap().clone();
        assert_eq!(d.art_url(&r, "coverArt").as_deref(), Some("hb"));
    }
}
