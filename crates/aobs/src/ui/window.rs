//! Plain Win32 windows for aobs' own UI, drawn with Direct2D into a
//! DirectComposition swapchain (real per-pixel alpha: rounded corners, soft
//! shadows, a notch that is mostly air). Input lands in a thread-local queue
//! that the owning component drains each frame, so the winit loop does not
//! need to know about these windows at all.

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1Image, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1,
};
use windows::Win32::Graphics::DirectComposition::{IDCompositionTarget, IDCompositionVisual};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGISurface, IDXGISwapChain1, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, DeleteObject, GetMonitorInfoW, MonitorFromPoint, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::gfx::{Canvas, Gfx};
use crate::win::{self, Hwnd};

// ------------------------------------------------------------------ events --

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ev {
    /// Cursor at logical (x, y) in the window.
    Move(f32, f32),
    Leave,
    Down(f32, f32),
    Up(f32, f32),
    /// Wheel notches (positive = away from the user), can be fractional.
    Wheel(f32),
    Key(u32),
    /// A key the hook took from Windows while a combination is being read,
    /// with the modifiers held then (`mediakeys::MSG_KEY`).
    HookKey(u32, u8),
    /// A key let go (recording a macro).
    KeyUp(u32),
    /// A typed character (text fields).
    Char(char),
    /// Right button pressed at logical (x, y).
    RDown(f32, f32),
    /// Middle or side mouse button pressed (its virtual-key code: 0x04,
    /// 0x05, 0x06), for binding it.
    MouseKey(u32),
    Deactivated,
    Close,
    Dpi(f32),
}

thread_local! {
    static QUEUE: RefCell<Vec<(Hwnd, Ev)>> = const { RefCell::new(Vec::new()) };
    static HAND: RefCell<Vec<Hwnd>> = const { RefCell::new(Vec::new()) };
}

const WM_MOUSELEAVE: u32 = 0x02A3;

fn push(hwnd: HWND, ev: Ev) {
    QUEUE.with(|q| q.borrow_mut().push((hwnd.0 as isize, ev)));
}

/// Take all queued events for `hwnd`.
pub fn drain(hwnd: Hwnd) -> Vec<Ev> {
    QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        let mut out = Vec::new();
        q.retain(|(h, e)| {
            if *h == hwnd {
                out.push(*e);
                false
            } else {
                true
            }
        });
        out
    })
}

