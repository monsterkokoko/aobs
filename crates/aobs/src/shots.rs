//! Let the user's own screenshots through.
//!
//! Screen sharing and screenshots read the screen through the same Windows
//! capture paths, so they can't be told apart by how they capture — only by
//! the key the user presses. On a screenshot hotkey the mirrors briefly stop
//! being excluded from capture (the screenshot sees the app as usual), then
//! are excluded again.
//!
//! Trade-off: if a screen share runs at that very moment, viewers see the app
//! for that short window (~0.4 s, or until a snipping overlay has frozen the
//! screen).
//!
//!   PrtScn / Alt+PrtScn / Win+PrtScn — swallowed, replayed ~60 ms later once
//!       DWM has applied the change (the copy happens instantly on the key).
//!   Win+Shift+S — let through untouched; the snipping overlay needs far
//!       longer than one frame to start, so un-excluding right away is enough.
//!
//! The keyboard hook runs on the dedicated low-level-hook thread (`llhooks`),
//! so state here is process-wide and locked, not thread-local.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use windows::core::w;
use windows::Win32::Foundation::{ERROR_SUCCESS, HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_LWIN, VK_RWIN, VK_SHIFT, VK_SNAPSHOT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowDisplayAffinity, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK,
    KBDLLHOOKSTRUCT, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};
use winit::event_loop::EventLoopProxy;

use crate::win::{self, Hwnd};
use crate::UserEvent;

/// Marks key events we inject ourselves, so the hook lets them pass.
pub const INJECT_MARK: usize = 0x0A0B_5CA7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shot {
    /// PrtScn family: replay the key once capture can see the apps.
    PrintScreen,
    /// Win+Shift+S: snipping overlay is on its way.
    Snip,
}

static MIRRORS: Mutex<Vec<Hwnd>> = Mutex::new(Vec::new());
static PROXY: Mutex<Option<EventLoopProxy<UserEvent>>> = Mutex::new(None);
static PRT_HELD: AtomicBool = AtomicBool::new(false);

pub fn set_proxy(proxy: EventLoopProxy<UserEvent>) {
    *PROXY.lock().unwrap_or_else(|e| e.into_inner()) = Some(proxy);
}

/// Which capture-excluded windows exist right now (empty = hook stays out of the way).
pub fn set_mirrors(mirrors: impl Iterator<Item = Hwnd>) {
    let mut v = MIRRORS.lock().unwrap_or_else(|e| e.into_inner());
    v.clear();
    v.extend(mirrors);
}

/// true: captures see the apps; false: hidden from capture again.
/// (SetWindowDisplayAffinity is a direct kernel call, safe from any thread.)
pub fn set_capture_visible(visible: bool) {
    let affinity = if visible { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE };
    let v = MIRRORS.lock().unwrap_or_else(|e| e.into_inner());
    for &h in v.iter() {
        unsafe {
            let _ = SetWindowDisplayAffinity(win::h(h), affinity);
        }
    }
}

fn held(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(vk.0 as i32) < 0 }
}

fn post(shot: Shot) {
    if let Some(p) = PROXY.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = p.send_event(UserEvent::Shot(shot));
    }
}

unsafe extern "system" fn kb_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let ours = k.dwExtraInfo == INJECT_MARK;
        if !ours && crate::alttab::on_key(k, down, INJECT_MARK) {
            return LRESULT(1);
        }
        let active = !MIRRORS.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
        if !ours && active {
            if k.vkCode == VK_SNAPSHOT.0 as u32 {
                if down && !PRT_HELD.swap(true, Ordering::Relaxed) {
                    set_capture_visible(true);
                    post(Shot::PrintScreen);
                } else if !down {
                    PRT_HELD.store(false, Ordering::Relaxed);
                }
                return LRESULT(1); // swallowed; replayed in a moment
            }
            if down
                && k.vkCode == b'S' as u32
                && (held(VK_LWIN) || held(VK_RWIN))
                && held(VK_SHIFT)
            {
                set_capture_visible(true);
                post(Shot::Snip);
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

pub fn replay_print_screen() {
    let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VK_SNAPSHOT, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: INJECT_MARK },
        },
    };
    let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Windows setting "Use the PrtScn button to open screen snipping".
pub fn print_screen_opens_snipping() -> bool {
    let mut v: u32 = 0;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Keyboard"),
            w!("PrintScreenKeyForSnippingEnabled"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut _ as *mut c_void),
            Some(&mut size),
        )
    };
    r == ERROR_SUCCESS && v != 0
}

/// Screenshot overlays that freeze the screen when they appear.
pub fn is_snip_overlay(exe: &str) -> bool {
    matches!(
        exe,
        "screenclippinghost.exe"
            | "snippingtool.exe"
            | "screensketch.exe"
            | "lightshot.exe"
            | "sharex.exe"
            | "greenshot.exe"
    )
}

/// Installed by (and must be dropped on) the low-level-hook thread.
pub struct KeyboardHook(HHOOK);

impl KeyboardHook {
    pub fn install() -> Option<Self> {
        unsafe {
            let module = GetModuleHandleW(None).ok()?;
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), HINSTANCE::from(module), 0)
                .ok()
                .map(KeyboardHook)
        }
    }
}

impl Drop for KeyboardHook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
        }
    }
}
