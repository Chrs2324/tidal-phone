//! Typing a search on the PC keyboard, for the tidal-phone plugin in the game.
//!
//! The keyboard also drives the game (LMB's bindings), the port and overlays such as the MFG
//! unlocker's menu, which read it on their own (raw input, GetAsyncKeyState, window messages).
//! While a search is being typed, a low-level keyboard hook takes the keys before anything in
//! Windows sees them, and hands the typing keys to the plugin, which passes them to the phone's
//! page. Every plain key is taken (menu keys such as Insert, Home or the F keys too); shortcuts
//! with Ctrl, Alt or the Windows key, the lock keys, Print Screen and the media keys still work.
//!
//! The hook has to live here, in another process: Windows does not call a low-level keyboard
//! hook set by a process that has registered raw keyboard input, and the game has.
//!
//! The plugin and this hook share Local\tidal-phone-<game pid>-keys (tp_keys_t in tidal_phone.c):
//! the plugin says whether to take keys and until when (GetTickCount64, so a stopped game lets go
//! by itself); the hook writes what it took to a ring the plugin reads on its script tick.

use std::sync::atomic::{AtomicPtr, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{FILE_MAP_ALL_ACCESS, MapViewOfFile, OpenFileMappingW};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetWindowThreadProcessId, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_ALTDOWN, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

const MAGIC: u32 = 0x314B_5054; // "TPK1"
const RING: u32 = 64;
const MOD_SHIFT: u32 = 1;
const MOD_REPEAT: u32 = 8;

/// The layout tidal_phone.c makes (tp_keys_t).
#[repr(C)]
struct Shared {
    magic: AtomicU32,
    take: AtomicU32,       // plugin: 1 while a search is typed
    take_until: AtomicU64, // plugin: GetTickCount64() until which that holds
    head: AtomicU32,       // hook: keys written
    tail: AtomicU32,       // plugin: keys read
    hook_on: AtomicU32,    // hook: it is set
    _pad: AtomicU32,
    key: [AtomicU32; RING as usize], // vk | mods << 16
}

static SHARED: AtomicPtr<Shared> = AtomicPtr::new(std::ptr::null_mut());
static GAME_PID: AtomicU32 = AtomicU32::new(0);
static EATEN: [AtomicU8; 256] = [const { AtomicU8::new(0) }; 256];
/// Left/right Shift and Ctrl as the hook saw them (a taken Shift never reaches GetAsyncKeyState).
static HELD: AtomicU8 = AtomicU8::new(0);
const LSHIFT: u8 = 1;
const RSHIFT: u8 = 2;
const LCTRL: u8 = 4;
const RCTRL: u8 = 8;

const VK_BACK: u32 = 0x08;
const VK_TAB: u32 = 0x09;
const VK_RETURN: u32 = 0x0D;
const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
const VK_ESCAPE: u32 = 0x1B;
const VK_SPACE: u32 = 0x20;
const VK_LSHIFT: u32 = 0xA0;
const VK_RSHIFT: u32 = 0xA1;
const VK_LCONTROL: u32 = 0xA2;
const VK_RCONTROL: u32 = 0xA3;

/// The keys that type or move in the phone's page; the same set the plugin reads.
fn typing_key(vk: u32) -> bool {
    matches!(vk,
        VK_BACK | VK_TAB | VK_RETURN | VK_ESCAPE | VK_SPACE
        | 0x25..=0x28   // arrows
        | 0x30..=0x39   // 0-9
        | 0x41..=0x5A   // A-Z
        | 0x60..=0x6F   // numpad
        | 0xBA..=0xC0   // ; = , - . / `
        | 0xDB..=0xDE   // [ \ ] '
        | 0xE2)         // the key between left Shift and Z
}

/// Keys that keep working while a search is typed: modifiers other than Shift (so their
/// shortcuts, Alt+Tab, Ctrl+Shift+Esc...), the lock keys, Print Screen, the media and volume keys,
/// and what an input method sends.
fn passes(vk: u32) -> bool {
    matches!(vk,
        0x00..=0x07     // mouse buttons
        | 0x11 | 0x12   // Ctrl, Alt
        | 0x14          // Caps Lock
        | 0x15..=0x1A | 0x1C..=0x1F // input methods
        | 0x2C          // Print Screen
        | 0x5B..=0x5F   // Windows keys, menu key, sleep
        | 0x90 | 0x91   // Num Lock, Scroll Lock
        | 0xA2..=0xB7   // left/right Ctrl and Alt, browser, volume, media, launch keys
        | 0xE5 | 0xE7   // input method, Unicode packets
        | 0xFF)
}

fn shared() -> Option<&'static Shared> {
    let p = SHARED.load(Ordering::Acquire);
    // SAFETY: once set, the view stays mapped for the life of the process.
    (!p.is_null()).then(|| unsafe { &*p })
}

fn game_in_front() -> bool {
    let mut pid = 0u32;
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        GetWindowThreadProcessId(fg, Some(&mut pid));
    }
    pid != 0 && pid == GAME_PID.load(Ordering::Relaxed)
}

fn taking(sh: &Shared) -> bool {
    sh.take.load(Ordering::Acquire) == 1
        && unsafe { GetTickCount64() } < sh.take_until.load(Ordering::Acquire)
        && game_in_front()
}

