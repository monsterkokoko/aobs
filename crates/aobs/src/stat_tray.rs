//! Numbers that stand in the tray on their own, apart from aobs' eye: a
//! sensor (CPU load, a temperature…) or a device's charge. One icon each: the
//! thing measured drawn as a frame (a chip, a card, a battery…) filling up
//! with colour, the number inside; redrawn only when what it shows changes.
//!
//! Drawn with Direct2D in software into a WIC bitmap (no GPU device for a
//! 16 px picture once a second).

use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use windows::core::{w, HSTRING};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_SEMI_CONDENSED,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD, DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

/// What one icon shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// The number ("42", "2.4", "—").
    pub text: String,
    /// How full the frame is, 0..1 (None: empty).
    pub level: Option<f32>,
    /// The fill's colour.
    pub color: D2D1_COLOR_F,
    /// Out of touch (device asleep, no sensor): drawn faded.
    pub dim: bool,
    /// What the frame looks like.
    pub frame: Frame,
    /// A temperature: a degree ring in the corner.
    pub hot: bool,
}

/// The frame around the number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    /// A processor: pins all round.
    Chip,
    /// A graphics card: bracket and fingers.
    Card,
    /// A memory stick: fingers along the bottom.
    Stick,
    /// A drive: round corners, plugs under it.
    Drive,
    /// A router: two aerials.
    Port,
    /// A battery: a cap on top.
    Battery,
}

impl Frame {
    /// The frame for a sensor (and whether it's a temperature).
    pub fn of(s: crate::sysstats::Stat) -> (Frame, bool) {
        use crate::sysstats::Stat;
        match s {
            Stat::Cpu => (Frame::Chip, false),
            Stat::CpuTemp => (Frame::Chip, true),
            Stat::Gpu => (Frame::Card, false),
            Stat::GpuTemp => (Frame::Card, true),
            Stat::Ram => (Frame::Stick, false),
            Stat::Disk => (Frame::Drive, false),
            Stat::Net => (Frame::Port, false),
        }
    }
}

/// One icon to keep in the tray: id (`Pin::id`), look, tooltip.
pub struct Want {
    pub id: String,
    pub look: Look,
    pub tip: String,
}

struct Item {
    id: String,
    tray: TrayIcon,
    look: Look,
    light: bool,
    size: u32,
    tip: String,
}

#[derive(Default)]
pub struct StatTray {
    items: Vec<Item>,
}

impl StatTray {
    /// Make the tray hold exactly these icons (`size`: the tray's icon size).
    pub fn sync(&mut self, wanted: Vec<Want>, size: u32) {
        self.items.retain(|it| wanted.iter().any(|w| w.id == it.id));
        if wanted.is_empty() {
            return;
        }
        let light = light_taskbar();
        for w in wanted {
            let i = self.items.iter().position(|it| it.id == w.id);
            match i {
                Some(i) => {
                    let it = &mut self.items[i];
                    if it.look != w.look || it.light != light || it.size != size {
                        let icon = icon(size, &w.look, light);
                        let it = &mut self.items[i];
                        if icon.is_some() {
                            let _ = it.tray.set_icon(icon);
                        }
                        it.look = w.look;
                        it.light = light;
                        it.size = size;
                    }
                    let it = &mut self.items[i];
                    if it.tip != w.tip {
                        let _ = it.tray.set_tooltip(Some(&w.tip));
                        it.tip = w.tip;
                    }
                }
                None => {
                    let icon = icon(size, &w.look, light);
                    let make = |guid: Option<u128>| {
                        let mut b = TrayIconBuilder::new().with_id(w.id.as_str()).with_tooltip(&w.tip);
                        if let Some(i) = icon.clone() {
                            b = b.with_icon(i);
                        }
                        if let Some(g) = guid {
                            b = b.with_guid(g);
                        }
                        b.build()
                    };
                    // A GUID lets Windows remember where the user put it
                    // (shown or in the overflow); it belongs to one exe path,
                    // so without it if Windows refuses.
                    //
                    // A run that ended without taking its icons away (killed,
                    // crashed, rebuilt over) leaves them registered under the
                    // same GUID, and Windows refuses it to the next run in
                    // silence: build() still says Ok. So the old one goes
                    // first, and an icon Windows didn't take is made again
                    // without the GUID.
                    let g = guid(&w.id);
                    forget_guid(g);
                    let tray = match make(Some(g)) {
                        Ok(t) if t.rect().is_some() => Ok(t),
                        Ok(t) => {
                            drop(t);
                            crate::applog::line(&format!("tray icon {}: refused with its GUID, made without", w.id));
                            make(None)
                        }
                        Err(_) => make(None),
                    };
                    match tray {
                        Ok(tray) => self.items.push(Item { id: w.id, tray, look: w.look, light, size, tip: w.tip }),
                        Err(e) => crate::applog::line(&format!("tray icon {}: {e}", w.id)),
                    }
                }
            }
        }
    }
}

