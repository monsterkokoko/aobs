//! "Open the window" from a second launch (desktop shortcut while aobs is
//! already in the tray). The running instance owns a hidden message-only
//! window; a second instance finds it, posts one message and exits.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, PostMessageW, RegisterClassExW, HWND_MESSAGE,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WNDCLASSEXW,
};

const CLASS: PCWSTR = w!("aobs.ipc");
const MSG_OPEN: u32 = WM_APP + 0x0A0B;
const MSG_SAY: u32 = WM_APP + 0x0A0C;

static OPEN: AtomicBool = AtomicBool::new(false);
static SAY: AtomicBool = AtomicBool::new(false);

fn say_file() -> std::path::PathBuf {
    std::env::temp_dir().join("aobs-say.txt")
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == MSG_OPEN {
        OPEN.store(true, Ordering::Relaxed);
        return LRESULT(0);
    }
    if msg == MSG_SAY {
        SAY.store(true, Ordering::Relaxed);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn hinstance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).unwrap_or_default() }
}

/// Owned by the running instance; drop to stop listening.
pub struct Listener(HWND);

impl Listener {
    pub fn new() -> Option<Self> {
        static REG: Once = Once::new();
        REG.call_once(|| unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: hinstance(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        });
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!("aobs"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                None,
                hinstance(),
                None,
            )
            .ok()?
        };
        Some(Self(hwnd))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

/// From a second instance: ask the running one to open its window.
/// Returns false when no running instance was found.
pub fn ask_running_to_open() -> bool {
    unsafe {
        match FindWindowExW(HWND_MESSAGE, None, CLASS, None) {
            Ok(h) if !h.0.is_null() => PostMessageW(h, MSG_OPEN, WPARAM(0), LPARAM(0)).is_ok(),
            _ => false,
        }
    }
}

/// True once per request (shortcut double-click, or `--open` at start).
pub fn take_open_request() -> bool {
    OPEN.swap(false, Ordering::Relaxed)
}

/// Queue an "open the window" request in this process (e.g. `--open`).
pub fn request_open() {
    OPEN.store(true, Ordering::Relaxed);
}

/// `aobs --say <text>` (tests): the running instance shows `text` in the
/// island, to catch the user's eye.
pub fn ask_running_to_say(text: &str) -> bool {
    if std::fs::write(say_file(), text).is_err() {
        return false;
    }
    unsafe {
        match FindWindowExW(HWND_MESSAGE, None, CLASS, None) {
            Ok(h) if !h.0.is_null() => PostMessageW(h, MSG_SAY, WPARAM(0), LPARAM(0)).is_ok(),
            _ => false,
        }
    }
}

pub fn take_say() -> Option<String> {
    if !SAY.swap(false, Ordering::Relaxed) {
        return None;
    }
    std::fs::read_to_string(say_file()).ok().filter(|t| !t.trim().is_empty())
}
