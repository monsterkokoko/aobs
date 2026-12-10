//! Direct2D + DirectWrite drawing for all of aobs' own UI (tray popup,
//! settings, notches). One small D3D11 device of its own, so the UI does not
//! depend on the veil renderer's lifetime. All coordinates are logical pixels
//! (DIPs); each surface sets its DPI so text and shapes stay crisp.

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::ManuallyDrop;

use windows::core::{w, Interface, HSTRING};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{BOOL, HMODULE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_SINGLETHREADED,
    D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionDevice};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice, IDXGIFactory2};

// ------------------------------------------------------------------ colours --

pub type Color = D2D1_COLOR_F;

pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color { r, g, b, a }
}

pub const fn hex(rgb: u32, a: f32) -> Color {
    rgba(
        ((rgb >> 16) & 0xff) as f32 / 255.0,
        ((rgb >> 8) & 0xff) as f32 / 255.0,
        (rgb & 0xff) as f32 / 255.0,
        a,
    )
}

pub fn with_a(c: Color, a: f32) -> Color {
    rgba(c.r, c.g, c.b, c.a * a)
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    rgba(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t, a.a + (b.a - a.a) * t)
}

/// The aobs look: neutral graphite, flat surfaces, one solid accent.
/// No gradients, no glows: colour means state.
pub mod theme {
    use super::{hex, rgba, Color};
    /// Cool orchid: the midpoint of the old violet (#8f7dff) → pink (#f27ad1)
    /// ramp, as one flat colour. The only accent in the UI.
    pub const ACCENT: Color = hex(0xc07ce8, 1.0);
    pub const BG: Color = hex(0x141414, 1.0);
    pub const BG_POP: Color = rgba(0.11, 0.11, 0.11, 0.975);
    pub const CELL: Color = rgba(1.0, 1.0, 1.0, 0.06);
    pub const SEP: Color = rgba(1.0, 1.0, 1.0, 0.07);
    pub const HAIRLINE: Color = rgba(1.0, 1.0, 1.0, 0.08);
    pub const TEXT: Color = rgba(1.0, 1.0, 1.0, 0.95);
    pub const TEXT2: Color = rgba(1.0, 1.0, 1.0, 0.56);
    pub const TEXT3: Color = rgba(1.0, 1.0, 1.0, 0.36);
    pub const SWITCH_OFF: Color = rgba(1.0, 1.0, 1.0, 0.16);
    pub const RED: Color = hex(0xff453a, 1.0);
    pub const WHITE: Color = rgba(1.0, 1.0, 1.0, 1.0);
}

// -------------------------------------------------------------------- rects --

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 < self.x + self.w && p.1 >= self.y && p.1 < self.y + self.h
    }
    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.w - 2.0 * dx, self.h - 2.0 * dy)
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w * 0.5
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h * 0.5
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn intersect(&self, o: &R) -> R {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        R::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

fn pt(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

pub fn identity() -> Matrix3x2 {
    Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 }
}

/// Scale by `s` around (cx, cy), then move by (dx, dy).
pub fn scale_around(s: f32, cx: f32, cy: f32, dx: f32, dy: f32) -> Matrix3x2 {
    Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: cx - s * cx + dx, M32: cy - s * cy + dy }
}

pub fn mul(a: &Matrix3x2, b: &Matrix3x2) -> Matrix3x2 {
    Matrix3x2 {
        M11: a.M11 * b.M11 + a.M12 * b.M21,
        M12: a.M11 * b.M12 + a.M12 * b.M22,
        M21: a.M21 * b.M11 + a.M22 * b.M21,
        M22: a.M21 * b.M12 + a.M22 * b.M22,
        M31: a.M31 * b.M11 + a.M32 * b.M21 + b.M31,
        M32: a.M31 * b.M12 + a.M32 * b.M22 + b.M32,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular = 400,
    Semibold = 600,
    Bold = 700,
}

// ---------------------------------------------------------------------- Gfx --

pub struct Gfx {
    pub ctx: ID2D1DeviceContext,
    pub factory: ID2D1Factory1,
    pub dcomp: IDCompositionDevice,
    pub dxgi_factory: IDXGIFactory2,
    pub d3d: ID3D11Device,
    _d2d_device: ID2D1Device,
    /// Second context for `begin_anim` layers: the main one may be inside
    /// layers and clips, where switching its target isn't allowed.
    off_ctx: Option<ID2D1DeviceContext>,
    off_pool: RefCell<Vec<ID2D1Bitmap1>>,
    dwrite: IDWriteFactory,
    family: HSTRING,
    formats: RefCell<HashMap<(u32, Weight, bool), IDWriteTextFormat>>,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
    bitmaps: RefCell<HashMap<(u32, u32, u8), ID2D1Bitmap1>>,
}

fn create_d3d() -> Option<ID3D11Device> {
    let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device = None;
        let ok = unsafe {
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        };
        if ok.is_ok() {
            if let Some(d) = device {
                return Some(d);
            }
        }
    }
    None
}