fn push(sh: &Shared, v: u32) {
    let head = sh.head.load(Ordering::Relaxed);
    if head.wrapping_sub(sh.tail.load(Ordering::Acquire)) < RING {
        sh.key[(head % RING) as usize].store(v, Ordering::Relaxed);
        sh.head.store(head.wrapping_add(1), Ordering::Release);
    }
}

fn held_bit(vk: u32) -> u8 {
    match vk {
        VK_LSHIFT | VK_SHIFT => LSHIFT,
        VK_RSHIFT => RSHIFT,
        VK_LCONTROL | VK_CONTROL => LCTRL,
        VK_RCONTROL => RCTRL,
        _ => 0,
    }
}

/// Runs on the hook thread for every key in Windows: keep it short.
unsafe extern "system" fn on_key(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == 0 /* HC_ACTION */ && lp.0 != 0 {
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let vk = k.vkCode;
        let down = wp.0 as u32 == WM_KEYDOWN || wp.0 as u32 == WM_SYSKEYDOWN;
        let bit = held_bit(vk);
        if bit != 0 {
            if down {
                HELD.fetch_or(bit, Ordering::Relaxed);
            } else {
                HELD.fetch_and(!bit, Ordering::Relaxed);
            }
        }
        let shift = matches!(vk, VK_SHIFT | VK_LSHIFT | VK_RSHIFT);
        if vk < 256 && !passes(vk) {
            if let Some(sh) = shared() {
                if down {
                    let held = HELD.load(Ordering::Relaxed);
                    let ctrl_or_alt = held & (LCTRL | RCTRL) != 0 || (k.flags.0 & LLKHF_ALTDOWN.0) != 0;
                    if !ctrl_or_alt && taking(sh) {
                        if !shift && typing_key(vk) {
                            let mut mods = if held & (LSHIFT | RSHIFT) != 0 { MOD_SHIFT } else { 0 };
                            if EATEN[vk as usize].load(Ordering::Relaxed) != 0 {
                                mods |= MOD_REPEAT;
                            }
                            push(sh, vk | mods << 16);
                        }
                        EATEN[vk as usize].store(1, Ordering::Relaxed);
                        return LRESULT(1); // nobody else sees it
                    }
                } else if EATEN[vk as usize].swap(0, Ordering::Relaxed) != 0 {
                    return LRESULT(1); // its press was taken: the release goes too
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

fn open_shared(pid: u32) -> bool {
    let name: Vec<u16> = format!("Local\\tidal-phone-{pid}-keys").encode_utf16().chain(Some(0)).collect();
    unsafe {
        let Ok(map) = OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, PCWSTR(name.as_ptr())) else {
            return false;
        };
        let view = MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, std::mem::size_of::<Shared>());
        if view.Value.is_null() {
            let _ = CloseHandle(map);
            return false;
        }
        let sh = view.Value as *mut Shared;
        if (*sh).magic.load(Ordering::Acquire) != MAGIC {
            return false; // keep the mapping open; looked at again later
        }
        // Mapped for the life of the process (the handle too).
        SHARED.store(sh, Ordering::Release);
        true
    }
}

fn pump(ms: u32) {
    unsafe {
        let _ = MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Starts the hook's thread for the game with this pid. `log` gets a line on each change.
pub fn start(pid: u32, log: fn(String)) {
    GAME_PID.store(pid, Ordering::Relaxed);
    let _ = std::thread::Builder::new().name("keys".into()).spawn(move || run(pid, log));
}

fn run(pid: u32, log: fn(String)) {
    let module = unsafe { GetModuleHandleW(None) }.ok().map(|m| HINSTANCE(m.0));
    let mut hook: Option<HHOOK> = None;
    let mut next_open = Instant::now();
    let mut warned = false;
    loop {
        // Messages first: the system calls the hook through this thread's queue.
        pump(if hook.is_some() { 20 } else { 100 });
        let Some(sh) = shared() else {
            if Instant::now() >= next_open {
                next_open = Instant::now() + Duration::from_secs(2);
                if open_shared(pid) {
                    log("keys: sharing the keyboard with the game's plugin".into());
                }
            }
            continue;
        };
        let want = sh.take.load(Ordering::Acquire) == 1 && unsafe { GetTickCount64() } < sh.take_until.load(Ordering::Acquire);
        if want && hook.is_none() {
            // Set anew for every search: the newest low-level hook sees keys first.
            let mut held = 0u8;
            unsafe {
                for (vk, bit) in [(VK_LSHIFT, LSHIFT), (VK_RSHIFT, RSHIFT), (VK_LCONTROL, LCTRL), (VK_RCONTROL, RCTRL)] {
                    if GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 {
                        held |= bit;
                    }
                }
            }
            HELD.store(held, Ordering::Relaxed);
            match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module, 0) } {
                Ok(h) => {
                    hook = Some(h);
                    sh.hook_on.store(1, Ordering::Release);
                    log("keys: typing a search, the keyboard goes to the phone only".into());
                }
                Err(e) => {
                    if !warned {
                        warned = true;
                        log(format!("keys: could not set the keyboard hook: {e}"));
                    }
                }
            }
        } else if !want {
            if let Some(h) = hook.take() {
                unsafe {
                    let _ = UnhookWindowsHookEx(h);
                }
                for e in &EATEN {
                    e.store(0, Ordering::Relaxed);
                }
                sh.hook_on.store(0, Ordering::Release);
                log("keys: done typing, the keyboard plays the game again".into());
            }
        }
    }
}
