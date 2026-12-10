//! Debug: draw a UI window into an offscreen bitmap and save it as PNG —
//! checking the design without putting anything on the user's screen
//! (`aobs --render-settings <dir>`).

use std::mem::ManuallyDrop;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Image, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_MAP_OPTIONS_READ,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use super::gfx::{self, Canvas, Gfx};

/// Set for `--render-settings`: windows are never shown.
pub static HEADLESS: AtomicBool = AtomicBool::new(false);

pub fn headless() -> bool {
    HEADLESS.load(Ordering::Relaxed)
}

/// Text that didn't fit while drawing (`Canvas::check_fit`); `render`
/// writes it next to the picture, into `overflow.txt` of its folder.
pub static OVERFLOW: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn report_overflow(path: &Path) {
    let lines: Vec<String> = std::mem::take(&mut *OVERFLOW.lock().unwrap());
    if lines.is_empty() {
        return;
    }
    let Some(dir) = path.parent() else { return };
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut seen = std::collections::BTreeSet::new();
    let mut out = String::new();
    for l in lines {
        if seen.insert(l.clone()) {
            out.push_str(&format!("{name}: {l}
"));
        }
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("overflow.txt")) {
        let _ = f.write_all(out.as_bytes());
    }
}

/// Draw `f` at `w`×`h` physical px and write a PNG (over a dark desktop-ish
/// background so the shadow reads like on screen).
pub fn render(g: &Gfx, w: u32, h: u32, scale: f32, f: impl FnOnce(&Canvas), path: &Path) -> bool {
    unsafe {
        let props = |opts| D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0 * scale,
            dpiY: 96.0 * scale,
            bitmapOptions: opts,
            colorContext: ManuallyDrop::new(None),
        };
        let size = D2D_SIZE_U { width: w, height: h };
        let Ok(target) = g.ctx.CreateBitmap(size, None, 0, &props(D2D1_BITMAP_OPTIONS_TARGET)) else { return false };
        let Ok(read) =
            g.ctx.CreateBitmap(size, None, 0, &props(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW))
        else {
            return false;
        };
        let ctx = &g.ctx;
        ctx.SetTarget(&target);
        ctx.SetDpi(96.0 * scale, 96.0 * scale);
        ctx.BeginDraw();
        ctx.Clear(Some(&gfx::rgba(0.11, 0.11, 0.12, 1.0)));
        ctx.SetTransform(&gfx::identity());
        let cv = Canvas::new(g, scale);
        OVERFLOW.lock().unwrap().clear();
        f(&cv);
        report_overflow(path);
        let ok = ctx.EndDraw(None, None).is_ok();
        ctx.SetTarget(None::<&ID2D1Image>);
        if !ok || read.CopyFromBitmap(None, &target, None).is_err() {
            return false;
        }
        let Ok(m) = read.Map(D2D1_MAP_OPTIONS_READ) else { return false };
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            let row = std::slice::from_raw_parts(m.bits.add(y * m.pitch as usize), w as usize * 4);
            for px in row.chunks_exact(4) {
                rgba.extend_from_slice(&[px[2], px[1], px[0], 255]); // opaque bg: no unpremultiply
            }
        }
        let _ = read.Unmap();
        std::fs::write(path, png(w, h, &rgba)).is_ok()
    }
}

/// Minimal PNG writer: RGBA8, zlib "stored" blocks (no compression needed).
pub fn png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(rgba.len() + h as usize);
    for row in rgba.chunks_exact(w as usize * 4) {
        raw.push(0); // filter: none
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65535).peekable();
    while let Some(b) = blocks.next() {
        z.push(if blocks.peek().is_none() { 1 } else { 0 });
        let n = b.len() as u16;
        z.extend_from_slice(&n.to_le_bytes());
        z.extend_from_slice(&(!n).to_le_bytes());
        z.extend_from_slice(b);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &x in data {
        c ^= x as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}