impl Gfx {
    pub fn new() -> Option<Self> {
        unsafe {
            let d3d = create_d3d()?;
            let dxgi: IDXGIDevice = d3d.cast().ok()?;
            let dxgi_factory: IDXGIFactory2 = dxgi.GetAdapter().ok()?.GetParent().ok()?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi).ok()?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            let d2d_device = factory.CreateDevice(&dxgi).ok()?;
            let ctx = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE).ok()?;
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            ctx.SetUnitMode(D2D1_UNIT_MODE_DIPS);
            let off_ctx = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE).ok();
            if let Some(o) = &off_ctx {
                o.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                o.SetUnitMode(D2D1_UNIT_MODE_DIPS);
            }

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let family = pick_family(&dwrite);

            let brush = ctx.CreateSolidColorBrush(&theme::WHITE, None).ok()?;
            let f0: &ID2D1Factory = &factory;
            let round = f0
                .CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        dashCap: D2D1_CAP_STYLE_ROUND,
                        lineJoin: D2D1_LINE_JOIN_ROUND,
                        miterLimit: 10.0,
                        dashStyle: D2D1_DASH_STYLE_SOLID,
                        dashOffset: 0.0,
                    },
                    None,
                )
                .ok()?;

            let g = Self {
                ctx,
                factory,
                dcomp,
                dxgi_factory,
                d3d,
                _d2d_device: d2d_device,
                off_ctx,
                off_pool: RefCell::new(Vec::new()),
                dwrite,
                family,
                formats: RefCell::new(HashMap::new()),
                brush,
                round,
                bitmaps: RefCell::new(HashMap::new()),
            };
            // Load the font faces now (first DirectWrite use costs tens of ms),
            // not in the middle of an opening animation.
            for w in [Weight::Regular, Weight::Semibold, Weight::Bold] {
                g.measure("Скрывать на демонстрации aobs 0123", 14.0, w, 0.0); // no-i18n: font warm-up
            }
            g.warm_up();
            Some(g)
        }
    }

    /// Draw every kind of primitive once into a small offscreen bitmap:
    /// Direct2D compiles its shaders on first use (~30 ms), which would
    /// otherwise land on the first frame of an opening animation.
    fn warm_up(&self) {
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                colorContext: ManuallyDrop::new(None),
            };
            let Ok(t) = self.ctx.CreateBitmap(D2D_SIZE_U { width: 96, height: 96 }, None, 0, &props) else {
                return;
            };
            self.ctx.SetTarget(&t);
            self.ctx.BeginDraw();
            self.ctx.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
            let cv = Canvas::new(self, 1.0);
            let r = R::new(4.0, 4.0, 80.0, 60.0);
            cv.push_transform(scale_around(0.98, 40.0, 30.0, 0.0, 1.0));
            cv.push_layer(0.9, None);
            cv.shadow(r, 12.0, 6.0, 2.0, 0.5);
            cv.fill_rrect(r, 12.0, theme::BG_POP);
            cv.push_layer(1.0, Some((r, 12.0)));
            cv.fill_rrect_accent(r.inset(8.0, 8.0), 8.0, 0.8);
            cv.pop_layer();
            cv.stroke_rrect(r, 12.0, theme::HAIRLINE, 1.0);
            cv.clip(r);
            cv.text("Aa Яя", r, 14.0, Weight::Semibold, theme::TEXT, Align::Left); // no-i18n: font warm-up
            cv.para("Aa Яя", r, 12.0, Weight::Regular, theme::TEXT2, Align::Left); // no-i18n: font warm-up
            cv.unclip();
            cv.line(4.0, 4.0, 40.0, 40.0, theme::WHITE, 2.0);
            cv.arc(40.0, 40.0, 8.0, 0.0, 270.0, theme::WHITE, 1.8);
            cv.fill_circle(60.0, 60.0, 6.0, theme::WHITE);
            draw_switch(&cv, 10.0, 70.0, 0.5, 0.0, false);
            cv.eye(70.0, 20.0, 20.0, 0.0, None, 1.0);
            cv.logo(R::new(50.0, 50.0, 40.0, 40.0), 12.0);
            cv.pop_layer();
            cv.pop_transform();
            cv.begin_anim(r, 0.97, 40.0, 30.0, 0.0, 2.0, 0.8);
            cv.text("Aa Яя", r, 14.0, Weight::Semibold, theme::TEXT, Align::Left); // no-i18n: font warm-up
            cv.end_anim();
            let _ = self.ctx.EndDraw(None, None);
            self.ctx.SetTarget(None::<&ID2D1Image>);
        }
    }

    /// A drawable target bitmap of `w`×`h` px for `begin_anim`, reused
    /// across frames.
    fn off_bitmap(&self, w: u32, h: u32, scale: f32) -> Option<ID2D1Bitmap1> {
        let dpi = 96.0 * scale;
        let mut pool = self.off_pool.borrow_mut();
        let fits = |b: &ID2D1Bitmap1| unsafe {
            let sz = b.GetPixelSize();
            let (mut dx, mut dy) = (0.0, 0.0);
            b.GetDpi(&mut dx, &mut dy);
            sz.width == w && sz.height == h && (dx - dpi).abs() < 0.01
        };
        if let Some(i) = pool.iter().position(fits) {
            return Some(pool.swap_remove(i));
        }
        drop(pool);
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                colorContext: ManuallyDrop::new(None),
            };
            self.ctx.CreateBitmap(D2D_SIZE_U { width: w, height: h }, None, 0, &props).ok()
        }
    }

    fn off_return(&self, b: ID2D1Bitmap1) {
        let mut pool = self.off_pool.borrow_mut();
        pool.push(b);
        if pool.len() > 3 {
            pool.remove(0);
        }
    }

    fn format(&self, size: f32, weight: Weight, wrap: bool) -> Option<IDWriteTextFormat> {
        let key = ((size * 100.0) as u32, weight, wrap);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Some(f.clone());
        }
        unsafe {
            let f = self
                .dwrite
                .CreateTextFormat(
                    &self.family,
                    None,
                    DWRITE_FONT_WEIGHT(weight as i32),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("ru-ru"),
                )
                .ok()?;
            if wrap {
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            } else {
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                if let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(&f) {
                    let t = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        delimiter: 0,
                        delimiterCount: 0,
                    };
                    let _ = f.SetTrimming(&t, &sign);
                }
            }
            self.formats.borrow_mut().insert(key, f.clone());
            Some(f)
        }
    }

    /// Width and height of a single line (or wrapped block when `max_w` > 0).
    pub fn measure(&self, text: &str, size: f32, weight: Weight, max_w: f32) -> (f32, f32) {
        let wrap = max_w > 0.0;
        let Some(f) = self.format(size, weight, wrap) else { return (0.0, 0.0) };
        let s: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let Ok(layout) = self.dwrite.CreateTextLayout(&s, &f, if wrap { max_w } else { 100_000.0 }, 10_000.0)
            else {
                return (0.0, 0.0);
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_err() {
                return (0.0, 0.0);
            }
            (m.widthIncludingTrailingWhitespace, m.height)
        }
    }

    /// A cached device bitmap made by `make` (premultiplied BGRA rows).
    pub fn bitmap(&self, key: (u32, u32, u8), make: impl FnOnce() -> Option<(Vec<u8>, u32, u32)>) -> Option<ID2D1Bitmap1> {
        if let Some(b) = self.bitmaps.borrow().get(&key) {
            return Some(b.clone());
        }
        let (px, w, h) = make()?;
        let b = self.bitmap_from_bgra(&px, w, h)?;
        let mut map = self.bitmaps.borrow_mut();
        if map.len() > 400 {
            map.clear();
        }
        map.insert(key, b.clone());
        Some(b)
    }

    pub fn bitmap_from_bgra(&self, px: &[u8], w: u32, h: u32) -> Option<ID2D1Bitmap1> {
        unsafe {
            self.ctx
                .CreateBitmap(
                    D2D_SIZE_U { width: w, height: h },
                    Some(px.as_ptr() as *const _),
                    w * 4,
                    &D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                        colorContext: ManuallyDrop::new(None),
                    },
                )
                .ok()
        }
    }

    /// The aobs eye at `px` device pixels; `tint` None = the tray icon's own colours.
    pub fn eye(&self, px: u32, openness: f32, tint: Option<[f32; 3]>) -> Option<ID2D1Bitmap1> {
        let q = (openness.clamp(0.0, 1.0) * 24.0).round() as u32;
        let style = match tint {
            None => 0u8,
            Some(c) => 1 + ((c[0] * 3.0) as u8) * 16 + ((c[1] * 3.0) as u8) * 4 + (c[2] * 3.0) as u8,
        };
        self.bitmap((px, 10_000 + q, style), || {
            let rgba = eye_pixels(px, q as f32 / 24.0, tint);
            Some((rgba_to_pbgra(&rgba), px, px))
        })
    }
}

