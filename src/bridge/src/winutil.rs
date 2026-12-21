//! Windows bits: open tidal:// links, keep the TIDAL window from covering the game, DPAPI.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, HWND, LPARAM, LocalFree};
use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptProtectData, CryptUnprotectData};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    EVENT_MODIFY_STATE, OpenEventW, OpenProcess, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowTextLengthW,
    GetWindowThreadProcessId, GW_OWNER, IsIconic, IsWindowVisible, SW_SHOWMINNOACTIVE, SW_SHOWNORMAL,
    SetForegroundWindow, ShowWindow, WS_EX_TOOLWINDOW,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Opens a URL or file with its default handler (tidal:// goes to the TIDAL app).
pub fn shell_open(target: &str) -> Result<(), String> {
    let verb = wide("open");
    let file = wide(target);
    let r = unsafe {
        ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(file.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL)
    };
    if r.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!("could not open {target} (error {})", r.0 as isize))
    }
}

/// Process ids whose exe name is `name` (case-insensitive).
pub fn pids_named(name: &str) -> Vec<u32> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let exe = String::from_utf16_lossy(&e.szExeFile[..len]);
            if exe.eq_ignore_ascii_case(name) {
                out.push(e.th32ProcessID);
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

pub fn tidal_running() -> bool {
    !pids_named("TIDAL.exe").is_empty()
}

/// Visible, titled, unowned top-level windows of these processes.
fn windows_of(pids: &[u32]) -> Vec<HWND> {
    struct Ctx<'a> {
        pids: &'a [u32],
        out: Vec<HWND>,
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(l.0 as *mut Ctx) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        if ctx.pids.contains(&pid)
            && unsafe { IsWindowVisible(h) }.as_bool()
            && unsafe { GetWindowTextLengthW(h) } > 0
            && unsafe { GetWindow(h, GW_OWNER) }.map_or(true, |o| o.0.is_null())
            && (unsafe { GetWindowLongW(h, GWL_EXSTYLE) } as u32 & WS_EX_TOOLWINDOW.0) == 0
        {
            ctx.out.push(h);
        }
        BOOL(1)
    }
    let mut ctx = Ctx { pids, out: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.out
}

fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

/// For `how_long` after a tidal:// link, puts TIDAL's window back down (minimized, without
/// activating it) whenever it comes up, and gives the game its focus back if TIDAL took it.
/// TIDAL shows its window for every link; nothing in the app turns that off.
/// Returns (times the window was put down, times TIDAL had the focus).
pub fn keep_tidal_down(game_pid: Option<u32>, how_long: Duration) -> (u32, u32) {
    let until = Instant::now() + how_long;
    let mut downs = 0;
    let mut took_focus = 0;
    while Instant::now() < until {
        let tidal = pids_named("TIDAL.exe");
        if !tidal.is_empty() {
            let fg = unsafe { GetForegroundWindow() };
            let tidal_had_focus = !fg.0.is_null() && tidal.contains(&pid_of(fg));
            for h in windows_of(&tidal) {
                if !unsafe { IsIconic(h) }.as_bool() {
                    unsafe {
                        let _ = ShowWindow(h, SW_SHOWMINNOACTIVE);
                    }
                    downs += 1;
                }
            }
            if tidal_had_focus {
                took_focus += 1;
                if let Some(g) = game_pid.and_then(|p| windows_of(&[p]).into_iter().next()) {
                    unsafe {
                        let _ = SetForegroundWindow(g);
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    (downs, took_focus)
}

// ---- holding the game's focus ---------------------------------------------------------------
// The tidal-phone plugin in the game answers these events (see src/plugin/tidal_phone.c): on
// -hold it locks the focus to the game (LockSetForegroundWindow, which only the process in front
// may call) and keeps the game window on top, so TIDAL's window can come up but not take the
// focus or cover the game; on -release it lets go.

static HOLDS: Mutex<u32> = Mutex::new(0);

fn open_event(game_pid: u32, which: &str) -> Option<HANDLE> {
    let name = wide(&format!("Local\\tidal-phone-{game_pid}-{which}"));
    unsafe { OpenEventW(EVENT_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) }.ok()
}

/// Lets go of the focus when dropped, once no other hold is running.
pub struct FocusHold {
    game_pid: u32,
}

/// Asks the game to hold its focus; waits up to half a second for it to answer. None when the
/// plugin does not offer it (an older plugin).
pub fn hold_focus(game_pid: u32) -> Option<FocusHold> {
    let hold = open_event(game_pid, "hold")?;
    let held = open_event(game_pid, "held");
    *HOLDS.lock().unwrap() += 1;
    unsafe {
        if let Some(h) = held {
            let _ = WaitForSingleObject(h, 0); // an old answer must not count for this one
        }
        let _ = SetEvent(hold);
        if let Some(h) = held {
            let _ = WaitForSingleObject(h, 500);
            let _ = CloseHandle(h);
        }
        let _ = CloseHandle(hold);
    }
    Some(FocusHold { game_pid })
}

impl Drop for FocusHold {
    fn drop(&mut self) {
        let mut n = HOLDS.lock().unwrap();
        *n = n.saturating_sub(1);
        if *n == 0 {
            if let Some(r) = open_event(self.game_pid, "release") {
                unsafe {
                    let _ = SetEvent(r);
                    let _ = CloseHandle(r);
                }
            }
        }
    }
}

/// Sees the game go: its process ends (closed, crashed or ended in Task Manager), or its plugin
/// says goodbye (Local\tidal-phone-<pid>-bye: it stops, or is reloaded, before the game is gone).
pub struct GameEnd {
    pid: u32,
    process: Option<HANDLE>,
    bye: Option<HANDLE>,
}

impl GameEnd {
    pub fn open(pid: u32) -> Self {
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok();
        Self { pid, process, bye: open_event(pid, "bye") }
    }

    /// Why the game is going, once it is.
    pub fn check(&self) -> Option<&'static str> {
        let set = |h: &Option<HANDLE>| h.is_some_and(|h| unsafe { WaitForSingleObject(h, 0) }.0 == 0);
        if set(&self.bye) {
            Some("the game's plugin stopped")
        } else if set(&self.process) || (self.process.is_none() && !alive(self.pid)) {
            Some("the game has closed")
        } else {
            None
        }
    }

    /// Waits until the game is going.
    pub fn wait(&self) {
        while self.check().is_none() {
            let hs: Vec<HANDLE> = self.process.iter().chain(self.bye.iter()).copied().collect();
            if hs.is_empty() {
                std::thread::sleep(Duration::from_secs(2));
            } else {
                unsafe {
                    let _ = WaitForMultipleObjects(&hs, false, 2000);
                }
            }
        }
    }
}

impl Drop for GameEnd {
    fn drop(&mut self) {
        for h in self.process.iter().chain(self.bye.iter()) {
            let _ = unsafe { CloseHandle(*h) };
        }
    }
}

/// Whether a process still runs.
pub fn alive(pid: u32) -> bool {
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(h) => {
                let r = WaitForSingleObject(h, 0);
                let _ = CloseHandle(h);
                r.0 == 0x102 // WAIT_TIMEOUT
            }
            Err(_) => false,
        }
    }
}

/// Encrypts for this Windows user only (DPAPI).
pub fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        CryptProtectData(&input, PCWSTR::null(), None, None, None, 0, &mut out).map_err(|e| e.message().to_string())?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        Ok(v)
    }
}

pub fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        CryptUnprotectData(&input, None, None, None, None, 0, &mut out).map_err(|e| e.message().to_string())?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        Ok(v)
    }
}