fn scale_of(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

fn lp_xy(hwnd: HWND, lp: LPARAM) -> (f32, f32) {
    let x = (lp.0 & 0xffff) as i16 as f32;
    let y = ((lp.0 >> 16) & 0xffff) as i16 as f32;
    let s = scale_of(hwnd);
    (x / s, y / s)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut t);
            let (x, y) = lp_xy(hwnd, lp);
            push(hwnd, Ev::Move(x, y));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            push(hwnd, Ev::Leave);
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            SetCapture(hwnd);
            let (x, y) = lp_xy(hwnd, lp);
            push(hwnd, Ev::Down(x, y));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let (x, y) = lp_xy(hwnd, lp);
            push(hwnd, Ev::Up(x, y));
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let (x, y) = lp_xy(hwnd, lp);
            push(hwnd, Ev::RDown(x, y));
            LRESULT(0)
        }
        WM_MBUTTONDOWN => {
            push(hwnd, Ev::MouseKey(0x04));
            LRESULT(0)
        }
        WM_XBUTTONDOWN => {
            let vk = if (wp.0 >> 16) & 0xffff == 1 { 0x05 } else { 0x06 };
            push(hwnd, Ev::MouseKey(vk));
            LRESULT(1)
        }
        WM_CHAR => {
            if let Some(c) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                push(hwnd, Ev::Char(c));
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let d = ((wp.0 >> 16) & 0xffff) as i16 as f32 / WHEEL_DELTA as f32;
            push(hwnd, Ev::Wheel(d));
            LRESULT(0)
        }
        WM_KEYDOWN => {
            push(hwnd, Ev::Key(wp.0 as u32));
            LRESULT(0)
        }
        m if m == crate::mediakeys::MSG_KEY => {
            push(hwnd, Ev::HookKey(wp.0 as u32, lp.0 as u8));
            LRESULT(0)
        }
        WM_KEYUP | WM_SYSKEYUP => {
            push(hwnd, Ev::KeyUp(wp.0 as u32));
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        // Alt combos and F10 (a key being read for a remap).
        WM_SYSKEYDOWN => {
            push(hwnd, Ev::Key(wp.0 as u32));
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xffff) as u32 == WA_INACTIVE {
                push(hwnd, Ev::Deactivated);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_MOUSEACTIVATE => {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            if ex & WS_EX_NOACTIVATE.0 as isize != 0 {
                LRESULT(MA_NOACTIVATE as isize)
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_SETCURSOR => {
            let hand = HAND.with(|h| h.borrow().contains(&(hwnd.0 as isize)));
            let id = if hand { IDC_HAND } else { IDC_ARROW };
            if let Ok(c) = LoadCursorW(None, id) {
                SetCursor(c);
            }
            LRESULT(1)
        }
        WM_CLOSE => {
            push(hwnd, Ev::Close);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (wp.0 & 0xffff) as f32;
            push(hwnd, Ev::Dpi(dpi / 96.0));
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn hinstance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).unwrap_or_default() }
}

const CLASS: PCWSTR = w!("aobs.ui");

fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: res_icon(GetSystemMetrics(SM_CXICON)).unwrap_or_default(),
            hIconSm: res_icon(GetSystemMetrics(SM_CXSMICON)).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

// --------------------------------------------------------------- monitors --

#[derive(Clone, Copy, Debug)]
pub struct Monitor {
    /// Work area in physical pixels.
    pub work: win::Rect,
    pub scale: f32,
}

pub fn monitor_at(x: i32, y: i32) -> Monitor {
    unsafe {
        let hm = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        monitor_info(hm)
    }
}

unsafe fn monitor_info(hm: windows::Win32::Graphics::Gdi::HMONITOR) -> Monitor {
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(hm, &mut mi);
    let r = mi.rcWork;
    let (mut dx, mut dy) = (96u32, 96u32);
    let _ = GetDpiForMonitor(hm, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    Monitor {
        work: win::Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top },
        scale: dx.max(96) as f32 / 96.0,
    }
}

pub fn cursor() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

// ----------------------------------------------------------------- window --

/// Our own UI is hidden from capture only while protecting (a call/stream).
/// Otherwise screenshots and recordings see it like any other window.
static CAPTURE_HIDDEN: AtomicBool = AtomicBool::new(false);

pub fn set_capture_hidden(hide: bool) {
    CAPTURE_HIDDEN.store(hide, Ordering::Relaxed);
}

/// Apply the current capture-hide state to one of our windows.
/// AOBS_SHOW_UI=1: never hide (for checking the design).
pub fn apply_capture(hwnd: Hwnd) {
    let hide = CAPTURE_HIDDEN.load(Ordering::Relaxed) && std::env::var_os("AOBS_SHOW_UI").is_none();
    let affinity = if hide { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    unsafe {
        let _ = SetWindowDisplayAffinity(win::h(hwnd), affinity);
    }
}

pub struct Spec {
    pub title: &'static str,
    /// Physical position and size.
    pub rect: win::Rect,
    pub topmost: bool,
    /// Never takes focus (notches).
    pub no_activate: bool,
    /// Shows in the taskbar / Alt-Tab.
    pub app_window: bool,
    pub exclude_from_capture: bool,
}

pub struct UiWindow {
    surface: Surface,
    pub hwnd: Hwnd,
    pub scale: f32,
    /// Physical rect on screen.
    pub rect: win::Rect,
    click_through: bool,
    visible: bool,
    /// Debug: the next `draw` goes to this PNG instead of the screen.
    pub snapshot: Option<std::path::PathBuf>,
}

impl UiWindow {
    pub fn new(g: &Gfx, spec: &Spec, scale: f32) -> Option<Self> {
        register();
        let mut ex = WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP;
        if spec.topmost {
            ex |= WS_EX_TOPMOST;
        }
        if spec.no_activate {
            ex |= WS_EX_NOACTIVATE;
        }
        ex |= if spec.app_window { WS_EX_APPWINDOW } else { WS_EX_TOOLWINDOW };
        let title: Vec<u16> = spec.title.encode_utf16().chain(std::iter::once(0)).collect();
        let r = spec.rect;
        let hwnd = unsafe {
            CreateWindowExW(
                ex,
                CLASS,
                PCWSTR(title.as_ptr()),
                WS_POPUP | if spec.app_window { WS_SYSMENU | WS_MINIMIZEBOX } else { WINDOW_STYLE(0) },
                r.x,
                r.y,
                r.w.max(1),
                r.h.max(1),
                None,
                None,
                hinstance(),
                None,
            )
            .ok()?
        };
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        }
        let hw = hwnd.0 as isize;
        if spec.exclude_from_capture {
            apply_capture(hw);
        }
        if spec.app_window {
            set_icon(hw);
        }
        let surface = Surface::new(g, hw, r.w as u32, r.h as u32, scale)?;
        Some(Self { surface, hwnd: hw, scale, rect: r, click_through: false, visible: false, snapshot: None })
    }

    pub fn show(&mut self, activate: bool) {
        if self.visible || super::snapshot::headless() {
            return;
        }
        self.visible = true;
        unsafe {
            let _ = ShowWindow(win::h(self.hwnd), if activate { SW_SHOW } else { SW_SHOWNOACTIVATE });
            if activate {
                let _ = SetForegroundWindow(win::h(self.hwnd));
            }
        }
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        unsafe {
            let _ = ShowWindow(win::h(self.hwnd), SW_HIDE);
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Move/resize (physical). Keeps z-order.
    pub fn place(&mut self, g: &Gfx, r: win::Rect, scale: f32) {
        if r == self.rect && scale == self.scale {
            return;
        }
        unsafe {
            let _ = SetWindowPos(
                win::h(self.hwnd),
                None,
                r.x,
                r.y,
                r.w,
                r.h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
        if (r.w, r.h) != (self.rect.w, self.rect.h) || scale != self.scale {
            self.surface.resize(g, r.w as u32, r.h as u32, scale);
        }
        self.rect = r;
        self.scale = scale;
    }

    /// Let clicks fall through to whatever is below (outside our shapes).
    pub fn set_click_through(&mut self, on: bool) {
        if on == self.click_through {
            return;
        }
        self.click_through = on;
        unsafe {
            let hw = win::h(self.hwnd);
            let ex = GetWindowLongPtrW(hw, GWL_EXSTYLE);
            let t = WS_EX_TRANSPARENT.0 as isize;
            SetWindowLongPtrW(hw, GWL_EXSTYLE, if on { ex | t } else { ex & !t });
        }
    }

    pub fn set_hand_cursor(&self, on: bool) {
        HAND.with(|h| {
            let mut h = h.borrow_mut();
            h.retain(|&x| x != self.hwnd);
            if on {
                h.push(self.hwnd);
            }
        });
    }

    /// Cursor in logical window coordinates (from the global cursor).
    pub fn cursor_local(&self) -> (f32, f32) {
        let (x, y) = cursor();
        ((x - self.rect.x) as f32 / self.scale, (y - self.rect.y) as f32 / self.scale)
    }

    /// Start a native window drag (call on mouse down in a title area).
    pub fn begin_drag(&self) {
        unsafe {
            let _ = ReleaseCapture();
            let _ = SendMessageW(win::h(self.hwnd), WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
        }
    }

    /// Re-read the real position (after a drag).
    pub fn refresh_rect(&mut self) {
        if let Some(r) = win::window_rect(self.hwnd) {
            self.rect = r;
        }
    }

    pub fn events(&self) -> Vec<Ev> {
        drain(self.hwnd)
    }

    pub fn draw(&mut self, g: &Gfx, f: impl FnOnce(&Canvas)) -> bool {
        if let Some(path) = self.snapshot.take() {
            return super::snapshot::render(g, self.rect.w as u32, self.rect.h as u32, self.scale, f, &path);
        }
        self.surface.draw(g, f)
    }
}

impl Drop for UiWindow {
    fn drop(&mut self) {
        HAND.with(|h| h.borrow_mut().retain(|&x| x != self.hwnd));
        let _ = drain(self.hwnd);
        unsafe {
            let _ = DestroyWindow(win::h(self.hwnd));
        }
    }
}

/// The exe's icon resource (baked by build.rs) at `px`, or None in builds
/// without it.
fn res_icon(px: i32) -> Option<HICON> {
    unsafe {
        LoadImageW(hinstance(), PCWSTR(1 as *const u16), IMAGE_ICON, px, px, LR_DEFAULTCOLOR)
            .ok()
            .map(|h| HICON(h.0))
    }
}

/// Taskbar / Alt+Tab icons sized for the window's DPI.
fn set_icon(hwnd: Hwnd) {
    let dpi = unsafe { GetDpiForWindow(win::h(hwnd)) }.max(96) as i32;
    for (base, which) in [(32, ICON_BIG), (16, ICON_SMALL)] {
        let px = base * dpi / 96;
        let icon = res_icon(px).or_else(|| make_hicon(&crate::icon::app_rgba(px as u32), px as u32));
        if let Some(icon) = icon {
            unsafe {
                SendMessageW(win::h(hwnd), WM_SETICON, WPARAM(which as usize), LPARAM(icon.0 as isize));
            }
        }
    }
}

/// HICON from straight RGBA (lives for the process; a couple are made).
fn make_hicon(rgba: &[u8], size: u32) -> Option<HICON> {
    let mut bgra = Vec::with_capacity(rgba.len());
    for p in rgba.chunks_exact(4) {
        bgra.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
    }
    let mask = vec![0u8; ((size + 15) / 16 * 2 * size) as usize];
    unsafe {
        let color = CreateBitmap(size as i32, size as i32, 1, 32, Some(bgra.as_ptr() as *const _));
        let maskb = CreateBitmap(size as i32, size as i32, 1, 1, Some(mask.as_ptr() as *const _));
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: maskb, hbmColor: color };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color);
        let _ = DeleteObject(maskb);
        icon
    }
}

// ---------------------------------------------------------------- surface --

struct Surface {
    target: Option<ID2D1Bitmap1>,
    swapchain: IDXGISwapChain1,
    _visual: IDCompositionVisual,
    _target: IDCompositionTarget,
    w: u32,
    h: u32,
    scale: f32,
}

impl Surface {
    fn new(g: &Gfx, hwnd: Hwnd, w: u32, h: u32, scale: f32) -> Option<Self> {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w,
                Height: h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let swapchain = g.dxgi_factory.CreateSwapChainForComposition(&g.d3d, &desc, None).ok()?;
            let target = g.dcomp.CreateTargetForHwnd(win::h(hwnd), true).ok()?;
            let visual = g.dcomp.CreateVisual().ok()?;
            visual.SetContent(&swapchain).ok()?;
            target.SetRoot(&visual).ok()?;
            g.dcomp.Commit().ok()?;
            Some(Self { target: None, swapchain, _visual: visual, _target: target, w, h, scale })
        }
    }

    fn resize(&mut self, g: &Gfx, w: u32, h: u32, scale: f32) {
        let (w, h) = (w.max(1), h.max(1));
        self.scale = scale;
        if (w, h) == (self.w, self.h) {
            return;
        }
        self.target = None;
        unsafe {
            g.ctx.SetTarget(None::<&ID2D1Image>);
            if self.swapchain.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)).is_ok() {
                self.w = w;
                self.h = h;
            }
        }
    }

    fn target(&mut self, g: &Gfx) -> Option<ID2D1Bitmap1> {
        if self.target.is_none() {
            unsafe {
                let surf: IDXGISurface = self.swapchain.GetBuffer(0).ok()?;
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0 * self.scale,
                    dpiY: 96.0 * self.scale,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    colorContext: ManuallyDrop::new(None),
                };
                self.target = g.ctx.CreateBitmapFromDxgiSurface(&surf, Some(&props)).ok();
            }
        }
        self.target.clone()
    }

    fn draw(&mut self, g: &Gfx, f: impl FnOnce(&Canvas)) -> bool {
        let Some(t) = self.target(g) else { return false };
        unsafe {
            let ctx = &g.ctx;
            ctx.SetTarget(&t);
            ctx.SetDpi(96.0 * self.scale, 96.0 * self.scale);
            ctx.BeginDraw();
            ctx.Clear(Some(&super::gfx::rgba(0.0, 0.0, 0.0, 0.0)));
            ctx.SetTransform(&super::gfx::identity());
            let cv = Canvas::new(g, self.scale);
            f(&cv);
            let ok = ctx.EndDraw(None, None).is_ok();
            ctx.SetTarget(None::<&ID2D1Image>);
            if !ok {
                self.target = None;
                return false;
            }
            self.swapchain.Present(0, DXGI_PRESENT(0)).is_ok()
        }
    }
}