impl StatTray {
    /// One of these icons has this tray id (the pin's id).
    pub fn has(&self, id: &str) -> bool {
        self.items.iter().any(|it| it.id == id)
    }
}

/// Take an icon left under this GUID by an earlier run out of the tray.
fn forget_guid(g: u128) {
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIF_GUID, NIM_DELETE, NOTIFYICONDATAW};
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        uFlags: NIF_GUID,
        guidItem: windows::core::GUID::from_u128(g),
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

/// A stable GUID per icon and exe path.
fn guid(id: &str) -> u128 {
    let exe = std::env::current_exe().map(|p| p.display().to_string().to_lowercase()).unwrap_or_default();
    let fnv = |seed: u64| {
        format!("aobs-tray|{id}|{exe}").bytes().fold(seed, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
    };
    let (a, b) = (fnv(0xcbf29ce484222325), fnv(0x84222325cbf29ce4));
    // Version 4, variant 1 bits, so it looks like any other GUID.
    let g = ((a as u128) << 64) | b as u128;
    (g & !(0xf000u128 << 64) | (0x4000u128 << 64)) & !(0xc000u128 << 48) | (0x8000u128 << 48)
}

/// The taskbar is light (dark numbers on it).
fn light_taskbar() -> bool {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let mut v = 0u32;
    let mut len = 4u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as _),
            Some(&mut len),
        )
    };
    ok.is_ok() && v == 1
}

/// A request to the painting thread: size, look, light taskbar, where to
/// send the straight RGBA.
type Job = (u32, Look, bool, std::sync::mpsc::Sender<Option<Vec<u8>>>);

/// Draw an icon. On a thread of its own with COM in a single-threaded
/// apartment: Direct2D's WIC render target crashes on the main thread here
/// (it has no apartment of its own, only the implicit multithreaded one).
fn icon(s: u32, look: &Look, light: bool) -> Option<Icon> {
    use std::sync::mpsc::{channel, Sender};
    use std::sync::{Mutex, OnceLock};
    static JOBS: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();
    let jobs = JOBS.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        std::thread::Builder::new()
            .name("aobs-trayicons".into())
            .spawn(move || {
                unsafe {
                    let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
                }
                let p = Painter::new();
                while let Ok((s, look, light, reply)) = rx.recv() {
                    let _ = reply.send(p.paint(s, &look, light));
                }
            })
            .ok()
            .map(|_| Mutex::new(tx))
    });
    let (reply, got) = channel();
    jobs.as_ref()?.lock().ok()?.send((s, look.clone(), light, reply)).ok()?;
    let rgba = got.recv_timeout(std::time::Duration::from_secs(2)).ok()??;
    Icon::from_rgba(rgba, s, s).ok()
}

struct Painter {
    d2d: Option<ID2D1Factory>,
    dwrite: Option<IDWriteFactory>,
    wic: Option<IWICImagingFactory>,
}

impl Painter {
    fn new() -> Self {
        unsafe {
            Painter {
                d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok(),
                dwrite: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok(),
                wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok(),
            }
        }
    }

    /// `s`×`s` straight RGBA.
    fn paint(&self, s: u32, look: &Look, light: bool) -> Option<Vec<u8>> {
        self.paint_with(s, |rt, dw| unsafe { draw(rt, dw, s as f32, look, light) })
    }

    fn paint_with(&self, s: u32, f: impl Fn(&ID2D1RenderTarget, &IDWriteFactory)) -> Option<Vec<u8>> {
        let (d2d, dwrite, wic) = (self.d2d.as_ref()?, self.dwrite.as_ref()?, self.wic.as_ref()?);
        unsafe {
            let bmp = wic.CreateBitmap(s, s, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnDemand).ok()?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt: ID2D1RenderTarget = d2d.CreateWicBitmapRenderTarget(&bmp, &props).ok()?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            f(&rt, dwrite);
            rt.EndDraw(None, None).ok()?;
            let mut px = vec![0u8; (s * s * 4) as usize];
            bmp.CopyPixels(std::ptr::null(), s * 4, &mut px).ok()?;
            // Premultiplied BGRA → straight RGBA.
            for p in px.chunks_exact_mut(4) {
                let a = p[3] as f32 / 255.0;
                let un = |c: u8| if a > 0.0 { ((c as f32 / a).round()).min(255.0) as u8 } else { 0 };
                let (b, g, r) = (un(p[0]), un(p[1]), un(p[2]));
                p[0] = r;
                p[1] = g;
                p[2] = b;
            }
            Some(px)
        }
    }
}

