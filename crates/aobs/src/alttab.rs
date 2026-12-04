//! Alt+Tab during a call or stream, without the grid of previews.
//!
//! Windows 10 draws its Alt+Tab grid in a system band above every window an
//! ordinary app can create, so its live thumbnails of hidden apps can't be
//! covered. While protecting, the keyboard hook takes Alt+Tab over instead:
//! every Tab (Alt held) brings the next window straight to the front, Shift+Tab
//! the previous one, Esc goes back to where it started, releasing Alt stays.
//! Windows passed over are the real ones, so hidden apps stay under their
//! veils the whole time. Outside a call the hook lets Alt+Tab through.
//!
//! The keyboard hook shares its thread with the mouse hook, and every mouse
//! move in the system waits for that thread. So the hook only decides what to
//! swallow and hands a command over; listing windows and switching (which
//! can wait on other apps) happen on a thread of their own.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_ESCAPE, VK_LMENU, VK_MENU, VK_RMENU, VK_SHIFT, VK_TAB,
};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetWindowThreadProcessId, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowTextLengthW, IsIconic, IsWindow,
    IsWindowVisible, SetForegroundWindow, ShowWindowAsync, SwitchToThisWindow, GWL_EXSTYLE, GW_OWNER,
    KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, SW_RESTORE, SW_SHOWMINNOACTIVE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW,
};

use crate::win::{self, Hwnd};

static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The hook is in the middle of an Alt+Tab of ours (Alt still held).
static IN_SESSION: AtomicBool = AtomicBool::new(false);
static WORKER: OnceLock<Mutex<Sender<Cmd>>> = OnceLock::new();

/// Unassigned virtual key, tapped once so that releasing Alt afterwards
/// doesn't open the menu bar of the window we switched to.
const VK_MASK: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

enum Cmd {
    Start,
    Step { back: bool },
    /// Esc: back to the window it all started from.
    Cancel,
    /// Alt released: stay where we are.
    End,
}

/// Take Alt+Tab over (true while protecting).
pub fn set_active(on: bool) {
    ACTIVE.store(on, Ordering::Relaxed);
    if !on && IN_SESSION.swap(false, Ordering::Relaxed) {
        send(Cmd::End);
    }
}

fn send(cmd: Cmd) {
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new().name("aobs-alttab".into()).spawn(move || run(rx));
        Mutex::new(tx)
    });
    let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(cmd);
}

fn held(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(vk.0 as i32) < 0 }
}

/// Called from the keyboard hook for every real (not injected-by-us) key
/// event. Returns true to swallow it. Never blocks.
pub fn on_key(k: &KBDLLHOOKSTRUCT, down: bool, mark: usize) -> bool {
    let vk = k.vkCode;
    let in_session = IN_SESSION.load(Ordering::Relaxed);
    if vk == VK_TAB.0 as u32 {
        if !down {
            return in_session; // its key-down was ours
        }
        let alt = k.flags.0 & LLKHF_ALTDOWN.0 != 0;
        if !alt {
            // Alt's release slipped past us: that session is over.
            if IN_SESSION.swap(false, Ordering::Relaxed) {
                send(Cmd::End);
            }
            return false;
        }
        if !ACTIVE.load(Ordering::Relaxed) {
            return false;
        }
        if !in_session {
            IN_SESSION.store(true, Ordering::Relaxed);
            tap(VK_MASK, mark);
            send(Cmd::Start);
        }
        send(Cmd::Step { back: held(VK_SHIFT) });
        return true;
    }
    if !in_session {
        return false;
    }
    if vk == VK_ESCAPE.0 as u32 {
        if down {
            IN_SESSION.store(false, Ordering::Relaxed);
            send(Cmd::Cancel);
            return true;
        }
        return false;
    }
    if !down && [VK_MENU, VK_LMENU, VK_RMENU].iter().any(|v| v.0 as u32 == vk) {
        IN_SESSION.store(false, Ordering::Relaxed);
        send(Cmd::End);
    }
    false
}

