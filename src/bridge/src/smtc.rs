//! What the TIDAL desktop app is playing, and its play / pause / skip buttons, through Windows'
//! media controls (the same ones the volume flyout shows). TIDAL's web player reports title,
//! artists, album, cover and position there (`navigator.mediaSession`).

use serde::Serialize;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Media::MediaPlaybackAutoRepeatMode as Repeat;
use windows::Storage::Streams::DataReader;

use crate::store::{b64, now_ms};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct NowPlaying {
    /// A TIDAL session exists in Windows' media controls.
    pub present: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// "playing", "paused", "stopped", "changing" or "closed".
    pub status: String,
    pub position_ms: i64,
    pub duration_ms: i64,
    /// When `position_ms` was true (Unix ms), so the page can run the clock on.
    pub at_ms: u64,
    pub shuffle: Option<bool>,
    /// "none", "track" or "list".
    pub repeat: Option<String>,
    pub can_next: bool,
    pub can_prev: bool,
    pub can_toggle: bool,
    pub can_seek: bool,
    /// Changes whenever the cover changes; the cover itself goes to art.txt.
    pub art: String,
}

pub struct Smtc {
    mgr: Manager,
}

/// 100-ns ticks to ms.
fn ticks_ms(t: i64) -> i64 {
    t / 10_000
}

/// A Windows FILETIME-style DateTime (100 ns since 1601) to Unix ms.
fn datetime_unix_ms(ut: i64) -> u64 {
    const EPOCH_DIFF_MS: i64 = 11_644_473_600_000;
    (ut / 10_000 - EPOCH_DIFF_MS).max(0) as u64
}

impl Smtc {
    pub fn new() -> windows::core::Result<Self> {
        let mgr = Manager::RequestAsync()?.join()?;
        Ok(Self { mgr })
    }

    /// TIDAL's session, if it has one. TIDAL's app id has "TIDAL" in it (Squirrel install:
    /// `com.squirrel.TIDAL.TIDAL`; the Store app: `TIDALMusicAS.TIDALMusic_...`).
    pub fn session(&self) -> Option<Session> {
        let sessions = self.mgr.GetSessions().ok()?;
        let n = sessions.Size().ok()?;
        for i in 0..n {
            let Ok(s) = sessions.GetAt(i) else { continue };
            let id = s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
            if id.to_ascii_lowercase().contains("tidal") {
                return Some(s);
            }
        }
        None
    }

    /// The state now, and a handle on the cover (read it with [`read_thumb`] when it changed).
    pub fn snapshot(&self) -> (NowPlaying, Option<windows::Storage::Streams::IRandomAccessStreamReference>) {
        let Some(s) = self.session() else { return (NowPlaying { status: "closed".into(), ..Default::default() }, None) };
        let mut np = NowPlaying { present: true, ..Default::default() };
        let mut thumb = None;
        if let Ok(props) = s.TryGetMediaPropertiesAsync().and_then(|op| op.join()) {
            np.title = props.Title().map(|h| h.to_string()).unwrap_or_default();
            np.artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
            np.album = props.AlbumTitle().map(|h| h.to_string()).unwrap_or_default();
            thumb = props.Thumbnail().ok();
        }
        if let Ok(info) = s.GetPlaybackInfo() {
            np.status = match info.PlaybackStatus() {
                Ok(Status::Playing) => "playing",
                Ok(Status::Paused) => "paused",
                Ok(Status::Stopped) => "stopped",
                Ok(Status::Changing) | Ok(Status::Opened) => "changing",
                _ => "closed",
            }
            .into();
            if let Ok(c) = info.Controls() {
                np.can_next = c.IsNextEnabled().unwrap_or(false);
                np.can_prev = c.IsPreviousEnabled().unwrap_or(false);
                np.can_toggle = c.IsPlayPauseToggleEnabled().unwrap_or(false)
                    || c.IsPlayEnabled().unwrap_or(false)
                    || c.IsPauseEnabled().unwrap_or(false);
                np.can_seek = c.IsPlaybackPositionEnabled().unwrap_or(false);
            }
            np.shuffle = info.IsShuffleActive().ok().and_then(|r| r.Value().ok());
            np.repeat = info.AutoRepeatMode().ok().and_then(|r| r.Value().ok()).map(|m| {
                match m {
                    Repeat::Track => "track",
                    Repeat::List => "list",
                    _ => "none",
                }
                .to_string()
            });
        }
        if let Ok(tl) = s.GetTimelineProperties() {
            let pos = tl.Position().map(|t| ticks_ms(t.Duration)).unwrap_or(0);
            let start = tl.StartTime().map(|t| ticks_ms(t.Duration)).unwrap_or(0);
            let end = tl.EndTime().map(|t| ticks_ms(t.Duration)).unwrap_or(0);
            let updated = tl.LastUpdatedTime().map(|t| datetime_unix_ms(t.UniversalTime)).unwrap_or(0);
            np.duration_ms = (end - start).max(0);
            np.position_ms = (pos - start).max(0);
            // Windows keeps the position from the moment the player last reported it.
            let now = now_ms();
            np.at_ms = if updated > 0 && updated <= now { updated } else { now };
        }
        // The cover only matters when it can change: the page asks for it by key.
        let key = format!("{}\u{1f}{}\u{1f}{}", np.title, np.artist, np.album);
        np.art = format!("{:016x}", fxhash(key.as_bytes()));
        (np, thumb)
    }