fn eye_pixels(px: u32, openness: f32, tint: Option<[f32; 3]>) -> Vec<u8> {
    let mut v = crate::icon::eye_rgba(px, openness, 1.0);
    if let Some(t) = tint {
        // Recolour everything except the dark pupil to the tint.
        for p in v.chunks_exact_mut(4) {
            let lum = (p[0] as f32 * 0.3 + p[1] as f32 * 0.55 + p[2] as f32 * 0.15) / 255.0;
            if lum > 0.25 {
                p[0] = (t[0] * 255.0) as u8;
                p[1] = (t[1] * 255.0) as u8;
                p[2] = (t[2] * 255.0) as u8;
            }
        }
    }
    v
}

/// Straight RGBA → premultiplied BGRA.
pub fn rgba_to_pbgra(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for p in rgba.chunks_exact(4) {
        let a = p[3] as u32;
        out.push(((p[2] as u32 * a + 127) / 255) as u8);
        out.push(((p[1] as u32 * a + 127) / 255) as u8);
        out.push(((p[0] as u32 * a + 127) / 255) as u8);
        out.push(p[3]);
    }
    out
}

fn pick_family(dw: &IDWriteFactory) -> HSTRING {
    unsafe {
        let mut coll = None;
        if dw.GetSystemFontCollection(&mut coll, false).is_ok() {
            if let Some(c) = coll {
                for name in ["Segoe UI Variable Display", "Segoe UI Variable Text", "Segoe UI"] {
                    let h = HSTRING::from(name);
                    let mut idx = 0u32;
                    let mut exists = BOOL(0);
                    if c.FindFamilyName(&h, &mut idx, &mut exists).is_ok() && exists.as_bool() {
                        return h;
                    }
                }
            }
        }
    }
    HSTRING::from("Segoe UI")
}

