//! Clicking a covered app that is not in front raises it to the top — above
//! our overlays — until we restack a moment later. In that gap a capture
//! could catch a frame of the real window. A low-level mouse hook sees the
//! click *before* the app does, so we lift our overlays to the topmost band
//! first; the app then rises underneath them. The hold expires shortly after
//! and normal stacking resumes.
//!
//! An app already in front raises itself too: Telegram re-raises its main
//! window on every chat switch (measured: above our overlays for 5–30 ms per
//! click, the whole window on stream for 1–4 frames). So clicks into the
//! foreground target are guarded as well — on button-up too, since the app
//! acts once the click is complete. A popup the app opens meanwhile (a menu)
//! must not end up under our lifted mirror: `release` ends the hold.
//!
//! The hook runs on the dedicated low-level-hook thread (`llhooks`): state is
//! process-wide and locked, and our windows (owned by the UI thread) are moved
//! with SWP_ASYNCWINDOWPOS so this thread never waits for the UI thread —
//! otherwise every mouse move in the system would stutter whenever it's busy.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowPos, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK, HWND_TOPMOST,
    MSLLHOOKSTRUCT, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
    WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_RBUTTONDOWN, WM_XBUTTONDOWN,
    WM_XBUTTONUP,
};

use crate::win::{self, Hwnd};

const HOLD: Duration = Duration::from_millis(450);

/// target → (veil, mirror)
static TARGETS: Mutex<Option<HashMap<Hwnd, (Hwnd, Hwnd)>>> = Mutex::new(None);
static HOLDS: Mutex<Option<HashMap<Hwnd, Instant>>> = Mutex::new(None);

pub fn set_targets(items: impl Iterator<Item = (Hwnd, Hwnd, Hwnd)>) {
    let mut t = TARGETS.lock().unwrap_or_else(|e| e.into_inner());
    let map = t.get_or_insert_with(HashMap::new);
    map.clear();
    map.extend(items.map(|(target, veil, mirror)| (target, (veil, mirror))));
}

/// Should this target's overlays stay topmost right now?
pub fn holding(target: Hwnd) -> bool {
    let mut h = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(map) = h.as_mut() else { return false };
    let now = Instant::now();
    map.retain(|_, until| *until > now);
    map.contains_key(&target)
}

/// End a hold early. Returns whether there was one.
pub fn release(target: Hwnd) -> bool {
    let mut h = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
    h.as_mut().is_some_and(|map| map.remove(&target).is_some_and(|until| until > Instant::now()))
}

fn lift(hwnd: Hwnd, after: HWND) {
    unsafe {
        let _ = SetWindowPos(
            win::h(hwnd),
            after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS,
        );
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let msg = wparam.0 as u32;
    let down = matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN);
    let up = matches!(msg, WM_LBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP);
    if code == HC_ACTION as i32 && (down || up) {
        let m = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let root = win::root_at(m.pt.x, m.pt.y);
        // Button-up only matters for the app in front (it raises itself
        // once the click completes); from behind, the press already did it.
        if root != 0 && (down || root == win::foreground()) {
            let pair = TARGETS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .and_then(|t| t.get(&root).copied());
            if let Some((veil, mirror)) = pair {
                // Mirror first, then the veil right below it (inserted after a
                // topmost window it turns topmost too). The other way round
                // the veil sat above its mirror in between — the user saw a
                // whole-window flash of mist. Meanwhile the veil stays where
                // it was, right above the target, so capture never sees it.
                lift(mirror, HWND_TOPMOST);
                lift(veil, win::h(mirror));
                HOLDS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get_or_insert_with(HashMap::new)
                    .insert(root, Instant::now() + HOLD);
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

/// Installed by (and must be dropped on) the low-level-hook thread.
pub struct MouseHook(HHOOK);

impl MouseHook {
    pub fn install() -> Option<Self> {
        unsafe {
            let module = GetModuleHandleW(None).ok()?;
            SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), HINSTANCE::from(module), 0)
                .ok()
                .map(MouseHook)
        }
    }
}

impl Drop for MouseHook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
        }
    }
}