    pub fn toggle(&self) -> Result<(), String> {
        self.with(|s| s.TryTogglePlayPauseAsync()?.join())
    }
    pub fn pause(&self) -> Result<(), String> {
        self.with(|s| s.TryPauseAsync()?.join())
    }
    pub fn play(&self) -> Result<(), String> {
        self.with(|s| s.TryPlayAsync()?.join())
    }
    pub fn next(&self) -> Result<(), String> {
        self.with(|s| s.TrySkipNextAsync()?.join())
    }
    pub fn prev(&self) -> Result<(), String> {
        self.with(|s| s.TrySkipPreviousAsync()?.join())
    }
    pub fn set_shuffle(&self, on: bool) -> Result<(), String> {
        self.with(|s| s.TryChangeShuffleActiveAsync(on)?.join())
    }
    pub fn set_repeat(&self, mode: &str) -> Result<(), String> {
        let m = match mode {
            "track" => Repeat::Track,
            "list" => Repeat::List,
            _ => Repeat::None,
        };
        self.with(|s| s.TryChangeAutoRepeatModeAsync(m)?.join())
    }
    pub fn seek(&self, ms: i64) -> Result<(), String> {
        self.with(|s| s.TryChangePlaybackPositionAsync(ms.max(0) * 10_000)?.join())
    }

    fn with(&self, f: impl FnOnce(&Session) -> windows::core::Result<bool>) -> Result<(), String> {
        let s = self.session().ok_or("TIDAL is not playing anything")?;
        match f(&s) {
            Ok(true) => Ok(()),
            Ok(false) => Err("TIDAL did not take that".into()),
            Err(e) => Err(e.message().to_string()),
        }
    }
}

/// Reads a cover from Windows. Returns the bytes; the content type is sniffed later.
pub fn read_thumb(t: &windows::Storage::Streams::IRandomAccessStreamReference) -> Option<Vec<u8>> {
    let stream = t.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()? as u32;
    if size == 0 || size > 8 << 20 {
        return None;
    }
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    let got = reader.LoadAsync(size).ok()?.join().ok()?;
    let mut buf = vec![0u8; got as usize];
    reader.ReadBytes(&mut buf).ok()?;
    Some(buf)
}

/// A data URL for picture bytes (JPEG, PNG or WebP by their first bytes).
pub fn data_url(bytes: &[u8]) -> String {
    let mime = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/jpeg"
    };
    format!("data:{mime};base64,{}", b64(bytes))
}

/// A small stable hash (FNV-1a) for keys.
pub fn fxhash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}
