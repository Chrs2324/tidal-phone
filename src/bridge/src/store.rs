//! Files shared with the phone app (through phone-kit's file API) and small helpers.
//!
//! The page appends one JSON command per line to `cmd.jsonl`; the bridge reads what was added
//! since it last looked. The bridge answers through `state.json` (small, read often),
//! `resp.json` (the newest answer to a request, with thumbnails) and `art.txt` (the now-playing
//! cover as a data URL). Answers are written to a temporary file and renamed over the old one,
//! so the page never reads half a file.

use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn now_s() -> u64 {
    now_ms() / 1000
}

/// Writes `bytes` to `path` through a temporary file beside it. A reader that has the old file
/// open can make the rename fail for a moment, so it is tried a few times.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    let mut last = None;
    for _ in 0..20 {
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(last.unwrap())
}

/// Reads the lines the page appends to the command file.
pub struct CmdReader {
    path: PathBuf,
    offset: u64,
    partial: Vec<u8>,
}

impl CmdReader {
    /// Starts from an empty file: commands left from an earlier run are dropped.
    pub fn new(path: PathBuf) -> std::io::Result<Self> {
        fs::write(&path, b"")?;
        Ok(Self { path, offset: 0, partial: Vec::new() })
    }

    pub fn poll(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        let Ok(mut f) = OpenOptions::new().read(true).open(&self.path) else { return out };
        let Ok(len) = f.metadata().map(|m| m.len()) else { return out };
        if len < self.offset {
            // Someone emptied it: start over.
            self.offset = 0;
            self.partial.clear();
        }
        if len == self.offset || f.seek(SeekFrom::Start(self.offset)).is_err() {
            return out;
        }
        let mut buf = Vec::new();
        if f.take(len - self.offset).read_to_end(&mut buf).is_err() {
            return out;
        }
        self.offset += buf.len() as u64;
        self.partial.extend_from_slice(&buf);
        while let Some(nl) = self.partial.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.partial.drain(..=nl).collect();
            let text = String::from_utf8_lossy(&line);
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(text) {
                Ok(v) => out.push(v),
                Err(e) => crate::log(format!("bad command line ({e}): {text}")),
            }
        }
        out
    }
}

/// `%LOCALAPPDATA%\tidal-phone`: the sign-in and the picture cache (never inside the game folder).
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = base.join("tidal-phone");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn b64url(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn b64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    getrandom::getrandom(&mut v).expect("system random");
    v
}

/// Percent-encodes a query value (RFC 3986 unreserved characters stay).
pub fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Decodes a percent-encoded query value ('+' is a space).
pub fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_round_trip() {
        assert_eq!(dec(&enc("a b/ü?&=")), "a b/ü?&=");
        assert_eq!(dec("x+y%2"), "x y%2");
    }
}