type Brush = windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush;

/// The icon: the thing measured drawn as a frame (a chip, a card…), filling
/// up from the bottom with the meter's colour, the number inside. Drawn on
/// whole pixels: at 16–24 px anything else smears.
unsafe fn draw(rt: &ID2D1RenderTarget, dw: &IDWriteFactory, s: f32, look: &Look, light: bool) {
    let ink_c = if light { D2D1_COLOR_F { r: 0.08, g: 0.08, b: 0.09, a: 1.0 } } else { D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 } };
    let fade = if look.dim { 0.45 } else { 1.0 };
    let with_a = |c: D2D1_COLOR_F, a: f32| D2D1_COLOR_F { a: c.a * a * fade, ..c };
    let (Ok(ink), Ok(fill)) =
        (rt.CreateSolidColorBrush(&with_a(ink_c, 1.0), None), rt.CreateSolidColorBrush(&with_a(look.color, 0.42), None))
    else {
        return;
    };
    let si = s as i32;
    // Room around the body for pins, a bracket, a cap…
    let p = (si / 10).max(1);
    let b = si - 2 * p;
    let (bx, bf) = (p as f32, b as f32);
    let inner = bf - 2.0;
    let fh = (inner * look.level.unwrap_or(0.0).clamp(0.0, 1.0)).round();
    let holes = holes(si, p, look.frame, look.hot);
    px(rt, &holes, bx + 1.0, bx + 1.0 + inner - fh, inner, fh, &fill);
    frame(rt, si, p, look.frame, &holes, &ink);
    if look.hot {
        degree(rt, si, &ink);
    }
    number(rt, dw, &look.text, bx + 2.0, bx + 2.0, inner - 2.0, inner - 2.0, &ink);
}

/// A rectangle (x, y, w, h).
type Rect = [f32; 4];

/// Fill a rectangle on whole pixels, leaving the holes out.
unsafe fn px(rt: &ID2D1RenderTarget, holes: &[Rect], x: f32, y: f32, w: f32, h: f32, b: &Brush) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    if let Some((&[hx, hy, hw, hh], rest)) = holes.split_first() {
        let (hr, hb) = (hx + hw, hy + hh);
        if hx >= x + w || hr <= x || hy >= y + h || hb <= y {
            return px(rt, rest, x, y, w, h, b);
        }
        // What's left round the hole: above, below, left, right.
        px(rt, rest, x, y, w, hy - y, b);
        px(rt, rest, x, hb, w, y + h - hb, b);
        let (top, bot) = (hy.max(y), hb.min(y + h));
        px(rt, rest, x, top, hx - x, bot - top, b);
        px(rt, rest, hr, top, x + w - hr, bot - top, b);
        return;
    }
    rt.FillRectangle(&D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, b);
}

/// Where the frame is cut: the degree ring's corner, a memory stick's clips.
fn holes(s: i32, p: i32, f: Frame, hot: bool) -> Vec<Rect> {
    let b = s - 2 * p;
    let mut v = Vec::new();
    if hot {
        let d = (s / 5).max(4);
        v.push([(s - d - 1) as f32, 0.0, (d + 1) as f32, (d + 1) as f32]);
    }
    if f == Frame::Stick {
        let h = 2 + b % 2;
        let y = (p + (b - h) / 2) as f32;
        v.push([0.0, y, (p + 1) as f32, h as f32]);
        v.push([(p + b - 1) as f32, y, (p + 1) as f32, h as f32]);
    }
    v
}

/// Where pins sit along a side `b` px long, symmetric.
fn pin_offsets(b: i32) -> Vec<i32> {
    let n = if b >= 14 { 4 } else if b >= 9 && b % 2 == 1 { 3 } else { 2 };
    let half: Vec<i32> = (0..n / 2).map(|i| ((i as f32 + 0.5) * b as f32 / n as f32).floor() as i32).collect();
    let mut out = half.clone();
    if n % 2 == 1 {
        out.push((b - 1) / 2);
    }
    out.extend(half.iter().rev().map(|o| b - 1 - o));
    out
}

