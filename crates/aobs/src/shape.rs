//! Veil shape for translucent popups (context menus, emoji pickers…).
//!
//! A popup like Telegram's message menu is a layered window much larger than
//! the menu itself: transparent margins hold the drop shadow and the floating
//! reactions bar. A rectangular veil over it showed viewers a block of mist
//! around a rounded menu. So for such windows the veil is clipped (window
//! region) to the popup's visible shape.
//!
//! The shape comes from `PrintWindow(PW_RENDERFULLCONTENT)`: DWM renders the
//! popup with its transparent pixels as pure black (alpha is dropped). Black
//! connected to the border is "outside"; black enclosed by the menu (a dark
//! picture in it) stays covered. Sampling runs on a worker thread — it costs
//! 3–20 ms and may wait on the target app.
//!
//! Safety first — viewers must never see a part of the popup uncovered:
//! the veil is a full rectangle until two samples in a row agree (the popup
//! has stopped animating: Telegram's reactions bar slides in over ~200 ms,
//! and same-size menus lay out differently, so neither a first sample nor a
//! remembered shape can be trusted). Any change of shape or size puts the full
//! rectangle back until it settles again. That costs nothing visible: viewers
//! get seamless screen-space mist either way, and the user, through the
//! popup's transparent parts, sees the under-mirror (cloak.rs), not the veil.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, ExtCreateRegion, GetDC, ReleaseDC, SelectObject,
    SetWindowRgn, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HDC, HGDIOBJ, HRGN, RGNDATA, RGNDATAHEADER,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_LAYERED};

use crate::win::{self, Hwnd};

/// While unsettled, sample this often.
const SETTLE: Duration = Duration::from_millis(30);
/// A popup that never settles (an animated picture in it) is checked slower.
const SETTLE_SLOW: Duration = Duration::from_millis(300);
const SETTLE_PATIENCE: Duration = Duration::from_millis(2000);
/// Once shaped, re-check now and then (a reactions bar expanding…).
const RESAMPLE: Duration = Duration::from_millis(500);
/// The veil reaches this far past the popup's solid pixels (anti-aliasing).
const GROW: usize = 1;
/// A channel value at or below this counts as transparent black.
const CLEAR: u8 = 3;

#[link(name = "user32")]
extern "system" {
    fn PrintWindow(hwnd: HWND, hdc: HDC, flags: u32) -> i32;
}
const PW_RENDERFULLCONTENT: u32 = 2;

/// Is this a popup whose veil should follow its visible shape?
pub fn wants_shape(target: Hwnd) -> bool {
    let ex = unsafe { GetWindowLongPtrW(win::h(target), GWL_EXSTYLE) };
    ex & WS_EX_LAYERED.0 as isize != 0 && win::is_auxiliary(target)
}

/// Keeps one veil clipped to its popup's visible shape, once it has settled.
pub struct Shaper {
    target: Hwnd,
    size: (i32, i32),
    /// The shape the veil is clipped to right now (None = full rectangle).
    applied: Option<Vec<RECT>>,
    /// Previous sample while settling.
    prev: Option<Vec<RECT>>,
    settling_since: Instant,
    next_sample: Instant,
    pending: Option<mpsc::Receiver<Option<Vec<RECT>>>>,
}

impl Shaper {
    /// The veil starts as a full rectangle.
    pub fn new(target: Hwnd, _veil: Hwnd, size: (i32, i32)) -> Self {
        Self {
            target,
            size,
            applied: None,
            prev: None,
            settling_since: Instant::now(),
            next_sample: Instant::now(),
            pending: None,
        }
    }

    /// Full rectangle until the shape settles again.
    fn unshape(&mut self, veil: Hwnd) {
        if self.applied.take().is_some() {
            clear_region(veil);
            self.settling_since = Instant::now();
        }
    }

    fn settle_step(&self) -> Duration {
        if self.settling_since.elapsed() > SETTLE_PATIENCE {
            SETTLE_SLOW
        } else {
            SETTLE
        }
    }

