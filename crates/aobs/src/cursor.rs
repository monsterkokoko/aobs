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
//! The edge between monitors can also hold the cursor back (`set_mode`),
//! so it doesn't slip onto the next screen when aiming for a scrollbar or a
//! close button. Like Unity's pressure barriers: the push past the edge adds
//! up (in mm, like LittleBigMouse's border resistance) and fades, so a slow
//! drift never crosses; a fast move goes straight through; right after a
//! crossing the seam is free for a moment, to go back without a fight.
//!
//! The hook has its own thread (like `llhooks`): every mouse move in the
//! system waits for it, so it only reads a snapshot of the layout and never
//! blocks on the UI thread.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Mutex};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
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
/// Cross at the real height (else where Windows joins the pixels).
static PHYSICAL: AtomicBool = AtomicBool::new(false);
/// How far to push past the edge to cross, mm (f32 bits); 0 = no hold.
static EDGE_MM: AtomicU32 = AtomicU32::new(0);
/// Moving this fast towards the edge crosses at once, mm/s on the screen
/// (f32 bits); 0 = never.
static EDGE_FAST: AtomicU32 = AtomicU32::new(0);
/// The push fades with this time constant: a slow drift into the edge never
/// adds up, a deliberate shove does.
const EDGE_FADE_MS: f32 = 150.0;
/// The speed is averaged over about this long.
const SPEED_MS: f32 = 40.0;
/// After a crossing the seam doesn't hold for this long.
const GRACE_MS: u32 = 400;

/// The monitors as they really stand (from the UI thread, when they change).
pub fn set_layout(layout: Vec<Placed>) {
    *LAYOUT.lock().unwrap_or_else(|e| e.into_inner()) = layout;
}

pub fn set_paused(on: bool) {
    PAUSED.store(on, Ordering::Relaxed);
}