/// The body (`b` = s − 2p, at p,p) and what sticks out of it.
unsafe fn frame(rt: &ID2D1RenderTarget, s: i32, p: i32, f: Frame, holes: &[Rect], ink: &Brush) {
    let b = s - 2 * p;
    let (pf, bf) = (p as f32, b as f32);
    let r = |x: i32, y: i32, w: i32, h: i32| px(rt, holes, x as f32, y as f32, w as f32, h as f32, ink);
    // Round bodies leave the corner pixels out.
    let c = if matches!(f, Frame::Drive | Frame::Battery) { 1.0 } else { 0.0 };
    px(rt, holes, pf + c, pf, bf - 2.0 * c, 1.0, ink);
    px(rt, holes, pf + c, pf + bf - 1.0, bf - 2.0 * c, 1.0, ink);
    px(rt, holes, pf, pf + 1.0, 1.0, bf - 2.0, ink);
    px(rt, holes, pf + bf - 1.0, pf + 1.0, 1.0, bf - 2.0, ink);
    let bottom = p + b;
    // Gold fingers: every other pixel along the bottom, from `x0` to `x1`.
    let fingers = |x0: i32, x1: i32, skip: Option<i32>| {
        let mut x = x0;
        while x < x1 {
            if skip.map_or(true, |k| x < k || x > k + 2) {
                r(x, bottom, 1, p);
            }
            x += 2;
        }
    };
    match f {
        Frame::Chip => {
            for o in pin_offsets(b) {
                r(p + o, 0, 1, p);
                r(p + o, bottom, 1, p);
                r(0, p + o, p, 1);
                r(bottom, p + o, p, 1);
            }
        }
        // A graphics card: the bracket on the left, reaching below the
        // body, fingers under the right half.
        Frame::Card => {
            r(0, p, p, 1);
            r(0, p, 1, s - p);
            fingers(p + b / 2, p + b - 2, None);
        }
        // A memory stick: fingers all along with the key notch, the clip
        // notches in its sides.
        Frame::Stick => fingers(p + 2, p + b - 2, Some(p + b * 2 / 5)),
        // A drive: a round body, the data and power plugs under it.
        Frame::Drive => {
            let (dw, pw) = ((b / 4).max(2), (b / 3).max(3));
            r(p + 2, bottom, dw, p);
            r(p + b - 2 - pw, bottom, pw, p);
        }
        // A router: two aerials.
        Frame::Port => {
            r(p + 1, 0, 1, p);
            r(p + b - 2, 0, 1, p);
        }
        // A battery standing up: its cap on top.
        Frame::Battery => {
            let cw = b / 3 + (b - b / 3) % 2;
            r(p + (b - cw) / 2, 0, cw, p);
        }
    }
}

/// A temperature: a degree ring in the top-right corner (the frame leaves room, see `holes`).
unsafe fn degree(rt: &ID2D1RenderTarget, s: i32, ink: &Brush) {
    let d = (s / 5).max(4);
    let t = if s >= 28 { 2 } else { 1 };
    let (sf, df) = (s as f32, d as f32);
    let (x, tf) = (sf - df, t as f32);
    // A square ring without its corners reads as round.
    px(rt, &[], x + 1.0, 0.0, df - 2.0, tf, ink);
    px(rt, &[], x + 1.0, df - tf, df - 2.0, tf, ink);
    px(rt, &[], x, 1.0, tf, df - 2.0, ink);
    px(rt, &[], x + df - tf, 1.0, tf, df - 2.0, ink);
}