// -------------------------------------------------------------------- Canvas --

/// Immediate-mode drawing helpers over the shared device context.
pub struct Canvas<'a> {
    pub g: &'a Gfx,
    /// Device pixels per logical pixel.
    pub scale: f32,
    xf: RefCell<Vec<Matrix3x2>>,
    /// The context drawn into: the window's, or the offscreen one inside
    /// `begin_anim`.
    ctx: RefCell<ID2D1DeviceContext>,
    anims: RefCell<Vec<AnimLayer>>,
}

/// One `begin_anim` level.
enum AnimLayer {
    /// Drawn in place under a transform and an opacity layer.
    Direct,
    /// Drawn at rest into `bmp`; on `end_anim` it is put on screen with `m`.
    Off { bmp: ID2D1Bitmap1, dest: R, m: Matrix3x2, opacity: f32, ctx: ID2D1DeviceContext, xf: Vec<Matrix3x2> },
}

fn translate(dx: f32, dy: f32) -> Matrix3x2 {
    Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: dx, M32: dy }
}

impl<'a> Canvas<'a> {
    pub(crate) fn new(g: &'a Gfx, scale: f32) -> Self {
        Self {
            g,
            scale,
            xf: RefCell::new(vec![identity()]),
            ctx: RefCell::new(g.ctx.clone()),
            anims: RefCell::new(Vec::new()),
        }
    }

    fn ctx(&self) -> ID2D1DeviceContext {
        self.ctx.borrow().clone()
    }