/// Which parts of the hook work: the real-height crossing, the edge hold
/// (push needed, mm; 0 = off) and the speed that skips it (mm/s; 0 = never).
pub fn set_mode(physical: bool, edge_mm: f32, fast_mm_s: f32) {
    PHYSICAL.store(physical, Ordering::Relaxed);
    EDGE_MM.store(edge_mm.max(0.0).to_bits(), Ordering::Relaxed);
    EDGE_FAST.store(fast_mm_s.max(0.0).to_bits(), Ordering::Relaxed);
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

/// Where the cursor should go instead of `pt`, which is off `from`: the
/// monitor really there, or the edge of `from` if nothing is.
fn remap(layout: &[Placed], from: Placed, pt: POINT) -> (i32, i32) {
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
    match dest {
        Some((d, x, y)) => {
            let (px, py) = d.to_px(x, y);
            clamp(&d, px, py)
        }
        // Nothing is really there: stay at the edge.
        None => clamp(&from, pt.x as f32, pt.y as f32),
    }
}

fn clamp(p: &Placed, x: f32, y: f32) -> (i32, i32) {
    (
        (x.round() as i32).clamp(p.px.x, p.px.x + p.px.w - 1),
        (y.round() as i32).clamp(p.px.y, p.px.y + p.px.h - 1),
    )
}

/// The cursor's recent motion and the push against an edge (hook thread
/// only).
#[derive(Clone, Copy, Default)]
struct Motion {
    /// Movement in mm, fading over `SPEED_MS`: speed = v / SPEED_MS.
    vx: f32,
    vy: f32,
    vt: u32,
    /// Which edges the push is past: 1 left, 2 right, 4 top, 8 bottom.
    side: u8,
    /// The push, mm, fading over `EDGE_FADE_MS`.
    acc: f32,
    t: u32,
    /// When the cursor last crossed (`passed` says it ever did).
    passed_t: u32,
    passed: bool,
}

thread_local! {
    static MOTION: Cell<Motion> = Cell::new(Motion::default());
}

/// mm per px on a monitor, across and down.
fn mm_per_px(p: &Placed) -> (f32, f32) {
    (p.mm[2] / p.px.w.max(1) as f32, p.mm[3] / p.px.h.max(1) as f32)
}

/// Every move: keep the speed current.
fn track(on: &Placed, cur: POINT, pt: POINT, time: u32) {
    let mut m = MOTION.get();
    let k = (-(time.wrapping_sub(m.vt) as f32) / SPEED_MS).exp();
    let (kx, ky) = mm_per_px(on);
    m.vx = m.vx * k + (pt.x - cur.x) as f32 * kx;
    m.vy = m.vy * k + (pt.y - cur.y) as f32 * ky;
    m.vt = time;
    MOTION.set(m);
}

/// The cursor is about to cross out of `from` to `pt`: hold it at the edge
/// unless it was pushed far enough, moves fast or just crossed.
fn hold(from: &Placed, pt: POINT, time: u32) -> bool {
    let need = f32::from_bits(EDGE_MM.load(Ordering::Relaxed));
    // Dragging a window or a selection to the other screen: let it go.
    if need <= 0.0 || unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0 {
        return false;
    }
    let r = from.px;
    let mut m = MOTION.get();
    if m.passed && time.wrapping_sub(m.passed_t) < GRACE_MS {
        return false;
    }
    let side = (pt.x < r.x) as u8 | ((pt.x >= r.x + r.w) as u8) << 1 | ((pt.y < r.y) as u8) << 2 | ((pt.y >= r.y + r.h) as u8) << 3;
    // Speed towards the edge(s) it's crossing, mm/s.
    let toward = [(1, -m.vx), (2, m.vx), (4, -m.vy), (8, m.vy)]
        .iter()
        .filter(|(b, _)| side & b != 0)
        .map(|&(_, v)| v)
        .fold(0.0_f32, f32::max);
    let speed = toward * 1000.0 / SPEED_MS;
    let fast = f32::from_bits(EDGE_FAST.load(Ordering::Relaxed));
    let (kx, ky) = mm_per_px(from);
    let dx = (r.x - pt.x).max(pt.x - (r.x + r.w - 1)).max(0) as f32 * kx;
    let dy = (r.y - pt.y).max(pt.y - (r.y + r.h - 1)).max(0) as f32 * ky;
    let dt = time.wrapping_sub(m.t) as f32;
    m.acc = if m.side == side { m.acc * (-dt / EDGE_FADE_MS).exp() } else { 0.0 };
    m.acc += dx + dy;
    m.side = side;
    m.t = time;
    let through = m.acc >= need || (fast > 0.0 && speed >= fast);
    if through {
        m.acc = 0.0;
        m.passed = true;
        m.passed_t = time;
    }
    MOTION.set(m);
    !through
}

/// Where the cursor should go instead of the move to `m.pt`, if anywhere.
fn steer(m: &MSLLHOOKSTRUCT) -> Option<(i32, i32)> {
    let layout = LAYOUT.try_lock().ok()?;
    if layout.len() < 2 {
        return None;
    }
    let mut cur = POINT::default();
    unsafe { GetCursorPos(&mut cur).ok()? };
    let from = *layout.iter().find(|p| inside(p.px, cur.x, cur.y))?;
    let pt = m.pt;
    track(&from, cur, pt, m.time);
    if inside(from.px, pt.x, pt.y) || clipped() {
        return None;
    }
    let to = if PHYSICAL.load(Ordering::Relaxed) {
        Some(remap(&layout, from, pt))
    } else {
        None
    };
    // Would it land on another monitor (Windows joins them where pixels meet)?
    let crossing = match to {
        Some((x, y)) => !inside(from.px, x, y),
        None => layout.iter().any(|p| p.px != from.px && inside(p.px, pt.x, pt.y)),
    };
    if crossing && hold(&from, pt, m.time) {
        return Some(clamp(&from, pt.x as f32, pt.y as f32));
    }
    to
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wparam.0 as u32 == WM_MOUSEMOVE && !PAUSED.load(Ordering::Relaxed) {
        let m = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        if let Some((x, y)) = steer(m) {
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