/// The number as big as fits the box, centred, baseline on a whole pixel.
/// Digits are about 0.7 em tall.
unsafe fn number(rt: &ID2D1RenderTarget, dwrite: &IDWriteFactory, text: &str, x: f32, y: f32, w: f32, h: f32, b: &Brush) {
    const CAP: f32 = 0.70;
    let t: Vec<u16> = text.encode_utf16().collect();
    let layout_at = |size: f32| {
        let fmt = dwrite
            .CreateTextFormat(
                &HSTRING::from("Bahnschrift"),
                None,
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_SEMI_CONDENSED,
                size,
                w!(""),
            )
            .ok()?;
        let layout = dwrite.CreateTextLayout(&t, &fmt, 1000.0, 1000.0).ok()?;
        let mut m = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut m).ok()?;
        Some((layout, m.width))
    };
    let mut size = h / CAP;
    let Some((mut layout, mut width)) = layout_at(size) else { return };
    if width > w + 1.0 {
        size *= (w + 1.0) / width;
        let Some(l) = layout_at(size) else { return };
        (layout, width) = l;
    }
    let mut line = [DWRITE_LINE_METRICS::default()];
    let mut n = 0u32;
    let _ = layout.GetLineMetrics(Some(&mut line), &mut n);
    let cap = size * CAP;
    let baseline_y = (y + (h + cap) * 0.5).round();
    let origin = D2D_POINT_2F { x: (x + (w - width) * 0.5).round(), y: baseline_y - line[0].baseline };
    rt.DrawTextLayout(origin, &layout, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
}

/// Debug (`--render-trayicons <dir>`): every frame at the usual tray sizes,
/// each at 1× as its own PNG (`{name}-{size}-{dark|light}.png`), plus a
/// sheet per size blown up 8× on a taskbar-coloured strip.
pub fn debug_render(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    let p = Painter::new();
    let c = |r: f32, g: f32, b: f32| D2D1_COLOR_F { r, g, b, a: 1.0 };
    let l = |text: &str, level: f32, color: D2D1_COLOR_F, frame: Frame, hot: bool| Look {
        text: text.into(),
        level: Some(level),
        color,
        dim: false,
        frame,
        hot,
    };
    let looks = [
        ("cpu", l("42", 0.42, c(0.20, 0.55, 0.98), Frame::Chip, false)),
        ("cpu100", l("100", 1.0, c(1.0, 0.27, 0.23), Frame::Chip, false)),
        ("cputemp", l("64", 0.64, c(1.0, 0.62, 0.04), Frame::Chip, true)),
        ("gpu", l("87", 0.87, c(0.20, 0.78, 0.35), Frame::Card, false)),
        ("gputemp", l("71", 0.71, c(1.0, 0.45, 0.23), Frame::Card, true)),
        ("ram", l("58", 0.58, c(0.69, 0.32, 0.87), Frame::Stick, false)),
        ("disk", l("12", 0.12, c(0.39, 0.82, 1.0), Frame::Drive, false)),
        ("net", l("2.4", 0.5, c(0.10, 0.66, 0.82), Frame::Port, false)),
        ("bat", l("7", 0.07, c(1.0, 0.27, 0.23), Frame::Battery, false)),
        ("bat80", l("80", 0.8, c(0.20, 0.78, 0.35), Frame::Battery, false)),
        ("off", Look { text: "—".into(), level: Some(0.0), color: c(0.5, 0.5, 0.5), dim: true, frame: Frame::Chip, hot: false }),
    ];
    for light in [false, true] {
        let theme = if light { "light" } else { "dark" };
        for s in [16u32, 20, 24, 32] {
            let imgs: Vec<_> = looks.iter().map(|(n, l)| (n, p.paint(s, l, light))).collect();
            for (n, img) in &imgs {
                if let Some(img) = img {
                    let _ = std::fs::write(dir.join(format!("{n}-{s}-{theme}.png")), crate::ui::snapshot::png(s, s, img));
                }
            }
            let k = 8u32;
            let w = (s * k + 8) * looks.len() as u32;
            let h = s * k + 8;
            let bg = if light { [238u8, 238, 238] } else { [32u8, 32, 36] };
            let mut out = vec![0u8; (w * h * 4) as usize];
            for px in out.chunks_exact_mut(4) {
                px.copy_from_slice(&[bg[0], bg[1], bg[2], 255]);
            }
            for (i, (_, img)) in imgs.iter().enumerate() {
                let Some(img) = img else { continue };
                for y in 0..s * k {
                    for x in 0..s * k {
                        let src = (((y / k) * s + x / k) * 4) as usize;
                        let a = img[src + 3] as f32 / 255.0;
                        let dx = 4 + i as u32 * (s * k + 8) + x;
                        let dst = (((4 + y) * w + dx) * 4) as usize;
                        for ch in 0..3 {
                            out[dst + ch] = (img[src + ch] as f32 * a + out[dst + ch] as f32 * (1.0 - a)).round() as u8;
                        }
                    }
                }
            }
            let path = dir.join(format!("tray-{theme}-{s}.png"));
            let _ = std::fs::write(&path, crate::ui::snapshot::png(w, h, &out));
            println!("{}", path.display());
        }
    }
}
