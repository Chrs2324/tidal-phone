//! What the game is doing, from the tidal-phone plugin in the game (src/plugin/tidal_phone.c):
//! a small shared memory, Local\tidal-phone-<game pid>-game, it writes on every script tick.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile};
use windows::Win32::System::SystemInformation::GetTickCount64;

const MAGIC: u32 = 0x3147_5054; // "TPG1"
pub const RADIO: u32 = 0x01;
pub const MISSION: u32 = 0x02;
pub const CUTSCENE: u32 = 0x04;
pub const TIMER_STOPPED: u32 = 0x08;

/// The layout tidal_phone.c writes (tp_game_t).
#[repr(C)]
struct Raw {
    magic: u32,
    seq: u32,
    beat_ms: u64,
    flags: u32,
    known: u32,
    station: i32,
    reserved: [u32; 9],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// Milliseconds since the game's last script tick (None before the first one).
    pub beat_age_ms: Option<u64>,
    pub flags: u32,
}

pub struct Game {
    map: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

// The view is only read.
unsafe impl Send for Game {}

impl Game {
    /// The game's state block, once the plugin has made it.
    pub fn open(game_pid: u32) -> Option<Self> {
        let name: Vec<u16> = format!("Local\\tidal-phone-{game_pid}-game").encode_utf16().chain(Some(0)).collect();
        unsafe {
            let map = OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(name.as_ptr())).ok()?;
            let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, std::mem::size_of::<Raw>());
            if view.Value.is_null() {
                let _ = CloseHandle(map);
                return None;
            }
            let g = Self { map, view };
            // A block the plugin has let go of (magic 0) is not worth reading.
            g.read().map(|_| g)
        }
    }

    /// None when the plugin has stopped writing it (unloaded).
    pub fn read(&self) -> Option<State> {
        let raw = self.view.Value as *const Raw;
        unsafe {
            if std::ptr::read_volatile(&(*raw).magic) != MAGIC {
                return None;
            }
            let beat = std::ptr::read_volatile(&(*raw).beat_ms);
            let flags = std::ptr::read_volatile(&(*raw).flags);
            let now = GetTickCount64();
            Some(State { beat_age_ms: (beat != 0).then(|| now.saturating_sub(beat)), flags })
        }
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.map);
        }
    }
}

/// Why TIDAL should be quiet now, as a set of reasons (bits below), from the game's state and
/// what the user wants paused.
pub const R_PAUSED: u32 = 1;
pub const R_RADIO: u32 = 2;
pub const R_MISSION: u32 = 4;

/// A heartbeat this old means the game stopped ticking scripts: paused (or loading).
pub const STILL_MS: u64 = 1500;

pub fn reasons(s: &State, want: u32) -> u32 {
    let mut r = 0;
    let stalled = s.beat_age_ms.is_some_and(|a| a >= STILL_MS);
    if stalled || s.flags & TIMER_STOPPED != 0 {
        r |= R_PAUSED;
    }
    // While the game is stalled its radio and mission flags are as they were; they still count.
    if s.flags & RADIO != 0 {
        r |= R_RADIO;
    }
    if s.flags & (MISSION | CUTSCENE) != 0 {
        r |= R_MISSION;
    }
    r & want
}

pub fn describe(r: u32) -> String {
    let mut v = Vec::new();
    if r & R_PAUSED != 0 {
        v.push("the game is paused");
    }
    if r & R_RADIO != 0 {
        v.push("the game's radio is on");
    }
    if r & R_MISSION != 0 {
        v.push("a mission or cutscene is on");
    }
    v.join(", ")
}

/// What to do with TIDAL now, given the reasons before and now, whether TIDAL plays, and
/// whether this bridge paused it (and nothing has changed that since).
#[derive(Debug, PartialEq, Eq)]
pub enum Act {
    Nothing,
    Pause,
    Resume,
}

pub struct Policy {
    pub before: u32,
    /// TIDAL was paused by us and is to be resumed when all reasons end.
    pub ours: bool,
}

impl Policy {
    pub fn new() -> Self {
        Self { before: 0, ours: false }
    }

    pub fn step(&mut self, now: u32, playing: bool, resume: bool) -> Act {
        let started = now & !self.before;
        let act = if started != 0 && playing {
            // A new reason: pause, and resume later.
            self.ours = true;
            Act::Pause
        } else if now == 0 && self.before != 0 && self.ours {
            self.ours = false;
            if resume && !playing { Act::Resume } else { Act::Nothing }
        } else {
            if now != 0 && playing && self.ours {
                // The player started it again during the pause: theirs now.
                self.ours = false;
            }
            Act::Nothing
        };
        self.before = now;
        act
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_when_a_reason_starts_and_resumes_when_all_end() {
        let mut p = Policy::new();
        assert_eq!(p.step(0, true, true), Act::Nothing);
        assert_eq!(p.step(R_RADIO, true, true), Act::Pause);
        assert_eq!(p.step(R_RADIO, false, true), Act::Nothing);
        assert_eq!(p.step(R_RADIO | R_MISSION, false, true), Act::Nothing); // already quiet
        assert_eq!(p.step(R_MISSION, false, true), Act::Nothing);
        assert_eq!(p.step(0, false, true), Act::Resume);
        assert_eq!(p.step(0, true, true), Act::Nothing);
    }

    #[test]
    fn leaves_alone_what_the_player_restarted() {
        let mut p = Policy::new();
        assert_eq!(p.step(R_RADIO, true, true), Act::Pause);
        assert_eq!(p.step(R_RADIO, true, true), Act::Nothing); // played again from the phone
        assert_eq!(p.step(0, true, true), Act::Nothing); // no resume needed, no pause either
        // A new reason pauses again.
        assert_eq!(p.step(R_PAUSED, true, true), Act::Pause);
    }

    #[test]
    fn does_not_resume_what_it_did_not_pause() {
        let mut p = Policy::new();
        assert_eq!(p.step(R_PAUSED, false, true), Act::Nothing); // was not playing
        assert_eq!(p.step(0, false, true), Act::Nothing);
    }

    #[test]
    fn resume_can_be_off() {
        let mut p = Policy::new();
        assert_eq!(p.step(R_MISSION, true, false), Act::Pause);
        assert_eq!(p.step(0, false, false), Act::Nothing);
    }

    #[test]
    fn reasons_from_state() {
        let all = R_PAUSED | R_RADIO | R_MISSION;
        assert_eq!(reasons(&State { beat_age_ms: Some(50), flags: 0 }, all), 0);
        assert_eq!(reasons(&State { beat_age_ms: Some(5000), flags: 0 }, all), R_PAUSED);
        assert_eq!(reasons(&State { beat_age_ms: None, flags: 0 }, all), 0); // not ticking yet
        assert_eq!(reasons(&State { beat_age_ms: Some(10), flags: TIMER_STOPPED | RADIO }, all), R_PAUSED | R_RADIO);
        assert_eq!(reasons(&State { beat_age_ms: Some(10), flags: CUTSCENE }, all), R_MISSION);
        assert_eq!(reasons(&State { beat_age_ms: Some(10), flags: RADIO | MISSION }, R_MISSION), R_MISSION);
    }
}