pub const SYSTEM_GRID_CLASS: &str = "MultitaskingViewFrame";

/// Windows' own Alt+Tab grid showed up anyway (the hook answered too late
/// and Windows passed a Tab by). Its previews can't be veiled: close it with
/// Esc right away. Only with Alt held, so Win+Tab is left alone.
pub fn dismiss_system_grid(grid: Hwnd, mark: usize) {
    if !ACTIVE.load(Ordering::Relaxed) || !held(VK_MENU) || !win::is_visible(grid) {
        return;
    }
    tap(VK_ESCAPE, mark);
}

fn tap(vk: VIRTUAL_KEY, mark: usize) {
    let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: mark } },
    };
    let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

// ------------------------------------------------------------ worker side --

struct Session {
    list: Vec<Hwnd>,
    idx: usize,
    /// Minimized windows we restored while passing over them.
    restored: Vec<Hwnd>,
}

fn run(rx: Receiver<Cmd>) {
    let mut session: Option<Session> = None;
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::Start => session = Some(Session { list: switch_list(), idx: 0, restored: Vec::new() }),
            Cmd::Step { back } => {
                if let Some(s) = session.as_mut() {
                    s.step(back);
                }
            }
            Cmd::Cancel => {
                if let Some(mut s) = session.take() {
                    s.idx = 0;
                    s.activate();
                    s.finish();
                }
            }
            Cmd::End => {
                if let Some(s) = session.take() {
                    s.finish();
                }
            }
        }
    }
}

impl Session {
    fn step(&mut self, back: bool) {
        self.list.retain(|&h| unsafe { IsWindow(win::h(h)).as_bool() });
        let n = self.list.len();
        if n < 2 {
            return;
        }
        self.idx = if back { (self.idx + n - 1) % n } else { (self.idx + 1) % n };
        self.activate();
    }

    fn activate(&mut self) {
        let Some(&h) = self.list.get(self.idx) else { return };
        let hw = win::h(h);
        unsafe {
            if IsIconic(hw).as_bool() {
                let _ = ShowWindowAsync(hw, SW_RESTORE);
                if !self.restored.contains(&h) {
                    self.restored.push(h);
                }
            }
            // A background thread may not take the foreground on its own;
            // sharing the current foreground thread's input state lets it.
            let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
            let me = GetCurrentThreadId();
            let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
            let _ = SetForegroundWindow(hw);
            let _ = BringWindowToTop(hw);
            if attached {
                let _ = AttachThreadInput(me, fg_thread, false);
            }
            if GetForegroundWindow() != hw {
                SwitchToThisWindow(hw, true);
            }
        }
    }

    /// Put windows we only passed over back where they were.
    fn finish(&self) {
        let chosen = self.list.get(self.idx).copied();
        for &h in &self.restored {
            if Some(h) != chosen {
                unsafe {
                    let _ = ShowWindowAsync(win::h(h), SW_SHOWMINNOACTIVE);
                }
            }
        }
    }
}

/// Windows Alt+Tab would list, front to back; the foreground one first.
fn switch_list() -> Vec<Hwnd> {
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        let v = &mut *(lp.0 as *mut Vec<Hwnd>);
        if is_switchable(hwnd) {
            v.push(hwnd.0 as isize);
        }
        true.into()
    }
    let mut v: Vec<Hwnd> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    let fg = unsafe { GetForegroundWindow().0 as isize };
    if let Some(i) = v.iter().position(|&h| h == fg) {
        let f = v.remove(i);
        v.insert(0, f);
    }
    v
}

fn is_switchable(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || GetWindowTextLengthW(hwnd) == 0 {
            return false;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let app = ex & WS_EX_APPWINDOW.0 as isize != 0;
        if !app {
            if ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize != 0 {
                return false;
            }
            if GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.0.is_null()) {
                return false;
            }
        }
        let mut cloaked: u32 = 0;
        let ok = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut c_void, 4).is_ok();
        !(ok && cloaked != 0) && win::window_pid(hwnd.0 as isize) != std::process::id()
    }
}