    /// The popup changed size: full veil until the new shape settles.
    pub fn resized(&mut self, veil: Hwnd, size: (i32, i32)) {
        self.size = size;
        self.unshape(veil);
        self.prev = None;
        self.pending = None; // a sample of the old size is useless
        self.settling_since = Instant::now();
        self.next_sample = Instant::now();
    }

    /// Call every frame; cheap unless a sample is due or has landed.
    pub fn tick(&mut self, veil: Hwnd) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(sample) => {
                    self.pending = None;
                    self.on_sample(veil, sample);
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
            }
        }
        if Instant::now() < self.next_sample {
            return;
        }
        // Placeholder; on_sample sets the real time once the result is in.
        self.next_sample = Instant::now() + RESAMPLE;
        let (tx, rx) = mpsc::channel();
        let (target, (w, h)) = (self.target, self.size);
        let spawned = std::thread::Builder::new().name("aobs-shape".into()).spawn(move || {
            let _ = tx.send(sample(target, w, h));
        });
        if spawned.is_ok() {
            self.pending = Some(rx);
        }
    }

    fn on_sample(&mut self, veil: Hwnd, sample: Option<Vec<RECT>>) {
        let now = Instant::now();
        let Some(shape) = sample.filter(|r| !r.is_empty()) else {
            // Nothing readable (yet): full veil.
            self.unshape(veil);
            self.prev = None;
            self.next_sample = now + self.settle_step();
            return;
        };
        if self.applied.as_ref() == Some(&shape) {
            self.next_sample = now + RESAMPLE;
            return;
        }
        if self.applied.is_some() {
            // Changed under us (something sliding in?): cover it all first.
            self.unshape(veil);
        } else if self.prev.as_ref() == Some(&shape) && set_region(veil, &shape) {
            self.applied = Some(shape);
            self.prev = None;
            self.next_sample = now + RESAMPLE;
            return;
        }
        self.prev = Some(shape);
        self.next_sample = now + self.settle_step();
    }
}

/// Row runs of a mask, one RECT per run.
fn runs(mask: &[bool], w: usize, h: usize) -> Vec<RECT> {
    let mut rects = Vec::new();
    for y in 0..h {
        let mut x = 0;
        while x < w {
            if mask[y * w + x] {
                let start = x;
                while x < w && mask[y * w + x] {
                    x += 1;
                }
                rects.push(RECT { left: start as i32, top: y as i32, right: x as i32, bottom: y as i32 + 1 });
            } else {
                x += 1;
            }
        }
    }
    rects
}

/// Back to a plain rectangle (also before a pooled shell is reused).
pub fn clear_region(veil: Hwnd) {
    unsafe {
        SetWindowRgn(win::h(veil), HRGN::default(), true);
    }
}

fn set_region(veil: Hwnd, rects: &[RECT]) -> bool {
    // RGNDATA = header + rectangles, built in a u32 buffer (RECTs are 4 × i32).
    let mut buf = vec![0u32; 8 + rects.len() * 4];
    let mut bound = RECT { left: i32::MAX, top: i32::MAX, right: i32::MIN, bottom: i32::MIN };
    for (i, r) in rects.iter().enumerate() {
        bound.left = bound.left.min(r.left);
        bound.top = bound.top.min(r.top);
        bound.right = bound.right.max(r.right);
        bound.bottom = bound.bottom.max(r.bottom);
        let o = 8 + i * 4;
        buf[o] = r.left as u32;
        buf[o + 1] = r.top as u32;
        buf[o + 2] = r.right as u32;
        buf[o + 3] = r.bottom as u32;
    }
    let header = RGNDATAHEADER {
        dwSize: std::mem::size_of::<RGNDATAHEADER>() as u32,
        iType: 1, // RDH_RECTANGLES
        nCount: rects.len() as u32,
        nRgnSize: (rects.len() * 16) as u32,
        rcBound: bound,
    };
    unsafe {
        std::ptr::copy_nonoverlapping(&header as *const _ as *const u32, buf.as_mut_ptr(), 8);
        let rgn = ExtCreateRegion(None, (buf.len() * 4) as u32, buf.as_ptr() as *const RGNDATA);
        if rgn.is_invalid() {
            return false;
        }
        // The system owns the region from here on.
        SetWindowRgn(win::h(veil), rgn, true) != 0
    }
}

