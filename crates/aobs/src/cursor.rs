//! Physical cursor crossing between monitors.
//!
//! Windows joins monitors by pixels: going from a 1080p laptop panel to a
//! 1440p monitor beside it, the cursor lands where the pixel rows meet, not
//! at the same height in real life, and gets stuck where Windows has no
//! neighbour even though a screen is physically there. Here a low-level mouse
//! hook sees each move before Windows clips it to the screens; when it would
//! leave the monitor the cursor is on, the point is turned into millimetres
//! (`monitors::Placed`), and the cursor is put on whichever monitor really is
//! there — at the same real height. Nothing there (above a shorter monitor):
//! it stays at the edge.
//!
//! The hook has its own thread (like `llhooks`): every mouse move in the
//! system waits for it, so it only reads a snapshot of the layout and never
//! blocks on the UI thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetClipCursor, GetCursorPos, GetMessageW, GetSystemMetrics, PeekMessageW,
    PostThreadMessageW, SetCursorPos, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK, MSG, MSLLHOOKSTRUCT,
    PM_NOREMOVE, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WH_MOUSE_LL,
    WM_MOUSEMOVE, WM_QUIT,
};

use crate::monitors::Placed;

static LAYOUT: Mutex<Vec<Placed>> = Mutex::new(Vec::new());
/// Ruler alignment is open: Windows' own crossing meanwhile.
static PAUSED: AtomicBool = AtomicBool::new(false);

/// The monitors as they really stand (from the UI thread, when they change).
pub fn set_layout(layout: Vec<Placed>) {
    *LAYOUT.lock().unwrap_or_else(|e| e.into_inner()) = layout;
}

pub fn set_paused(on: bool) {
    PAUSED.store(on, Ordering::Relaxed);
}

fn inside(r: crate::win::Rect, x: i32, y: i32) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

/// An app (a game, mostly) holds the cursor in a box: leave it alone.
fn clipped() -> bool {
    let mut c = RECT::default();
    unsafe {
        if GetClipCursor(&mut c).is_err() {
            return false;
        }
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (w, h) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        c.left > x || c.top > y || c.right < x + w || c.bottom < y + h
    }
}

/// Where the cursor should go instead of `pt`, if anywhere.
fn remap(pt: POINT) -> Option<(i32, i32)> {
    let layout = LAYOUT.try_lock().ok()?;
    if layout.len() < 2 {
        return None;
    }
    let mut cur = POINT::default();
    unsafe { GetCursorPos(&mut cur).ok()? };
    let from = *layout.iter().find(|p| inside(p.px, cur.x, cur.y))?;
    if inside(from.px, pt.x, pt.y) || clipped() {
        return None;
    }
    let (mx, my) = from.to_mm(pt.x as f32, pt.y as f32);
    let r = from.px;
    let f = from.mm;
    let others = || layout.iter().filter(|p| p.px != from.px);
    let holds = |p: &&Placed| mx >= p.mm[0] && mx < p.mm[0] + p.mm[2] && my >= p.mm[1] && my < p.mm[1] + p.mm[3];
    let within_y = |p: &&Placed| my >= p.mm[1] && my < p.mm[1] + p.mm[3];
    let within_x = |p: &&Placed| mx >= p.mm[0] && mx < p.mm[0] + p.mm[2];
    const SLACK: f32 = 2.0; // mm: monitors set edge to edge, give or take
    let near = |a: f32, b: f32| (a - b).abs();
    // A monitor right there, or across the bezel in the direction of travel.
    let dest: Option<(Placed, f32, f32)> = others().find(holds).map(|p| (*p, mx, my)).or_else(|| {
        if pt.x >= r.x + r.w {
            others()
                .filter(|p| p.mm[0] >= f[0] + f[2] - SLACK && within_y(p))
                .min_by(|a, b| near(a.mm[0], mx).total_cmp(&near(b.mm[0], mx)))
                .map(|p| (*p, p.mm[0], my))
        } else if pt.x < r.x {
            others()
                .filter(|p| p.mm[0] + p.mm[2] <= f[0] + SLACK && within_y(p))
                .min_by(|a, b| near(a.mm[0] + a.mm[2], mx).total_cmp(&near(b.mm[0] + b.mm[2], mx)))
                .map(|p| (*p, p.mm[0] + p.mm[2] - 0.01, my))
        } else {
            None
        }
        .or_else(|| {
            if pt.y >= r.y + r.h {
                others()
                    .filter(|p| p.mm[1] >= f[1] + f[3] - SLACK && within_x(p))
                    .min_by(|a, b| near(a.mm[1], my).total_cmp(&near(b.mm[1], my)))
                    .map(|p| (*p, mx, p.mm[1]))
            } else if pt.y < r.y {
                others()
                    .filter(|p| p.mm[1] + p.mm[3] <= f[1] + SLACK && within_x(p))
                    .min_by(|a, b| near(a.mm[1] + a.mm[3], my).total_cmp(&near(b.mm[1] + b.mm[3], my)))
                    .map(|p| (*p, mx, p.mm[1] + p.mm[3] - 0.01))
            } else {
                None
            }
        })
    });
    let clamp = |p: &Placed, x: f32, y: f32| {
        (
            (x.round() as i32).clamp(p.px.x, p.px.x + p.px.w - 1),
            (y.round() as i32).clamp(p.px.y, p.px.y + p.px.h - 1),
        )
    };
    Some(match dest {
        Some((d, x, y)) => {
            let (px, py) = d.to_px(x, y);
            clamp(&d, px, py)
        }
        // Nothing is really there: stay at the edge.
        None => clamp(&from, pt.x as f32, pt.y as f32),
    })
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wparam.0 as u32 == WM_MOUSEMOVE && !PAUSED.load(Ordering::Relaxed) {
        let m = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        if let Some((x, y)) = remap(m.pt) {
            if (x, y) != (m.pt.x, m.pt.y) {
                let _ = SetCursorPos(x, y);
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

/// The hook and its thread; dropping it unhooks.
pub struct CursorHook {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

impl CursorHook {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel();
        let join = std::thread::Builder::new()
            .name("aobs-cursor".into())
            .spawn(move || unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_NOREMOVE);
                let hook = GetModuleHandleW(None)
                    .ok()
                    .and_then(|m| SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), HINSTANCE::from(m), 0).ok());
                let _ = tx.send(GetCurrentThreadId());
                while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
                if let Some(h) = hook {
                    let _ = UnhookWindowsHookEx(h);
                }
            })
            .ok();
        let thread_id = if join.is_some() { rx.recv().unwrap_or(0) } else { 0 };
        Self { thread_id, join }
    }
}

impl Drop for CursorHook {
    fn drop(&mut self) {
        if self.thread_id != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}