    /// An opening/closing animation of everything up to `end_anim`: scale
    /// `s` around (cx, cy), move by (dx, dy), fade to `opacity`. `bounds`
    /// must hold all of it, shadow included.
    ///
    /// Text drawn under a scale (or at a fractional pixel offset) is
    /// rasterised differently — thinner — and visibly snaps back when the
    /// animation lands. So while scaled, the content is drawn at rest into
    /// an offscreen bitmap and that picture is scaled, as a compositor
    /// would; unscaled, it is drawn in place on whole device pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_anim(&self, bounds: R, s: f32, cx: f32, cy: f32, dx: f32, dy: f32, opacity: f32) {
        let k = self.scale;
        let still = (s - 1.0).abs() * bounds.w.max(bounds.h) * k < 0.5;
        let nested = self.anims.borrow().iter().any(|a| matches!(a, AnimLayer::Off { .. }));
        if !still && !nested {
            if let Some(layer) = self.begin_off(bounds, s, cx, cy, dx, dy, opacity) {
                self.anims.borrow_mut().push(layer);
                return;
            }
        }
        let (s, dx, dy) = if still { (1.0, (dx * k).round() / k, (dy * k).round() / k) } else { (s, dx, dy) };
        self.push_transform(scale_around(s, cx, cy, dx, dy));
        self.push_layer(opacity, None);
        self.anims.borrow_mut().push(AnimLayer::Direct);
    }

    #[allow(clippy::too_many_arguments)]
    fn begin_off(&self, bounds: R, s: f32, cx: f32, cy: f32, dx: f32, dy: f32, opacity: f32) -> Option<AnimLayer> {
        let off = self.g.off_ctx.as_ref()?;
        let k = self.scale;
        // Whole device pixels, so at rest the picture lines up 1:1.
        let (x0, y0) = ((bounds.x * k).floor(), (bounds.y * k).floor());
        let (x1, y1) = ((bounds.right() * k).ceil(), (bounds.bottom() * k).ceil());
        let (pw, ph) = ((x1 - x0).max(1.0) as u32, (y1 - y0).max(1.0) as u32);
        let bmp = self.g.off_bitmap(pw, ph, k)?;
        let top = *self.xf.borrow().last().unwrap();
        let m = mul(&scale_around(s, cx, cy, dx, dy), &top);
        let dest = R::new(x0 / k, y0 / k, pw as f32 / k, ph as f32 / k);
        let local = translate(-dest.x, -dest.y);
        unsafe {
            off.SetTarget(&bmp);
            off.SetDpi(96.0 * k, 96.0 * k);
            off.BeginDraw();
            off.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
            off.SetTransform(&local);
        }
        let ctx = self.ctx.replace(off.clone());
        let xf = self.xf.replace(vec![local]);
        Some(AnimLayer::Off { bmp, dest, m, opacity, ctx, xf })
    }

    pub fn end_anim(&self) {
        let Some(layer) = self.anims.borrow_mut().pop() else { return };
        match layer {
            AnimLayer::Direct => {
                self.pop_layer();
                self.pop_transform();
            }
            AnimLayer::Off { bmp, dest, m, opacity, ctx, xf } => {
                let off = self.ctx.replace(ctx);
                *self.xf.borrow_mut() = xf;
                let top = *self.xf.borrow().last().unwrap();
                unsafe {
                    let ok = off.EndDraw(None, None).is_ok();
                    off.SetTarget(None::<&ID2D1Image>);
                    let main = self.ctx();
                    if ok && opacity > 0.002 {
                        main.SetTransform(&mul(&translate(dest.x, dest.y), &m));
                        main.DrawBitmap(
                            &bmp,
                            Some(&R::new(0.0, 0.0, dest.w, dest.h).d2d()),
                            opacity.min(1.0),
                            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                            None,
                            None,
                        );
                    }
                    main.SetTransform(&top);
                }
                self.g.off_return(bmp);
            }
        }
    }

    fn solid(&self, c: Color) -> &ID2D1SolidColorBrush {
        unsafe {
            self.g.brush.SetColor(&c);
            self.g.brush.SetOpacity(1.0);
        }
        &self.g.brush
    }

    /// Multiply a transform onto the stack; pair with `pop_transform`.
    pub fn push_transform(&self, m: Matrix3x2) {
        let mut st = self.xf.borrow_mut();
        let top = *st.last().unwrap();
        let n = mul(&m, &top);
        st.push(n);
        unsafe { self.ctx().SetTransform(&n) };
    }

    pub fn pop_transform(&self) {
        let mut st = self.xf.borrow_mut();
        if st.len() > 1 {
            st.pop();
        }
        unsafe { self.ctx().SetTransform(st.last().unwrap()) };
    }

    /// Group opacity (and optional rounded clip). Pair with `pop_layer`.
    pub fn push_layer(&self, opacity: f32, clip: Option<(R, f32)>) {
        let mask: Option<ID2D1Geometry> = clip.and_then(|(r, rad)| unsafe {
            self.g
                .factory
                .CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad })
                .ok()
                .and_then(|g| g.cast().ok())
        });
        let params = D2D1_LAYER_PARAMETERS1 {
            contentBounds: D2D_RECT_F { left: -1e6, top: -1e6, right: 1e6, bottom: 1e6 },
            geometricMask: ManuallyDrop::new(mask),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: identity(),
            opacity: opacity.clamp(0.0, 1.0),
            opacityBrush: ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        unsafe { self.ctx().PushLayer(&params, None::<&ID2D1Layer>) };
        let _ = ManuallyDrop::into_inner(params.geometricMask);
    }

    /// Layer clipped to an arbitrary geometry. Pair with `pop_layer`.
    pub fn push_layer_geom(&self, geom: &ID2D1Geometry) {
        let params = D2D1_LAYER_PARAMETERS1 {
            contentBounds: D2D_RECT_F { left: -1e6, top: -1e6, right: 1e6, bottom: 1e6 },
            geometricMask: ManuallyDrop::new(Some(geom.clone())),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: identity(),
            opacity: 1.0,
            opacityBrush: ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        unsafe { self.ctx().PushLayer(&params, None::<&ID2D1Layer>) };
        let _ = ManuallyDrop::into_inner(params.geometricMask);
    }

    pub fn pop_layer(&self) {
        unsafe { self.ctx().PopLayer() };
    }

    pub fn clip(&self, r: R) {
        unsafe { self.ctx().PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
    }

    pub fn unclip(&self) {
        unsafe { self.ctx().PopAxisAlignedClip() };
    }

    pub fn fill_rect(&self, r: R, c: Color) {
        unsafe { self.ctx().FillRectangle(&r.d2d(), self.solid(c)) };
    }

    pub fn fill_rrect(&self, r: R, rad: f32, c: Color) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
        unsafe { self.ctx().FillRoundedRectangle(&rr, self.solid(c)) };
    }

    pub fn stroke_rrect(&self, r: R, rad: f32, c: Color, width: f32) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
        unsafe { self.ctx().DrawRoundedRectangle(&rr, self.solid(c), width, None) };
    }

    /// Solid accent fill.
    pub fn fill_rrect_accent(&self, r: R, rad: f32, opacity: f32) {
        if opacity <= 0.001 {
            return;
        }
        self.fill_rrect(r, rad, with_a(theme::ACCENT, opacity.min(1.0)));
    }

    /// Cheap soft drop shadow: stacked translucent rounded rects.
    pub fn shadow(&self, r: R, rad: f32, blur: f32, dy: f32, alpha: f32) {
        const N: usize = 12;
        for i in 0..N {
            let t = (i as f32 + 1.0) / N as f32;
            let e = blur * t;
            let a = alpha * (1.0 - t).powf(1.6) / N as f32 * 2.6;
            self.fill_rrect(R::new(r.x - e, r.y - e + dy, r.w + 2.0 * e, r.h + 2.0 * e), rad + e, rgba(0.0, 0.0, 0.0, a));
        }
    }

    pub fn fill_circle(&self, cx: f32, cy: f32, rad: f32, c: Color) {
        let e = D2D1_ELLIPSE { point: pt(cx, cy), radiusX: rad, radiusY: rad };
        unsafe { self.ctx().FillEllipse(&e, self.solid(c)) };
    }

    pub fn fill_circle_accent(&self, cx: f32, cy: f32, rad: f32, opacity: f32) {
        self.fill_rrect_accent(R::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0), rad, opacity);
    }

    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, width: f32) {
        unsafe { self.ctx().DrawLine(pt(x0, y0), pt(x1, y1), self.solid(c), width, &self.g.round) };
    }

    /// Polyline with round joins (icons: chevrons, checkmarks…).
    pub fn polyline(&self, pts: &[(f32, f32)], c: Color, width: f32) {
        let Some(geom) = self.path(|s| unsafe {
            s.BeginFigure(pt(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_HOLLOW);
            for p in &pts[1..] {
                s.AddLine(pt(p.0, p.1));
            }
            s.EndFigure(D2D1_FIGURE_END_OPEN);
        }) else {
            return;
        };
        unsafe { self.ctx().DrawGeometry(&geom, self.solid(c), width, &self.g.round) };
    }

    pub fn arc(&self, cx: f32, cy: f32, rad: f32, from_deg: f32, to_deg: f32, c: Color, width: f32) {
        let p = |d: f32| {
            let a = d.to_radians();
            pt(cx + rad * a.cos(), cy + rad * a.sin())
        };
        let Some(geom) = self.path(|s| unsafe {
            s.BeginFigure(p(from_deg), D2D1_FIGURE_BEGIN_HOLLOW);
            s.AddArc(&D2D1_ARC_SEGMENT {
                point: p(to_deg),
                size: D2D_SIZE_F { width: rad, height: rad },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if (to_deg - from_deg).abs() > 180.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            s.EndFigure(D2D1_FIGURE_END_OPEN);
        }) else {
            return;
        };
        unsafe { self.ctx().DrawGeometry(&geom, self.solid(c), width, &self.g.round) };
    }

    fn stops(&self, stops: &[(f32, Color)]) -> Option<ID2D1GradientStopCollection> {
        let v: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|&(position, color)| D2D1_GRADIENT_STOP { position, color }).collect();
        let rt: ID2D1RenderTarget = self.ctx().cast().ok()?;
        unsafe { rt.CreateGradientStopCollection(&v, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok() }
    }

    /// Linear gradient from `p0` to `p1`.
    pub fn lin(&self, p0: (f32, f32), p1: (f32, f32), stops: &[(f32, Color)]) -> Option<ID2D1Brush> {
        let sc = self.stops(stops)?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: pt(p0.0, p0.1), endPoint: pt(p1.0, p1.1) };
        unsafe { self.ctx().CreateLinearGradientBrush(&props, None, &sc).ok().and_then(|b| b.cast().ok()) }
    }

    /// Radial gradient around (cx, cy).
    pub fn rad(&self, cx: f32, cy: f32, rx: f32, ry: f32, stops: &[(f32, Color)]) -> Option<ID2D1Brush> {
        let sc = self.stops(stops)?;
        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
            center: pt(cx, cy),
            gradientOriginOffset: pt(0.0, 0.0),
            radiusX: rx,
            radiusY: ry,
        };
        unsafe { self.ctx().CreateRadialGradientBrush(&props, None, &sc).ok().and_then(|b| b.cast().ok()) }
    }

    pub fn fill_rrect_with(&self, r: R, rad: f32, b: &Option<ID2D1Brush>) {
        if let Some(b) = b {
            let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
            unsafe { self.ctx().FillRoundedRectangle(&rr, b) };
        }
    }

    pub fn fill_ellipse_with(&self, cx: f32, cy: f32, rx: f32, ry: f32, b: &Option<ID2D1Brush>) {
        if let Some(b) = b {
            let e = D2D1_ELLIPSE { point: pt(cx, cy), radiusX: rx, radiusY: ry };
            unsafe { self.ctx().FillEllipse(&e, b) };
        }
    }

    pub fn stroke_ellipse(&self, cx: f32, cy: f32, rx: f32, ry: f32, c: Color, width: f32) {
        let e = D2D1_ELLIPSE { point: pt(cx, cy), radiusX: rx, radiusY: ry };
        unsafe { self.ctx().DrawEllipse(&e, self.solid(c), width, None) };
    }

    /// Clip to a path (pair with `pop_layer`).
    pub fn push_clip_path(&self, geom: &ID2D1PathGeometry) {
        if let Ok(g) = geom.cast::<ID2D1Geometry>() {
            self.push_layer_geom(&g);
        }
    }

    /// Build a path geometry with a sink callback.
    pub fn path(&self, f: impl FnOnce(&ID2D1GeometrySink)) -> Option<ID2D1PathGeometry> {
        unsafe {
            let factory: &ID2D1Factory = &self.g.factory;
            let geom = factory.CreatePathGeometry().ok()?;
            let sink = geom.Open().ok()?;
            f(&sink);
            sink.Close().ok()?;
            Some(geom)
        }
    }

    pub fn fill_path(&self, geom: &ID2D1PathGeometry, c: Color) {
        unsafe { self.ctx().FillGeometry(geom, self.solid(c), None::<&ID2D1Brush>) };
    }

    pub fn fill_path_accent(&self, geom: &ID2D1PathGeometry, opacity: f32) {
        self.fill_path(geom, with_a(theme::ACCENT, opacity.clamp(0.0, 1.0)));
    }

    pub fn stroke_path(&self, geom: &ID2D1PathGeometry, c: Color, width: f32) {
        unsafe { self.ctx().DrawGeometry(geom, self.solid(c), width, &self.g.round) };
    }

    /// Single line, vertically centred in `r`, trimmed with an ellipsis.
    pub fn text(&self, s: &str, r: R, size: f32, weight: Weight, c: Color, align: Align) {
        self.text_impl(s, r, size, weight, c, align, false);
    }

    /// Wrapped paragraph from the top of `r`.
    pub fn para(&self, s: &str, r: R, size: f32, weight: Weight, c: Color, align: Align) {
        self.text_impl(s, r, size, weight, c, align, true);
    }

    fn text_impl(&self, s: &str, r: R, size: f32, weight: Weight, c: Color, align: Align, wrap: bool) {
        if c.a <= 0.002 {
            return;
        }
        let Some(f) = self.g.format(size, weight, wrap) else { return };
        if super::snapshot::headless() {
            self.check_fit(s, r, size, weight, wrap);
        }
        let w: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let _ = f.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let _ = f.SetParagraphAlignment(if wrap {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            });
            self.ctx().DrawText(
                &w,
                &f,
                &r.d2d(),
                self.solid(c),
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    pub fn image(&self, b: &ID2D1Bitmap1, r: R, opacity: f32) {
        if opacity <= 0.002 {
            return;
        }
        unsafe {
            self.ctx().DrawBitmap(
                b,
                Some(&r.d2d()),
                opacity.clamp(0.0, 1.0),
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            )
        };
    }

    /// The aobs eye, `size` logical px, centred at (cx, cy).
    pub fn eye(&self, cx: f32, cy: f32, size: f32, openness: f32, tint: Option<[f32; 3]>, opacity: f32) {
        let px = (size * self.scale).round().max(8.0) as u32;
        if let Some(b) = self.g.eye(px, openness, tint) {
            let s = px as f32 / self.scale;
            self.image(&b, R::new(cx - s * 0.5, cy - s * 0.5, s, s), opacity);
        }
    }

    /// The app logo (same drawing as the desktop icon): an accent plate with
    /// a white almond eye, dark iris ringed in accent, and a glint. Static:
    /// state lives in the status line, not in the logo.
    pub fn logo(&self, r: R, rad: f32) {
        let n = r.w;
        let (cx, cy) = (r.cx(), r.cy());
        self.fill_rrect(r, rad, theme::ACCENT);

        let w = n * 0.383;
        let h = n * 0.213;
        let big_r = (w * w + h * h) / (2.0 * h);
        let arc = |to: D2D_POINT_2F| D2D1_ARC_SEGMENT {
            point: to,
            size: D2D_SIZE_F { width: big_r, height: big_r },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        };
        let Some(almond) = self.path(|s| unsafe {
            s.BeginFigure(pt(cx - w, cy), D2D1_FIGURE_BEGIN_FILLED);
            s.AddArc(&arc(pt(cx + w, cy)));
            s.AddArc(&arc(pt(cx - w, cy)));
            s.EndFigure(D2D1_FIGURE_END_CLOSED);
        }) else {
            return;
        };
        self.fill_path(&almond, theme::WHITE);

        if let Ok(mask) = almond.cast::<ID2D1Geometry>() {
            self.push_layer_geom(&mask);
            self.fill_circle(cx, cy, n * 0.138, theme::ACCENT);
            self.fill_circle(cx, cy, n * 0.09, hex(0x1d152b, 1.0));
            self.fill_circle(cx + n * 0.048, cy - n * 0.048, n * 0.03, theme::WHITE);
            self.pop_layer();
        }
    }

    pub fn measure(&self, s: &str, size: f32, weight: Weight) -> f32 {
        self.g.measure(s, size, weight, 0.0).0
    }

    /// Renders only: note text that doesn't fit its box (a line cut with
    /// "…", a paragraph running out of the bottom), for `snapshot::render`.
    fn check_fit(&self, s: &str, r: R, size: f32, weight: Weight, wrap: bool) {
        if s.trim().is_empty() || r.w <= 0.0 {
            return;
        }
        let (w, h) = self.g.measure(s, size, weight, if wrap { r.w } else { 0.0 });
        let w_fit = s.trim_end().is_empty() || self.g.measure(s.trim_end(), size, weight, 0.0).0 <= r.w + 0.5;
        let bad = if wrap { h > r.h + 1.0 } else { !w_fit && w > r.w + 0.5 };
        if bad {
            let what = if wrap {
                format!("para {:.0}x{:.0} needs h {:.0}", r.w, r.h, h)
            } else {
                format!("line w {:.0} needs {:.0}", r.w, w)
            };
            super::snapshot::OVERFLOW.lock().unwrap().push(format!("{what} ({size}px @ {:.0},{:.0}): {s:?}", r.x, r.y));
        }
    }
}

// --------------------------------------------------------------- widgets --

/// iOS switch. `on` 0..1 (animated), `press` 0..1 stretches the knob.
pub fn draw_switch(cv: &Canvas, x: f32, cy: f32, on: f32, press: f32, on_light: bool) {
    let (w, h) = (46.0, 28.0);
    let r = R::new(x, cy - h * 0.5, w, h);
    let on_c = on.clamp(0.0, 1.0);
    if on_light {
        cv.fill_rrect(r, h * 0.5, mix(theme::SWITCH_OFF, rgba(1.0, 1.0, 1.0, 0.38), on_c));
    } else {
        cv.fill_rrect(r, h * 0.5, theme::SWITCH_OFF);
        cv.fill_rrect_accent(r, h * 0.5, on_c);
    }
    let pad = 2.0;
    let kd = h - pad * 2.0;
    let kw = kd + 6.0 * press;
    let x0 = r.x + pad;
    let x1 = r.right() - pad - kw;
    let kx = x0 + (x1 - x0) * on;
    let knob = R::new(kx, r.y + pad, kw, kd);
    cv.fill_rrect(R::new(knob.x, knob.y + 1.5, knob.w, knob.h), kd * 0.5, rgba(0.0, 0.0, 0.0, 0.18));
    cv.fill_rrect(knob, kd * 0.5, theme::WHITE);
}

pub const SWITCH_W: f32 = 46.0;

/// `›` chevron.
pub fn draw_chevron(cv: &Canvas, x: f32, cy: f32, c: Color) {
    cv.polyline(&[(x, cy - 5.0), (x + 5.0, cy), (x, cy + 5.0)], c, 1.8);
}