/// The popup's visible shape as row runs, in window coordinates.
fn sample(target: Hwnd, w: i32, h: i32) -> Option<Vec<RECT>> {
    if w <= 0 || h <= 0 || w > 4096 || h > 4096 {
        return None;
    }
    let px = grab(target, w, h)?;
    let (wu, hu) = (w as usize, h as usize);
    let clear = |i: usize| px[i * 4] <= CLEAR && px[i * 4 + 1] <= CLEAR && px[i * 4 + 2] <= CLEAR;

    // Flood the transparent margins in from the border.
    let mut outside = vec![false; wu * hu];
    let mut stack: Vec<usize> = Vec::new();
    let seed = |i: usize, outside: &mut Vec<bool>, stack: &mut Vec<usize>| {
        if !outside[i] && clear(i) {
            outside[i] = true;
            stack.push(i);
        }
    };
    for x in 0..wu {
        seed(x, &mut outside, &mut stack);
        seed((hu - 1) * wu + x, &mut outside, &mut stack);
    }
    for y in 0..hu {
        seed(y * wu, &mut outside, &mut stack);
        seed(y * wu + wu - 1, &mut outside, &mut stack);
    }
    while let Some(i) = stack.pop() {
        let (x, y) = (i % wu, i / wu);
        if x > 0 {
            seed(i - 1, &mut outside, &mut stack);
        }
        if x + 1 < wu {
            seed(i + 1, &mut outside, &mut stack);
        }
        if y > 0 {
            seed(i - wu, &mut outside, &mut stack);
        }
        if y + 1 < hu {
            seed(i + wu, &mut outside, &mut stack);
        }
    }
    // An all-black grab means PrintWindow gave us nothing useful.
    if outside.iter().all(|&o| o) {
        return None;
    }

    // Grow the shape by GROW px (separable box dilation) to cover anti-
    // aliased edges. Kept tight on purpose: the user sees any extra veil
    // through the popup's transparent margins. (The soft drop shadow reads
    // as "outside" and stays uncovered; viewers may see it faintly.)
    let dilate = |src: &[bool], horizontal: bool| -> Vec<bool> {
        let mut out = vec![false; wu * hu];
        let (lines, len) = if horizontal { (hu, wu) } else { (wu, hu) };
        let at = |line: usize, i: usize| if horizontal { line * wu + i } else { i * wu + line };
        for line in 0..lines {
            // Prefix count of set pixels along the line.
            let mut pre = vec![0u32; len + 1];
            for i in 0..len {
                pre[i + 1] = pre[i] + src[at(line, i)] as u32;
            }
            for i in 0..len {
                let a = i.saturating_sub(GROW);
                let b = (i + GROW + 1).min(len);
                out[at(line, i)] = pre[b] > pre[a];
            }
        }
        out
    };
    let solid: Vec<bool> = outside.iter().map(|&o| !o).collect();
    let grown = dilate(&dilate(&solid, true), false);
    Some(runs(&grown, wu, hu))
}

/// The window rendered by DWM into 32-bit BGRA (alpha not meaningful).
fn grab(target: Hwnd, w: i32, h: i32) -> Option<Vec<u8>> {
    unsafe {
        let screen = GetDC(HWND::default());
        let dc = CreateCompatibleDC(screen);
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, None, 0);
        let mut out = None;
        if let Ok(bmp) = bmp {
            let old = SelectObject(dc, HGDIOBJ(bmp.0));
            if PrintWindow(win::h(target), dc, PW_RENDERFULLCONTENT) != 0 && !bits.is_null() {
                let n = (w * h * 4) as usize;
                out = Some(std::slice::from_raw_parts(bits as *const u8, n).to_vec());
            }
            SelectObject(dc, old);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
        }
        let _ = DeleteDC(dc);
        ReleaseDC(HWND::default(), screen);
        out
    }
}
