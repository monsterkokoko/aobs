//! Pictures of the devices on the "Девайсы" page; a device we don't know
//! gets a plain picture of its kind (`Art`).
//!
//! The AULA F75 is drawn (its light plays the effect, its keys are
//! clickable), following photos of it; any other keyboard is a flat
//! full-size layout, keys just as clickable. The PRO X SUPERLIGHT 2 and the
//! G435 are photos baked into the app (from above, at three quarters), with
//! the mouse's buttons lit over the photo; other mice, headsets and
//! anything else are faceless vector shapes.
//!
//! Everything is drawn in model units mapped into the given rect, and the
//! functions hand back where the keys / buttons ended up (for clicks).

use windows::Win32::Graphics::Direct2D::Common::{D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F};
use windows::Win32::Graphics::Direct2D::{ID2D1GeometrySink, ID2D1PathGeometry};

use super::gfx::{self, hex, rgba, with_a, Align, Canvas, Color, Weight, R};

/// Model space → the rect it's drawn into (aspect kept, centred).
#[derive(Clone, Copy)]
struct Map {
    ox: f32,
    oy: f32,
    s: f32,
}

impl Map {
    fn fit(r: R, w: f32, h: f32) -> Self {
        let s = (r.w / w).min(r.h / h);
        Self { ox: r.x + (r.w - w * s) * 0.5, oy: r.y + (r.h - h * s) * 0.5, s }
    }
    /// The same fit for a model whose box starts at (x0, y0).
    fn fit_box(r: R, x0: f32, y0: f32, w: f32, h: f32) -> Self {
        let m = Self::fit(r, w, h);
        Self { ox: m.ox - x0 * m.s, oy: m.oy - y0 * m.s, s: m.s }
    }
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + x * self.s, self.oy + y * self.s)
    }
    fn pt(&self, x: f32, y: f32) -> D2D_POINT_2F {
        D2D_POINT_2F { x: self.ox + x * self.s, y: self.oy + y * self.s }
    }
    fn r(&self, x: f32, y: f32, w: f32, h: f32) -> R {
        R::new(self.ox + x * self.s, self.oy + y * self.s, w * self.s, h * self.s)
    }
    fn d(&self, v: f32) -> f32 {
        v * self.s
    }
}

type P = (f32, f32);

/// Béziers through `pts` (Catmull-Rom), from the sink's current point
/// `pts[0]`; `wrap` closes the curve smoothly onto its start.
unsafe fn curve(s: &ID2D1GeometrySink, m: &Map, pts: &[P], wrap: bool) {
    let n = pts.len() as isize;
    let at = |i: isize| if wrap { pts[i.rem_euclid(n) as usize] } else { pts[i.clamp(0, n - 1) as usize] };
    for i in 0..if wrap { n } else { n - 1 } {
        let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
        let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
        s.AddBezier(&D2D1_BEZIER_SEGMENT { point1: m.pt(c1.0, c1.1), point2: m.pt(c2.0, c2.1), point3: m.pt(p2.0, p2.1) });
    }
}

/// A smooth closed shape through the points.
fn blob(cv: &Canvas, m: &Map, pts: &[P]) -> Option<ID2D1PathGeometry> {
    cv.path(|s| unsafe {
        s.BeginFigure(m.pt(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_FILLED);
        curve(s, m, pts, true);
        s.EndFigure(D2D1_FIGURE_END_CLOSED);
    })
}

/// Straight-edged closed figures in one path (a second figure inside the
/// first cuts a hole).
fn poly(cv: &Canvas, m: &Map, figs: &[&[P]]) -> Option<ID2D1PathGeometry> {
    cv.path(|s| unsafe {
        for f in figs {
            s.BeginFigure(m.pt(f[0].0, f[0].1), D2D1_FIGURE_BEGIN_FILLED);
            for p in &f[1..] {
                s.AddLine(m.pt(p.0, p.1));
            }
            s.EndFigure(D2D1_FIGURE_END_CLOSED);
        }
    })
}

fn hsv(h: f32, s: f32, v: f32) -> Color {
    let h = h.rem_euclid(1.0) * 6.0;
    let c = v * s;
    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
    let (r, g, b) = match h as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    rgba(r + m, g + m, b + m, 1.0)
}

/// Cheap stable hash → 0..1.
fn hash(a: u32, b: u32) -> f32 {
    let mut x = a.wrapping_mul(0x9E37_79B9) ^ b.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65535.0
}

// ------------------------------------------------------------- keyboard --

/// One key of the drawing: position and size in key units, legends, the
/// virtual key it sends (0: none we can remap, like Fn), its cap colour.
struct Key {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    top: &'static str,
    cyr: &'static str,
    vk: u32,
    cap: Cap,
}

/// The three cap colours of the board: white letters, grey-blue
/// modifiers, navy Esc / Enter / space / arrows.
#[derive(Clone, Copy, PartialEq)]
enum Cap {
    Alpha,
    Mod,
    Dark,
}

/// The key's second legend in the interface's language: the Russian
/// ЙЦУКЕН as drawn; Windows' Ukrainian (Enhanced) letters on the same keys
/// (' on `, І Ї Є for Ы Ъ Э, Ґ on \ as Ukrainian keycaps print it); none
/// in English.
fn second(kk: &Key) -> &'static str {
    use crate::i18n::Lang;
    match crate::i18n::get() {
        Lang::Ru => kk.cyr,
        Lang::En => "",
        Lang::Uk => match kk.vk {
            0xC0 => "'",
            0xDC => "Ґ",  // no-i18n
            0x53 => "І",  // no-i18n
            0xDD => "Ї",  // no-i18n
            0xDE => "Є",  // no-i18n
            _ => kk.cyr,
        },
    }
}

/// Top of the number row: the F row sits apart, a third of a key higher.
const ROW1: f32 = 1.375;

/// The AULA F75 layout (75 %): Esc, a light strip, three F groups and the
/// knob on top; Del / PgUp / PgDn / End down the right; Fn and Ctrl only
/// right of the space, arrows tucked under the right Shift.
fn f75() -> Vec<Key> {
    let mut v = Vec::new();
    let mut row = |y: f32, keys: &[(f32, &'static str, &'static str, u32, Cap)]| {
        let mut x = 0.0;
        for &(w, top, cyr, vk, cap) in keys {
            if top != "_" {
                v.push(Key { x, y, w, h: 1.0, top, cyr, vk, cap });
            }
            x += w;
        }
    };
    use Cap::*;
    const G: f32 = 1.0 / 3.0;
    row(
        0.0,
        &[
            (1.0, "Esc", "", 0x1B, Dark),
            (1.0, "_", "", 0, Alpha),
            (1.0, "F1", "", 0x70, Alpha),
            (1.0, "F2", "", 0x71, Alpha),
            (1.0, "F3", "", 0x72, Alpha),
            (1.0, "F4", "", 0x73, Alpha),
            (G, "_", "", 0, Alpha),
            (1.0, "F5", "", 0x74, Mod),
            (1.0, "F6", "", 0x75, Mod),
            (1.0, "F7", "", 0x76, Mod),
            (1.0, "F8", "", 0x77, Mod),
            (G, "_", "", 0, Alpha),
            (1.0, "F9", "", 0x78, Alpha),
            (1.0, "F10", "", 0x79, Alpha),
            (1.0, "F11", "", 0x7A, Alpha),
            (1.0, "F12", "", 0x7B, Alpha),
        ],
    );
    row(
        ROW1,
        &[
            (1.0, "~", "Ё", 0xC0, Alpha), // no-i18n
            (1.0, "1", "", 0x31, Alpha),
            (1.0, "2", "", 0x32, Alpha),
            (1.0, "3", "", 0x33, Alpha),
            (1.0, "4", "", 0x34, Alpha),
            (1.0, "5", "", 0x35, Alpha),
            (1.0, "6", "", 0x36, Alpha),
            (1.0, "7", "", 0x37, Alpha),
            (1.0, "8", "", 0x38, Alpha),
            (1.0, "9", "", 0x39, Alpha),
            (1.0, "0", "", 0x30, Alpha),
            (1.0, "-", "", 0xBD, Alpha),
            (1.0, "=", "", 0xBB, Alpha),
            (2.0, "Backspace", "", 0x08, Mod),
            (1.0, "Del", "", 0x2E, Mod),
        ],
    );
    let q = ["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "[", "]"];
    let qc = ["Й", "Ц", "У", "К", "Е", "Н", "Г", "Ш", "Щ", "З", "Х", "Ъ"]; // no-i18n
    let qv = [0x51, 0x57, 0x45, 0x52, 0x54, 0x59, 0x55, 0x49, 0x4F, 0x50, 0xDB, 0xDD];
    let mut r2: Vec<(f32, &'static str, &'static str, u32, Cap)> = vec![(1.5, "Tab", "", 0x09, Mod)];
    for i in 0..12 {
        r2.push((1.0, q[i], qc[i], qv[i], Alpha));
    }
    r2.extend([(1.5, "\\", "/", 0xDC, Alpha), (1.0, "PgUp", "", 0x21, Mod)]);
    row(ROW1 + 1.0, &r2);
    let a = ["A", "S", "D", "F", "G", "H", "J", "K", "L", ";", "'"];
    let ac = ["Ф", "Ы", "В", "А", "П", "Р", "О", "Л", "Д", "Ж", "Э"]; // no-i18n
    let av = [0x41, 0x53, 0x44, 0x46, 0x47, 0x48, 0x4A, 0x4B, 0x4C, 0xBA, 0xDE];
    let mut r3: Vec<(f32, &'static str, &'static str, u32, Cap)> = vec![(1.75, "Caps Lock", "", 0x14, Mod)];
    for i in 0..11 {
        r3.push((1.0, a[i], ac[i], av[i], Alpha));
    }
    r3.extend([(2.25, "Enter", "", 0x0D, Dark), (1.0, "PgDn", "", 0x22, Mod)]);
    row(ROW1 + 2.0, &r3);
    let z = ["Z", "X", "C", "V", "B", "N", "M", ",", ".", "/"];
    let zc = ["Я", "Ч", "С", "М", "И", "Т", "Ь", "Б", "Ю", "."]; // no-i18n
    let zv = [0x5A, 0x58, 0x43, 0x56, 0x42, 0x4E, 0x4D, 0xBC, 0xBE, 0xBF];
    let mut r4: Vec<(f32, &'static str, &'static str, u32, Cap)> = vec![(2.25, "Shift", "", 0xA0, Mod)];
    for i in 0..10 {
        r4.push((1.0, z[i], zc[i], zv[i], Alpha));
    }
    r4.extend([(1.75, "Shift", "", 0xA1, Mod), (1.0, "↑", "", 0x26, Dark), (1.0, "End", "", 0x23, Mod)]);
    row(ROW1 + 3.0, &r4);
    row(
        ROW1 + 4.0,
        &[
            (1.25, "Ctrl", "", 0xA2, Mod),
            (1.25, "Win", "", 0x5B, Mod),
            (1.25, "Alt", "", 0xA4, Mod),
            (6.25, "", "", 0x20, Dark),
            (1.25, "Fn", "", 0, Mod),
            (1.25, "Ctrl", "", 0xA3, Mod),
            (0.5, "_", "", 0, Alpha),
            (1.0, "←", "", 0x25, Dark),
            (1.0, "↓", "", 0x28, Dark),
            (1.0, "→", "", 0x27, Dark),
        ],
    );
    v
}

/// What to show on the keyboard drawing.
pub struct KbLook<'a> {
    /// Light (mode, brightness 0..4, speed 0..4) as `devices::aula`.
    pub light: (u8, u8, u8),
    /// Seconds, for the effect's motion.
    pub t: f32,
    /// Legends and fine detail (off for small drawings).
    pub detail: bool,
    /// 0..1 highlight of a key (hover / chosen), by virtual key.
    pub key_hl: &'a dyn Fn(u32) -> f32,
    /// Keys that do something else now (a mark on the cap).
    pub bound: &'a [u32],
    /// 0..1 highlight of the knob.
    pub knob_hl: f32,
    /// Accent colour for marks and highlights.
    pub accent: Color,
}

/// Where things ended up on a keyboard drawing.
pub struct KbHits {
    pub keys: Vec<(R, u32)>,
    pub knob: (f32, f32, f32),
}

const KB_W: f32 = 16.0;
const KB_H: f32 = ROW1 + 5.0;
/// Bezel round the keys: sides, top, front.
const KB_MS: f32 = 0.42;
const KB_MT: f32 = 0.48;
const KB_MB: f32 = 0.5;

/// The colour of the LED under a key. The board's LEDs have fixed colours
/// (filmed: every effect only changes their brightness): cyan almost
/// everywhere, red under the digits, pink and blue in the F row, pink under
/// Q / W, green down the right edge, violet round the arrows.
fn key_colour(kx: f32, row: i32) -> Color {
    let h = match row {
        0 if kx < 1.0 => 0.62,
        0 if kx > 15.0 => 0.33,
        0 => {
            // Each F group: blue at its ends, pink in the middle.
            let g = [2.0, 6.0 + 1.0 / 3.0, 10.0 + 2.0 / 3.0].iter().map(|s| (kx - s) / 4.0).find(|g| (0.0..1.0).contains(g)).unwrap_or(0.0);
            if !(0.25..=0.75).contains(&g) { 0.63 } else { 0.93 }
        }
        1 if kx < 2.0 => 0.49,
        1 if kx < 10.0 => 0.99,
        1 if kx < 13.5 => 0.48,
        1 => 0.42,
        2 if (1.5..3.5).contains(&kx) => 0.8,
        3 if (1.75..3.5).contains(&kx) => 0.74,
        2 | 3 if kx > 15.0 => 0.38,
        4 if kx >= 13.0 => 0.8,
        5 if kx >= 12.5 => 0.8,
        _ => 0.5,
    };
    hsv(h, 0.8, 1.0)
}

/// The light under one key: colour and 0..1 strength, per effect. Shapes and
/// periods follow the board as filmed at speed 3; each speed step is
/// another share of that (breathing: 0.62 s × (5 − speed)).
fn light_at(mode: u8, speed: u8, nx: f32, ny: f32, idx: u32, t: f32) -> (Color, f32) {
    use std::f32::consts::TAU;
    let tt = t * 2.0 / (5 - speed.min(4)) as f32;
    let (kx, ky) = (nx * KB_W, ny * KB_H);
    let row = if ky < 1.0 { 0 } else { ((ky - ROW1).floor() as i32 + 1).clamp(1, 5) };
    let col = key_colour(kx, row);
    let ph = |period: f32| (tt / period).fract();
    let bell = |d: f32, w: f32| (-(d / w) * (d / w)).exp();
    // Rows are about 1/2.7 as far apart as the board is wide.
    let ay = ny / 2.7;
    // Reactive effects: a few made-up presses play over and over.
    let near = |life: f32, rad: f32| -> f32 {
        let mut best: f32 = 0.0;
        let slot = (tt / 0.38).floor() as u32;
        for k in 0..4u32 {
            let s = slot.wrapping_sub(k);
            let age = tt - s as f32 * 0.38;
            let d = (nx - hash(s, 3)).hypot((ny - hash(s, 5)) / 2.7);
            if age >= 0.0 && age < life && d < rad {
                best = best.max((1.0 - age / life) * (1.0 - d / rad * 0.5));
            }
        }
        best
    };
    // Two slanted (\) bands, the full board high, run left and right from a press.
    let ripple = |w: f32| -> f32 {
        let mut best: f32 = 0.0;
        let slot = (tt / 0.9).floor() as u32;
        for k in 0..3u32 {
            let s = slot.wrapping_sub(k);
            let age = tt - s as f32 * 0.9;
            if age >= 0.0 {
                let (cx, cy) = (hash(s, 3), hash(s, 5));
                let u = (nx - cx - (ny - cy) * 0.2).abs();
                let band = ((w - (u - age * 0.9).abs()) / 0.03).clamp(0.0, 1.0);
                best = best.max(band * (1.0 - age / 1.8).max(0.0));
            }
        }
        best
    };
    let a = match mode {
        0 => 1.0,
        // The whole board breathes, starting dark.
        2 => (0.5 - 0.5 * (ph(1.234) * TAU).cos()).powf(0.7),
        // A wide dark wave runs left to right, the top a little ahead.
        4 => 1.0 - 0.95 * bell(nx + (0.4 - ny) * 0.25 - (ph(1.2) * 1.8 - 0.4), 0.22),
        // Dark rings spread from the middle to both sides.
        5 => {
            let d = (nx - 0.5).hypot(ay - 0.5 / 2.7);
            let r = ph(1.18) * 0.6;
            1.0 - 0.9 * bell(d - r, 0.06).max(bell(d - r + 0.3, 0.06))
        }
        // Lit, with a faint shimmer flowing right.
        6 => 0.86 + 0.14 * (nx * 18.0 - ph(0.4) * TAU + ny * 4.0).sin(),
        // Lit, keys dip briefly here and there.
        7 => {
            let s = (tt / 0.4).floor() as u32;
            1.0 - 0.35 * f32::from(hash(idx, s) > 0.88) * (1.0 - ph(0.4))
        }
        // Dark; from a pressed key light spreads sideways over the whole
        // board in half a second, then fades.
        8 => {
            let mut best: f32 = 0.0;
            let slot = (tt / 0.9).floor() as u32;
            for k in 0..3u32 {
                let s = slot.wrapping_sub(k);
                let age = tt - s as f32 * 0.9;
                if age >= 0.0 && (nx - hash(s, 3)).abs() < age * 2.0 + 0.05 {
                    best = best.max((1.0 - age / 1.3).max(0.0));
                }
            }
            best
        }
        // Lit; dark slanted bands run both ways from a pressed key.
        11 => 1.0 - ripple(0.065),
        // A pressed key lights up with the keys round it, then fades.
        10 => near(0.9, 0.09),
        // Light runs out from a pressed key along its row and fades.
        9 => {
            let mut best: f32 = 0.0;
            let slot = (tt / 0.45).floor() as u32;
            for k in 0..4u32 {
                let s = slot.wrapping_sub(k);
                let age = tt - s as f32 * 0.45;
                let (cx, cy) = (hash(s, 3), hash(s, 5));
                let d = (nx - cx).abs() - age * 0.5;
                if (ny - cy).abs() < 0.12 && d < 0.04 {
                    best = best.max((1.0 - age / 1.6).max(0.0));
                }
            }
            best
        }
        // Dark; a patch of light goes round the board clockwise from the top
        // left, gathers in the middle and pulses, then bursts over the whole
        // board and goes out from the middle.
        12 => {
            use std::f32::consts::PI;
            let p = ph(5.1) * 5.1;
            let lerp = |a: f32, b: f32, k: f32| a + (b - a) * k;
            let spot = |cx: f32, cy: f32, rx: f32| {
                let d = ((nx - cx) / rx).hypot((ay - cy) / (rx * 0.65));
                (1.0 - (d - 1.0) / 0.25).clamp(0.0, 1.0)
            };
            let mid = 0.17;
            let l = if p < 2.7 {
                let w = -0.75 * PI + p / 2.7 * 2.25 * PI;
                spot(0.5 + 0.38 * w.cos(), 0.185 + 0.15 * w.sin(), 0.2)
            } else if p < 2.95 {
                let k = (p - 2.7) / 0.25;
                spot(0.5, lerp(0.035, mid, k), lerp(0.2, 0.14, k))
            } else if p < 4.25 {
                spot(0.5, mid, 0.11 + 0.03 * ((p - 2.95) / 0.75 * TAU).cos())
            } else if p < 4.37 {
                spot(0.5, mid, lerp(0.13, 1.2, (p - 4.25) / 0.12))
            } else if p < 4.74 {
                1.0
            } else if p < 4.99 {
                let hole = (p - 4.74) / 0.25 * 0.75;
                let d = (nx - 0.5).hypot((ay - mid) / 0.65);
                ((d - hole) / 0.05).clamp(0.0, 1.0)
            } else {
                0.0
            };
            0.03 + 0.97 * l
        }
        // Dark; a short run of light goes round the edge.
        13 => {
            let p = ph(2.7);
            let (ex, ey) = ((nx - 0.5).abs() * 2.0, (ny - 0.5).abs() * 2.0);
            let edge = ex.max(ey) > 0.7;
            let along = if ny < 0.5 { nx * 0.5 } else { 1.0 - nx * 0.5 };
            let d = (along - p).rem_euclid(1.0);
            if edge { 0.05 + 0.95 * (1.0 - d / 0.18).max(0.0) } else { 0.05 }
        }
        // A lit sector sweeps round the middle.
        14 => {
            let ang = (ny - 0.5).atan2((nx - 0.5) * 2.7) / TAU + 0.5;
            let d = (ang - ph(2.0)).rem_euclid(1.0);
            0.08 + 0.92 * (1.0 - d / 0.35).max(0.0)
        }
        // A snake of light runs along the rows, back and forth.
        15 => {
            let along = row as f32 * 16.0 + if row % 2 == 0 { kx } else { 16.0 - kx };
            let d = (ph(2.7) * 96.0 - along).rem_euclid(96.0);
            0.05 + 0.95 * (1.0 - d / 24.0).max(0.0)
        }
        // Keys twinkle on and off at random.
        16 => (0.5 + 0.5 * (tt * 4.0 + hash(idx, 4) * TAU).sin()).powf(2.0),
        // Lit bands open from the middle to the sides.
        17 => 0.05 + 0.95 * bell((nx - 0.5).abs() - ph(1.4) * 0.7, 0.13),
        // A diagonal band of light sweeps across and back.
        18 => {
            let p = ph(1.96);
            let x0 = if p < 0.5 { p * 2.0 } else { 2.0 - p * 2.0 } * 1.6 - 0.3;
            0.05 + 0.95 * bell(nx + ny * 0.35 - x0, 0.2)
        }
        // A zigzag line of light moves along the board.
        19 => {
            let y = 0.5 + 0.42 * (nx * 1.5 * TAU - ph(0.81) * TAU).sin();
            0.05 + 0.95 * bell(ny - y, 0.16)
        }
        20 => 0.0,
        _ => 1.0,
    };
    (col, a.clamp(0.0, 1.0))
}

/// Moves on its own (needs frames while shown).
pub fn light_moves(mode: u8) -> bool {
    !matches!(mode, 0 | 20)
}

/// Opaque colour from 0xRRGGBB.
fn c(x: u32) -> Color {
    hex(x, 1.0)
}

/// The keyboard. `r` is the space for it; returns key and knob positions.
pub fn keyboard(cv: &Canvas, r: R, look: &KbLook) -> KbHits {
    let (cw, ch) = (KB_W + 2.0 * KB_MS, KB_H + KB_MT + KB_MB);
    // A little room above for the cable's plug.
    let up = 0.16;
    let m = Map::fit_box(r, 0.0, -up, cw, ch + up);
    // Key units → model.
    let k = |x: f32, y: f32, w: f32, h: f32| m.r(KB_MS + x, KB_MT + y, w, h);
    let case = m.r(0.0, 0.0, cw, ch);
    let crad = m.d(0.3);
    cv.shadow(case.inset(m.d(0.2), m.d(0.1)), crad, m.d(0.55), m.d(0.25), 0.75);
    // The cable's plug, top left (the wired board).
    cv.fill_rrect(m.r(KB_MS + 2.45, -up, 0.64, up + 0.1), m.d(0.05), c(0xaeb2b8));
    // Case: off-white plastic, a shade darker toward the front edge.
    let b = cv.lin((case.x, case.y), (case.x, case.bottom()), &[(0.0, c(0xf3f2ef)), (0.7, c(0xe7e6e2)), (1.0, c(0xd2d1cc))]);
    cv.fill_rrect_with(case, crad, &b);
    cv.stroke_rrect(case.inset(0.5, 0.5), crad, rgba(1.0, 1.0, 1.0, 0.8), 1.0);
    // Where the top meets the front chamfer.
    let (_, ly) = m.p(0.0, ch - 0.13);
    cv.line(case.x + crad, ly, case.right() - crad, ly, rgba(0.0, 0.0, 0.0, 0.07), m.d(0.02).max(1.0));

    let (mode, bright, speed) = look.light;
    // Brightness 0 is dark on the board.
    let lvl = [0.0, 0.45, 0.65, 0.83, 1.0][bright.min(4) as usize];
    let lit = |nx: f32, ny: f32, i: u32| -> (Color, f32) {
        if mode == 20 {
            return (gfx::theme::WHITE, 0.0);
        }
        let (col, a) = light_at(mode, speed, nx, ny, i, look.t);
        (col, a * lvl)
    };

    // The dark plate in its frames: Esc, the three F groups, and the main
    // block with a notch where the arrows step down.
    let frame = c(0x2e2d2b);
    let e = 0.07;
    let fr = m.d(0.1);
    for (x, w) in [(0.0, 1.0), (2.0, 4.0), (6.0 + 1.0 / 3.0, 4.0), (10.0 + 2.0 / 3.0, 4.0)] {
        cv.fill_rrect(k(x - e, -e, w + 2.0 * e, 1.0 + 2.0 * e), fr, frame);
    }
    let (y0, y1, yn) = (ROW1 - e, KB_H + e, ROW1 + 4.0 + 0.02);
    let main = [(-e, y0), (KB_W + e, y0), (KB_W + e, y1), (13.0 - e, y1), (13.0 - e, yn), (12.5 + e, yn), (12.5 + e, y1), (-e, y1)];
    let main: Vec<P> = main.iter().map(|&(x, y)| (KB_MS + x, KB_MT + y)).collect();
    if let Some(g) = poly(cv, &m, &[&main]) {
        cv.fill_path(&g, frame);
    }
    // The indicator strip between Esc and F1: its own white light, set
    // only by Fn + Left Shift on the board, so it isn't drawn lit.
    cv.fill_rrect(k(1.45, 0.12, 0.1, 0.76), m.d(0.05), c(0x34332f));

    let keys = f75();
    let mut hits = Vec::with_capacity(keys.len());
    let pad = 0.03;
    let key_r = |kk: &Key| k(kk.x + pad, kk.y + pad, kk.w - 2.0 * pad, 1.0 - 2.0 * pad);
    let norm = |kk: &Key| ((kk.x + kk.w * 0.5) / KB_W, (kk.y + 0.5) / KB_H);
    // Light first: it glows on the plate around each cap.
    for (i, kk) in keys.iter().enumerate() {
        let (nx, ny) = norm(kk);
        let (col, a) = lit(nx, ny, i as u32);
        if a < 0.01 {
            continue;
        }
        let kr = key_r(kk);
        for (ex, al) in [(0.12, 0.25), (0.07, 0.4), (0.03, 0.7)] {
            cv.fill_rrect(kr.inset(-m.d(ex), -m.d(ex)), m.d(0.1 + ex), with_a(col, al * a));
        }
    }
    // Caps: a skirt, and the smaller top a bit up from its centre, as a
    // sculpted cap looks from above.
    for (i, kk) in keys.iter().enumerate() {
        let kr = key_r(kk);
        let hl = if kk.vk != 0 { (look.key_hl)(kk.vk) } else { 0.0 };
        let (skirt, top, legend) = match kk.cap {
            Cap::Alpha => (c(0xd2d2ce), c(0xf4f4f1), c(0x1e2026)),
            Cap::Mod => (c(0xa2b0bf), c(0xc6d1dc), c(0x27303c)),
            Cap::Dark => (c(0x14161e), c(0x262a3c), c(0xdfe3ee)),
        };
        let (nx, ny) = norm(kk);
        let (lc, la) = lit(nx, ny, i as u32);
        let rad = m.d(0.09);
        cv.fill_rrect(kr, rad, gfx::mix(skirt, lc, 0.35 * la));
        let tr = R::new(kr.x + m.d(0.085), kr.y + m.d(0.04), kr.w - m.d(0.17), kr.h - m.d(0.17));
        cv.fill_rrect(tr, m.d(0.08), top);
        // A soft sheen on the upper half (solid: ~85 caps a frame).
        let sheen = if kk.cap == Cap::Dark { 0.05 } else { 0.25 };
        cv.fill_rrect(R::new(tr.x, tr.y, tr.w, tr.h * 0.45), m.d(0.08), with_a(gfx::theme::WHITE, sheen));
        if hl > 0.001 {
            cv.fill_rrect(kr, rad, with_a(look.accent, 0.35 * hl));
            cv.stroke_rrect(kr.inset(-m.d(0.02), -m.d(0.02)), rad + m.d(0.02), with_a(look.accent, hl), m.d(0.07).max(1.5));
        }
        if look.detail && !kk.top.is_empty() {
            let n = kk.top.chars().count();
            let fs = if n > 3 { m.d(0.19) } else if n > 1 { m.d(0.23) } else { m.d(0.3) };
            let weight = if kk.cap == Cap::Alpha { Weight::Bold } else { Weight::Semibold };
            let cyr = second(kk);
            if cyr.is_empty() {
                let al = if n > 3 { Align::Left } else { Align::Center };
                let lr = if al == Align::Left { R::new(tr.x + m.d(0.1), tr.y, tr.w - m.d(0.1), tr.h) } else { tr };
                cv.text(kk.top, lr, fs, weight, legend, al);
            } else {
                cv.text(kk.top, R::new(tr.x + m.d(0.1), tr.y + m.d(0.02), tr.w * 0.6, tr.h * 0.5), fs, weight, legend, Align::Left);
                cv.text(cyr, R::new(tr.x, tr.y + tr.h * 0.48, tr.w - m.d(0.1), tr.h * 0.48), m.d(0.21), Weight::Regular, with_a(legend, 0.6), Align::Right);
            }
        }
        if kk.vk != 0 && look.bound.contains(&kk.vk) {
            cv.fill_circle(kr.right() - m.d(0.14), kr.y + m.d(0.14), m.d(0.1).max(2.5), look.accent);
        }
        if kk.vk != 0 {
            hits.push((kr, kk.vk));
        }
    }
    // The caps-lock light: a slit in the left bezel by the Caps row.
    let (lx, ly) = m.p(KB_MS * 0.5, KB_MT + ROW1 + 2.5);
    cv.fill_rrect(R::new(lx - m.d(0.035), ly - m.d(0.08), m.d(0.07), m.d(0.16)), m.d(0.035), c(0x6b6d72));
    // The knob: a knurled aluminium ring round a flat white cap.
    let (kx, ky) = m.p(KB_MS + 15.5, KB_MT + 0.42);
    let kr = m.d(0.6);
    cv.fill_circle(kx, ky + m.d(0.07), kr + m.d(0.05), rgba(0.0, 0.0, 0.0, 0.22));
    // The backlight shows green from under the knob.
    let (gc, ga) = lit(15.5 / KB_W, 0.5 / KB_H, 998);
    if ga > 0.01 {
        cv.fill_circle(kx, ky + m.d(0.1), kr + m.d(0.14), with_a(gc, 0.4 * ga));
    }
    let ring = cv.lin((kx - kr, ky - kr), (kx + kr, ky + kr), &[(0.0, c(0xf2f3f5)), (0.45, c(0xb4b8bf)), (0.6, c(0xd9dce0)), (1.0, c(0x83878f))]);
    cv.fill_ellipse_with(kx, ky, kr, kr, &ring);
    if look.detail {
        for i in 0..72 {
            let a = i as f32 / 72.0 * std::f32::consts::TAU;
            let (co, si) = (a.cos(), a.sin());
            cv.line(kx + co * kr * 0.8, ky + si * kr * 0.8, kx + co * kr * 0.98, ky + si * kr * 0.98, rgba(0.2, 0.22, 0.25, 0.28), 0.8);
        }
    }
    let ir = kr * 0.72;
    cv.fill_circle(kx, ky, ir + m.d(0.02), rgba(0.35, 0.37, 0.4, 0.5));
    let face = cv.rad(kx - ir * 0.3, ky - ir * 0.35, ir * 1.6, ir * 1.6, &[(0.0, c(0xfbfbfa)), (1.0, c(0xdcdcd9))]);
    cv.fill_ellipse_with(kx, ky, ir, ir, &face);
    if look.knob_hl > 0.001 {
        cv.stroke_ellipse(kx, ky, kr + m.d(0.12), kr + m.d(0.12), with_a(look.accent, look.knob_hl), m.d(0.07).max(1.5));
    }
    KbHits { keys: hits, knob: (kx, ky, kr) }
}

// ---------------------------------------------------------------- photos --

/// The mouse in its colours, by Logitech's extended model (0 black,
/// 1 white — as the mouse and G HUB report it — 2 magenta).
static MOUSE_PNG: [&[u8]; 3] = [
    include_bytes!("../../assets/mouse-pro-x-superlight-2-black.png"),
    include_bytes!("../../assets/mouse-pro-x-superlight-2-white.png"),
    include_bytes!("../../assets/mouse-pro-x-superlight-2-magenta.png"),
];
static HEADSET_PNG: &[u8] = include_bytes!("../../assets/headset-g435.png");

/// A PNG baked into the app as a bitmap (decoded once, then cached).
fn photo(cv: &Canvas, id: u32, png: &'static [u8]) -> Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1> {
    cv.g.bitmap((0, 20_000 + id, 0), || decode(png))
}

/// PNG bytes → premultiplied BGRA (WIC).
pub fn decode(png: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
        WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    unsafe {
        // Usually up already; if not, the UI thread is an apartment one.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let st = f.CreateStream().ok()?;
        st.InitializeFromMemory(png).ok()?;
        let dec = f.CreateDecoderFromStream(&st, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h).ok()?;
        let conv = f.CreateFormatConverter().ok()?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
            .ok()?;
        let mut out = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut out).ok()?;
        Some((out, w, h))
    }
}

/// A soft pool of light behind a photo, so black plastic stands off the
/// dark page.
fn backlight(cv: &Canvas, r: R) {
    let g = cv.rad(r.cx(), r.cy(), r.w * 0.62, r.h * 0.58, &[(0.0, rgba(1.0, 1.0, 1.0, 0.09)), (0.6, rgba(1.0, 1.0, 1.0, 0.035)), (1.0, rgba(1.0, 1.0, 1.0, 0.0))]);
    cv.fill_ellipse_with(r.cx(), r.cy(), r.w * 0.62, r.h * 0.58, &g);
}

// ----------------------------------------------------------------- mouse --

/// What to show on the mouse drawing.
pub struct MouseLook<'a> {
    pub detail: bool,
    /// 0..1 highlight of a button, by virtual key (2 right, 4 wheel,
    /// 5 back, 6 forward).
    pub hl: &'a dyn Fn(u32) -> f32,
    pub accent: Color,
    /// Its colour, as `Device::variant`.
    pub variant: u8,
}

/// Where the buttons ended up: (virtual key, area, point to draw a
/// callout from).
pub struct MouseHits {
    pub buttons: Vec<(u32, R, (f32, f32))>,
}

/// The PRO X SUPERLIGHT 2 from above, in mm-ish units: 126 long, 63.5 wide.
const MW: f32 = 64.0;
const MH: f32 = 126.0;

/// Half-width down the body (y, from the nose), measured off the photo:
/// the right button's highlight is clipped to it.
const MOUSE_HALF: [(f32, f32); 18] = [
    (3.3, 15.1),
    (6.7, 21.4),
    (10.0, 25.5),
    (13.4, 27.6),
    (16.6, 29.3),
    (23.3, 30.6),
    (33.3, 30.5),
    (46.6, 30.0),
    (60.0, 29.8),
    (66.5, 30.0),
    (76.6, 30.7),
    (86.6, 31.6),
    (93.2, 31.6),
    (99.9, 30.7),
    (106.5, 28.9),
    (113.1, 25.0),
    (119.8, 18.5),
    (123.4, 12.0),
];

/// The photo's box in the same units (it has a little margin round the body).
const MOUSE_PHOTO: (f32, f32, f32, f32) = (-0.86, -1.0, 65.75, 128.33);

/// The mouse: a photo of the Logitech PRO X SUPERLIGHT 2 from above, with
/// its buttons lit over it when hovered or chosen.
pub fn mouse(cv: &Canvas, r: R, look: &MouseLook) -> MouseHits {
    let _ = look.detail;
    let m = Map::fit_box(r, -2.0, -1.5, MW + 4.0, MH + 3.5);
    let cx = MW * 0.5;
    let (px, py, pw, ph) = MOUSE_PHOTO;
    let pr = m.r(px, py, pw, ph);
    backlight(cv, pr);
    let v = if (look.variant as usize) < MOUSE_PNG.len() { look.variant as usize } else { 0 };
    if let Some(b) = photo(cv, 10 + v as u32, MOUSE_PNG[v]) {
        cv.image(&b, pr, 1.0);
    }
    let mut buttons = Vec::new();
    // Side buttons on the left flank.
    for (vk, y0, y1) in [(0x06u32, 39.5f32, 56.2f32), (0x05u32, 57.4, 76.0)] {
        let sr = m.r(0.4, y0, 3.0, y1 - y0);
        let hl = (look.hl)(vk);
        if hl > 0.001 {
            cv.fill_rrect(sr, m.d(1.4), with_a(look.accent, 0.6 * hl));
            cv.stroke_rrect(sr.inset(-1.5, -1.5), m.d(1.4) + 1.5, with_a(look.accent, hl), 2.0);
        }
        buttons.push((vk, sr.inset(-m.d(2.0), -m.d(0.6)), m.p(0.4, (y0 + y1) * 0.5)));
    }
    // The right button, up to its seam.
    let hl = (look.hl)(0x02);
    if hl > 0.001 {
        let mut outline: Vec<P> = vec![(cx, 0.0)];
        outline.extend(MOUSE_HALF.iter().map(|&(y, h)| (cx + h, y)));
        outline.push((cx, MH));
        outline.extend(MOUSE_HALF.iter().rev().map(|&(y, h)| (cx - h, y)));
        if let Some(body) = blob(cv, &m, &outline) {
            cv.push_clip_path(&body);
            let rb: [P; 8] = [(cx + 0.5, -1.0), (MW + 1.0, -1.0), (MW + 1.0, 14.6), (cx + 28.2, 14.6), (cx + 26.8, 34.0), (cx + 25.2, 53.0), (cx + 23.0, 56.6), (cx + 0.5, 57.0)];
            if let Some(g) = poly(cv, &m, &[&rb]) {
                cv.fill_path(&g, with_a(look.accent, 0.4 * hl));
            }
            cv.pop_layer();
        }
    }
    buttons.push((0x02, m.r(cx + 3.0, 4.0, 24.0, 50.0), m.p(cx + 15.0, 26.0)));
    // The wheel.
    let slot = m.r(cx - 5.1, 14.1, 10.2, 22.4);
    let hl = (look.hl)(0x04);
    if hl > 0.001 {
        cv.fill_rrect(slot.inset(m.d(2.2), m.d(1.6)), m.d(2.2), with_a(look.accent, 0.6 * hl));
        cv.stroke_rrect(slot.inset(-1.5, -1.5), m.d(5.0) + 1.5, with_a(look.accent, hl), 2.0);
    }
    buttons.push((0x04, slot.inset(-m.d(2.0), -m.d(2.0)), (slot.cx(), slot.cy())));
    MouseHits { buttons }
}

// --------------------------------------------------------------- headset --

/// The headset: a photo of the Logitech G435 at three quarters.
pub fn headset(cv: &Canvas, r: R) {
    let Some(b) = photo(cv, 2, HEADSET_PNG) else { return };
    let size = unsafe { b.GetSize() };
    let m = Map::fit(r, size.width, size.height);
    let pr = m.r(0.0, 0.0, size.width, size.height);
    backlight(cv, pr);
    cv.image(&b, pr, 1.0);
}

/// Which picture a device gets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Art {
    /// The AULA F75, drawn.
    F75,
    /// Any other keyboard: its layout.
    Layout,
    /// The PRO X SUPERLIGHT 2 photo, in its colour (`Device::variant`).
    ProX2(u8),
    /// Any other mouse.
    Mouse,
    /// The G435 photo.
    G435,
    /// Any other headset.
    Headset,
    /// Anything else.
    Gadget,
}

impl Art {
    /// The picture for a device of `kind` (`dev`: the one plugged in, if
    /// any).
    pub fn of(kind: crate::devices::Kind, dev: Option<&crate::devices::Device>) -> Art {
        use crate::devices::Kind;
        let name = dev.map(|d| d.name.to_lowercase()).unwrap_or_default();
        let id = dev.map_or("", |d| d.id.as_str());
        match kind {
            Kind::Keyboard if id == crate::devices::AULA_ID => Art::F75,
            Kind::Keyboard => Art::Layout,
            Kind::Mouse if name.contains("pro x 2") || name.contains("superlight 2") => Art::ProX2(dev.map_or(0, |d| d.variant)),
            Kind::Mouse => Art::Mouse,
            Kind::Headset if id == "plain:0acb" || name.contains("g435") => Art::G435,
            Kind::Headset => Art::Headset,
            Kind::Other => Art::Gadget,
        }
    }
}

/// The drawing of a device (sidebar and hero).
pub fn any(cv: &Canvas, r: R, art: Art, t: f32, light: (u8, u8, u8), detail: bool) {
    let none = |_: u32| 0.0;
    match art {
        Art::ProX2(variant) => {
            mouse(cv, r, &MouseLook { detail, hl: &none, accent: gfx::theme::ACCENT, variant });
        }
        Art::Mouse => {
            mouse_plain(cv, r, &MouseLook { detail, hl: &none, accent: gfx::theme::ACCENT, variant: 0 });
        }
        Art::G435 => headset(cv, r),
        Art::Headset => headset_plain(cv, r),
        Art::Gadget => gadget(cv, r),
        Art::Layout => {
            layout(cv, r, &KbLook { light: (20, 0, 0), t, detail, key_hl: &none, bound: &[], knob_hl: 0.0, accent: gfx::theme::ACCENT });
        }
        Art::F75 => {
            keyboard(cv, r, &KbLook { light, t, detail, key_hl: &none, bound: &[], knob_hl: 0.0, accent: gfx::theme::ACCENT });
        }
    }
}

// ---------------------------------------------------------------- layout --

/// A full-size layout (F row, main block, arrows and nav, numpad), in key
/// units: the picture of a keyboard we don't know, and the palette keys
/// are picked from.
pub const FULL_W: f32 = 22.5;
pub const FULL_H: f32 = 6.25;

/// A key of a row: width, legend, Cyrillic, virtual key, cap.
type Row = (f32, &'static str, &'static str, u32, Cap);

fn full() -> Vec<Key> {
    use Cap::*;
    let mut v = Vec::new();
    let mut put = |x: f32, y: f32, w: f32, h: f32, top: &'static str, cyr: &'static str, vk: u32, cap: Cap| {
        v.push(Key { x, y, w, h, top, cyr, vk, cap });
    };
    // F row.
    put(0.0, 0.0, 1.0, 1.0, "Esc", "", 0x1B, Dark);
    const F: [&str; 12] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"];
    for (i, f) in F.iter().enumerate() {
        let g = (i / 4) as f32 * 0.5;
        put(2.0 + i as f32 + g, 0.0, 1.0, 1.0, f, "", 0x70 + i as u32, Mod);
    }
    for (i, (t, vk)) in [("PrtSc", 0x2C), ("ScrLk", 0x91), ("Pause", 0x13)].into_iter().enumerate() {
        put(15.25 + i as f32, 0.0, 1.0, 1.0, t, "", vk, Mod);
    }
    // Main block, row by row: (width, legend, Cyrillic, virtual key, cap).
    let rows: [&[Row]; 5] = [
        &[
            (1.0, "~", "Ё", 0xC0, Alpha), // no-i18n
            (1.0, "1", "", 0x31, Alpha),
            (1.0, "2", "", 0x32, Alpha),
            (1.0, "3", "", 0x33, Alpha),
            (1.0, "4", "", 0x34, Alpha),
            (1.0, "5", "", 0x35, Alpha),
            (1.0, "6", "", 0x36, Alpha),
            (1.0, "7", "", 0x37, Alpha),
            (1.0, "8", "", 0x38, Alpha),
            (1.0, "9", "", 0x39, Alpha),
            (1.0, "0", "", 0x30, Alpha),
            (1.0, "-", "", 0xBD, Alpha),
            (1.0, "=", "", 0xBB, Alpha),
            (2.0, "Back", "", 0x08, Mod),
        ],
        &[
            (1.5, "Tab", "", 0x09, Mod),
            (1.0, "Q", "Й", 0x51, Alpha), // no-i18n
            (1.0, "W", "Ц", 0x57, Alpha), // no-i18n
            (1.0, "E", "У", 0x45, Alpha), // no-i18n
            (1.0, "R", "К", 0x52, Alpha), // no-i18n
            (1.0, "T", "Е", 0x54, Alpha), // no-i18n
            (1.0, "Y", "Н", 0x59, Alpha), // no-i18n
            (1.0, "U", "Г", 0x55, Alpha), // no-i18n
            (1.0, "I", "Ш", 0x49, Alpha), // no-i18n
            (1.0, "O", "Щ", 0x4F, Alpha), // no-i18n
            (1.0, "P", "З", 0x50, Alpha), // no-i18n
            (1.0, "[", "Х", 0xDB, Alpha), // no-i18n
            (1.0, "]", "Ъ", 0xDD, Alpha), // no-i18n
            (1.5, "\\", "", 0xDC, Alpha),
        ],
        &[
            (1.75, "Caps", "", 0x14, Mod),
            (1.0, "A", "Ф", 0x41, Alpha), // no-i18n
            (1.0, "S", "Ы", 0x53, Alpha), // no-i18n
            (1.0, "D", "В", 0x44, Alpha), // no-i18n
            (1.0, "F", "А", 0x46, Alpha), // no-i18n
            (1.0, "G", "П", 0x47, Alpha), // no-i18n
            (1.0, "H", "Р", 0x48, Alpha), // no-i18n
            (1.0, "J", "О", 0x4A, Alpha), // no-i18n
            (1.0, "K", "Л", 0x4B, Alpha), // no-i18n
            (1.0, "L", "Д", 0x4C, Alpha), // no-i18n
            (1.0, ";", "Ж", 0xBA, Alpha), // no-i18n
            (1.0, "'", "Э", 0xDE, Alpha), // no-i18n
            (2.25, "Enter", "", 0x0D, Dark),
        ],
        &[
            (2.25, "Shift", "", 0xA0, Mod),
            (1.0, "Z", "Я", 0x5A, Alpha), // no-i18n
            (1.0, "X", "Ч", 0x58, Alpha), // no-i18n
            (1.0, "C", "С", 0x43, Alpha), // no-i18n
            (1.0, "V", "М", 0x56, Alpha), // no-i18n
            (1.0, "B", "И", 0x42, Alpha), // no-i18n
            (1.0, "N", "Т", 0x4E, Alpha), // no-i18n
            (1.0, "M", "Ь", 0x4D, Alpha), // no-i18n
            (1.0, ",", "Б", 0xBC, Alpha), // no-i18n
            (1.0, ".", "Ю", 0xBE, Alpha), // no-i18n
            (1.0, "/", ".", 0xBF, Alpha),
            (2.75, "Shift", "", 0xA1, Mod),
        ],
        &[
            (1.25, "Ctrl", "", 0xA2, Mod),
            (1.25, "Win", "", 0x5B, Mod),
            (1.25, "Alt", "", 0xA4, Mod),
            (6.25, "", "", 0x20, Dark),
            (1.25, "Alt", "", 0xA5, Mod),
            (1.25, "Win", "", 0x5C, Mod),
            (1.25, "Menu", "", 0x5D, Mod),
            (1.25, "Ctrl", "", 0xA3, Mod),
        ],
    ];
    for (r, keys) in rows.iter().enumerate() {
        let y = 1.25 + r as f32;
        let mut x = 0.0;
        for &(w, top, cyr, vk, cap) in keys.iter() {
            put(x, y, w, 1.0, top, cyr, vk, cap);
            x += w;
        }
    }
    // Navigation and arrows.
    for (i, (t, vk)) in [("Ins", 0x2D), ("Home", 0x24), ("PgUp", 0x21)].into_iter().enumerate() {
        put(15.25 + i as f32, 1.25, 1.0, 1.0, t, "", vk, Mod);
    }
    for (i, (t, vk)) in [("Del", 0x2E), ("End", 0x23), ("PgDn", 0x22)].into_iter().enumerate() {
        put(15.25 + i as f32, 2.25, 1.0, 1.0, t, "", vk, Mod);
    }
    put(16.25, 4.25, 1.0, 1.0, "↑", "", 0x26, Dark);
    for (i, (t, vk)) in [("←", 0x25), ("↓", 0x28), ("→", 0x27)].into_iter().enumerate() {
        put(15.25 + i as f32, 5.25, 1.0, 1.0, t, "", vk, Dark);
    }
    // Numpad.
    let n = 18.5;
    for (i, (t, vk)) in [("Num", 0x90), ("/", 0x6F), ("*", 0x6A), ("-", 0x6D)].into_iter().enumerate() {
        put(n + i as f32, 1.25, 1.0, 1.0, t, "", vk, Mod);
    }
    for (r, row) in [[("7", 0x67), ("8", 0x68), ("9", 0x69)], [("4", 0x64), ("5", 0x65), ("6", 0x66)], [("1", 0x61), ("2", 0x62), ("3", 0x63)]].into_iter().enumerate() {
        for (i, (t, vk)) in row.into_iter().enumerate() {
            put(n + i as f32, 2.25 + r as f32, 1.0, 1.0, t, "", vk, Alpha);
        }
    }
    put(n + 3.0, 2.25, 1.0, 2.0, "+", "", 0x6B, Mod);
    put(n + 3.0, 4.25, 1.0, 2.0, "Enter", "", 0x0D, Dark);
    put(n, 5.25, 2.0, 1.0, "0", "", 0x60, Alpha);
    put(n + 2.0, 5.25, 1.0, 1.0, ".", "", 0x6E, Alpha);
    v
}

/// A keyboard we don't know: its full-size layout, flat, in the app's own
/// colours (no case, no light). Keys are clickable like the F75's.
pub fn layout(cv: &Canvas, r: R, look: &KbLook) -> KbHits {
    let mg = 0.3;
    let m = Map::fit_box(r, -mg, -mg, FULL_W + 2.0 * mg, FULL_H + 2.0 * mg);
    let plate = m.r(-mg, -mg, FULL_W + 2.0 * mg, FULL_H + 2.0 * mg);
    cv.fill_rrect(plate, m.d(0.32), rgba(1.0, 1.0, 1.0, 0.045));
    cv.stroke_rrect(plate.inset(0.5, 0.5), m.d(0.32), rgba(1.0, 1.0, 1.0, 0.06), 1.0);
    let keys = full();
    let mut hits = Vec::with_capacity(keys.len());
    let pad = 0.05;
    for kk in &keys {
        let kr = m.r(kk.x + pad, kk.y + pad, kk.w - 2.0 * pad, kk.h - 2.0 * pad);
        let rad = m.d(0.12);
        let fill = match kk.cap {
            Cap::Alpha => 0.13,
            Cap::Mod => 0.085,
            Cap::Dark => 0.06,
        };
        cv.fill_rrect(kr, rad, rgba(1.0, 1.0, 1.0, fill));
        cv.fill_rrect(R::new(kr.x, kr.y, kr.w, kr.h * 0.45), rad, rgba(1.0, 1.0, 1.0, 0.025));
        let hl = (look.key_hl)(kk.vk);
        if hl > 0.001 {
            cv.fill_rrect(kr, rad, with_a(look.accent, 0.4 * hl));
            cv.stroke_rrect(kr.inset(-m.d(0.02), -m.d(0.02)), rad + m.d(0.02), with_a(look.accent, hl), m.d(0.06).max(1.5));
        }
        if look.detail && !kk.top.is_empty() {
            let n = kk.top.chars().count();
            // Small drawings (the palette) keep legends readable.
            let fs = if n > 3 { m.d(0.21).max(9.0) } else if n > 1 { m.d(0.25).max(9.5) } else { m.d(0.32).max(11.0) };
            let legend = rgba(1.0, 1.0, 1.0, 0.82);
            // Cyrillic only where there's room for it.
            let cyr = second(kk);
            if cyr.is_empty() || m.s < 34.0 {
                cv.text(kk.top, kr, fs, Weight::Semibold, legend, Align::Center);
            } else {
                let h = kr.h * 0.5;
                cv.text(kk.top, R::new(kr.x + m.d(0.12), kr.y + m.d(0.04), kr.w * 0.6, h), fs, Weight::Semibold, legend, Align::Left);
                cv.text(cyr, R::new(kr.x, kr.y + h - m.d(0.04), kr.w - m.d(0.12), h), m.d(0.23), Weight::Regular, rgba(1.0, 1.0, 1.0, 0.45), Align::Right);
            }
        }
        if look.bound.contains(&kk.vk) {
            cv.fill_circle(kr.right() - m.d(0.15), kr.y + m.d(0.15), m.d(0.09).max(2.5), look.accent);
        }
        hits.push((kr, kk.vk));
    }
    KbHits { keys: hits, knob: (0.0, 0.0, 0.0) }
}

/// The media and launcher keys a key can be turned into (virtual keys),
/// in the palette's order.
pub const MEDIA_KEYS: [u32; 18] = [0xB3, 0xB2, 0xB1, 0xB0, 0xAE, 0xAF, 0xAD, 0xB5, 0xB4, 0xB7, 0xB6, 0xAC, 0xAA, 0xAB, 0xA8, 0xA9, 0xA6, 0xA7];

/// A filled polygon in window coordinates.
fn fill_poly(cv: &Canvas, pts: &[P], c: Color) {
    let one = Map { ox: 0.0, oy: 0.0, s: 1.0 };
    if let Some(g) = poly(cv, &one, &[pts]) {
        cv.fill_path(&g, c);
    }
}

/// A small speaker for the volume icons, its cone toward the right.
fn speaker(cv: &Canvas, x: f32, cy: f32, s: f32, c: Color) {
    fill_poly(cv, &[(x, cy - s * 0.16), (x + s * 0.16, cy - s * 0.16), (x + s * 0.38, cy - s * 0.36), (x + s * 0.38, cy + s * 0.36), (x + s * 0.16, cy + s * 0.16), (x, cy + s * 0.16)], c);
}

/// The icon of a media / launcher key (`MEDIA_KEYS`) in the square `r`.
pub fn media_icon(cv: &Canvas, r: R, vk: u32, c: Color) {
    let s = r.w.min(r.h);
    let (cx, cy) = (r.cx(), r.cy());
    let w = (s * 0.085).max(1.4);
    let tri = |x0: f32, dir: f32, h: f32| fill_poly(cv, &[(x0, cy - h), (x0 + dir * h * 1.2, cy), (x0, cy + h)], c);
    match vk {
        0xB3 => {
            tri(cx - s * 0.32, 1.0, s * 0.24);
            cv.fill_rect(R::new(cx + s * 0.08, cy - s * 0.24, s * 0.09, s * 0.48), c);
            cv.fill_rect(R::new(cx + s * 0.24, cy - s * 0.24, s * 0.09, s * 0.48), c);
        }
        0xB2 => cv.fill_rrect(R::new(cx - s * 0.22, cy - s * 0.22, s * 0.44, s * 0.44), s * 0.05, c),
        0xB1 | 0xB0 => {
            let d = if vk == 0xB0 { 1.0 } else { -1.0 };
            let h = s * 0.2;
            tri(cx - d * s * 0.3, d, h);
            tri(cx - d * s * 0.06, d, h);
            let bx = cx + d * s * 0.21;
            cv.fill_rect(R::new(bx - s * 0.04, cy - h, s * 0.08, h * 2.0), c);
        }
        0xAD..=0xAF => {
            speaker(cv, cx - s * 0.36, cy, s, c);
            let x = cx + s * 0.2;
            let k = s * 0.13;
            match vk {
                0xAE => cv.line(x - k, cy, x + k, cy, c, w),
                0xAF => {
                    cv.line(x - k, cy, x + k, cy, c, w);
                    cv.line(x, cy - k, x, cy + k, c, w);
                }
                _ => {
                    cv.line(x - k, cy - k, x + k, cy + k, c, w);
                    cv.line(x - k, cy + k, x + k, cy - k, c, w);
                }
            }
        }
        0xB5 => {
            // A note.
            cv.fill_ellipse_with(cx - s * 0.1, cy + s * 0.2, s * 0.13, s * 0.1, &cv.lin((0.0, 0.0), (1.0, 0.0), &[(0.0, c), (1.0, c)]));
            cv.line(cx + s * 0.02, cy + s * 0.2, cx + s * 0.02, cy - s * 0.3, c, w);
            cv.polyline(&[(cx + s * 0.02, cy - s * 0.3), (cx + s * 0.24, cy - s * 0.18), (cx + s * 0.24, cy - s * 0.06)], c, w);
        }
        0xB4 => {
            let e = R::new(cx - s * 0.32, cy - s * 0.22, s * 0.64, s * 0.44);
            cv.stroke_rrect(e, s * 0.05, c, w);
            cv.polyline(&[(e.x + w, e.y + w), (cx, cy + s * 0.04), (e.right() - w, e.y + w)], c, w);
        }
        0xB7 => {
            let b = R::new(cx - s * 0.24, cy - s * 0.32, s * 0.48, s * 0.64);
            cv.stroke_rrect(b, s * 0.06, c, w);
            cv.fill_rect(R::new(b.x + s * 0.1, b.y + s * 0.1, b.w - s * 0.2, s * 0.12), c);
            for i in 0..3 {
                for j in 0..2 {
                    cv.fill_circle(b.x + s * 0.13 + i as f32 * s * 0.11, b.y + s * 0.36 + j as f32 * s * 0.14, s * 0.035, c);
                }
            }
        }
        0xB6 => {
            let sc = R::new(cx - s * 0.32, cy - s * 0.28, s * 0.64, s * 0.42);
            cv.stroke_rrect(sc, s * 0.04, c, w);
            cv.line(cx, sc.bottom(), cx, cy + s * 0.26, c, w);
            cv.line(cx - s * 0.16, cy + s * 0.28, cx + s * 0.16, cy + s * 0.28, c, w);
        }
        0xAC => {
            cv.polyline(&[(cx - s * 0.32, cy - s * 0.02), (cx, cy - s * 0.3), (cx + s * 0.32, cy - s * 0.02)], c, w);
            cv.polyline(&[(cx - s * 0.22, cy - s * 0.1), (cx - s * 0.22, cy + s * 0.28), (cx + s * 0.22, cy + s * 0.28), (cx + s * 0.22, cy - s * 0.1)], c, w);
        }
        0xAA => {
            cv.stroke_ellipse(cx - s * 0.06, cy - s * 0.06, s * 0.2, s * 0.2, c, w);
            cv.line(cx + s * 0.09, cy + s * 0.09, cx + s * 0.3, cy + s * 0.3, c, w * 1.3);
        }
        0xAB => {
            let mut pts = Vec::new();
            for i in 0..10 {
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                let rr = if i % 2 == 0 { s * 0.34 } else { s * 0.14 };
                pts.push((cx + rr * a.cos(), cy + s * 0.03 + rr * a.sin()));
            }
            fill_poly(cv, &pts, c);
        }
        0xA8 => {
            let rr = s * 0.24;
            cv.arc(cx, cy, rr, -60.0, 230.0, c, w);
            let a = (-60.0f32).to_radians();
            let (ex, ey) = (cx + rr * a.cos(), cy + rr * a.sin());
            fill_poly(cv, &[(ex - s * 0.04, ey - s * 0.16), (ex + s * 0.13, ey - s * 0.02), (ex - s * 0.08, ey + s * 0.06)], c);
        }
        0xA9 => {
            let k = s * 0.22;
            cv.line(cx - k, cy - k, cx + k, cy + k, c, w * 1.2);
            cv.line(cx - k, cy + k, cx + k, cy - k, c, w * 1.2);
        }
        0xA6 | 0xA7 => {
            let d = if vk == 0xA7 { 1.0 } else { -1.0 };
            cv.line(cx - d * s * 0.3, cy, cx + d * s * 0.28, cy, c, w * 1.2);
            cv.polyline(&[(cx + d * s * 0.06, cy - s * 0.22), (cx + d * s * 0.3, cy), (cx + d * s * 0.06, cy + s * 0.22)], c, w * 1.2);
        }
        _ => {}
    }
}

// ---------------------------------------------------- plain mouse, etc. --

/// Grey plastic of the faceless drawings.
const BODY: Color = rgba(0.24, 0.25, 0.28, 1.0);
const SEAM: Color = rgba(0.0, 0.0, 0.0, 0.45);
const SHINE: Color = rgba(1.0, 1.0, 1.0, 0.07);

/// A mouse we don't know: a plain symmetric mouse from above, buttons
/// where the PRO X 2's are (same hits, same callouts).
pub fn mouse_plain(cv: &Canvas, r: R, look: &MouseLook) -> MouseHits {
    let m = Map::fit_box(r, -2.0, -1.5, MW + 4.0, MH + 3.5);
    let cx = MW * 0.5;
    let mut outline: Vec<P> = vec![(cx, 0.0)];
    outline.extend(MOUSE_HALF.iter().map(|&(y, h)| (cx + h, y)));
    outline.push((cx, MH));
    outline.extend(MOUSE_HALF.iter().rev().map(|&(y, h)| (cx - h, y)));
    let body = blob(cv, &m, &outline);
    backlight(cv, m.r(0.0, 0.0, MW, MH));
    let (sx, sy) = m.p(cx, MH * 0.5);
    cv.shadow(R::new(sx - m.d(27.0), sy - m.d(58.0), m.d(54.0), m.d(118.0)), m.d(26.0), m.d(6.0), m.d(2.5), 0.6);
    if let Some(b) = &body {
        cv.fill_path(b, BODY);
        cv.push_clip_path(b);
        // Light from the top: the back of the mouse catches it.
        let (hx, hy) = m.p(cx, MH * 0.62);
        let g = cv.rad(hx, hy, m.d(30.0), m.d(42.0), &[(0.0, rgba(1.0, 1.0, 1.0, 0.12)), (1.0, rgba(1.0, 1.0, 1.0, 0.0))]);
        cv.fill_ellipse_with(hx, hy, m.d(30.0), m.d(42.0), &g);
        // Right button lit.
        let hl = (look.hl)(0x02);
        if hl > 0.001 {
            let rb: [P; 4] = [(cx + 0.5, -1.0), (MW + 1.0, -1.0), (MW + 1.0, 56.0), (cx + 0.5, 54.0)];
            if let Some(g) = poly(cv, &m, &[&rb]) {
                cv.fill_path(&g, with_a(look.accent, 0.4 * hl));
            }
        }
        cv.pop_layer();
        cv.stroke_path(b, SHINE, 1.0);
    }
    // Seams: between the buttons, and where they end.
    let (x0, y0) = m.p(cx, 0.5);
    let (x1, y1) = m.p(cx, 54.0);
    cv.line(x0, y0, x1, y1, SEAM, m.d(0.7).max(1.0));
    if let Some(g) = cv.path(|s| unsafe {
        s.BeginFigure(m.pt(cx - 29.5, 50.0), windows::Win32::Graphics::Direct2D::Common::D2D1_FIGURE_BEGIN_HOLLOW);
        curve(s, &m, &[(cx - 29.5, 50.0), (cx - 14.0, 54.5), (cx, 55.5), (cx + 14.0, 54.5), (cx + 29.5, 50.0)], false);
        s.EndFigure(windows::Win32::Graphics::Direct2D::Common::D2D1_FIGURE_END_OPEN);
    }) {
        cv.stroke_path(&g, SEAM, m.d(0.7).max(1.0));
    }
    let mut buttons = Vec::new();
    // Side buttons on the left flank.
    for (vk, y0, y1) in [(0x06u32, 39.5f32, 56.2f32), (0x05u32, 57.4, 76.0)] {
        let sr = m.r(0.6, y0, 2.6, y1 - y0 - 0.6);
        cv.fill_rrect(sr, m.d(1.3), rgba(0.33, 0.34, 0.38, 1.0));
        let hl = (look.hl)(vk);
        if hl > 0.001 {
            cv.fill_rrect(sr, m.d(1.3), with_a(look.accent, 0.6 * hl));
            cv.stroke_rrect(sr.inset(-1.5, -1.5), m.d(1.3) + 1.5, with_a(look.accent, hl), 2.0);
        }
        buttons.push((vk, sr.inset(-m.d(2.0), -m.d(0.6)), m.p(0.6, (y0 + y1) * 0.5)));
    }
    buttons.push((0x02, m.r(cx + 3.0, 4.0, 24.0, 48.0), m.p(cx + 15.0, 26.0)));
    // The wheel.
    let slot = m.r(cx - 4.2, 15.0, 8.4, 20.0);
    cv.fill_rrect(slot, m.d(4.2), rgba(0.0, 0.0, 0.0, 0.5));
    let wheel = slot.inset(m.d(1.6), m.d(1.6));
    let wg = cv.lin((wheel.x, wheel.y), (wheel.x, wheel.bottom()), &[(0.0, rgba(0.5, 0.52, 0.56, 1.0)), (0.5, rgba(0.36, 0.37, 0.41, 1.0)), (1.0, rgba(0.2, 0.21, 0.24, 1.0))]);
    cv.fill_rrect_with(wheel, m.d(2.6), &wg);
    let hl = (look.hl)(0x04);
    if hl > 0.001 {
        cv.fill_rrect(wheel, m.d(2.6), with_a(look.accent, 0.6 * hl));
        cv.stroke_rrect(slot.inset(-1.5, -1.5), m.d(4.2) + 1.5, with_a(look.accent, hl), 2.0);
    }
    buttons.push((0x04, slot.inset(-m.d(2.0), -m.d(2.0)), (slot.cx(), slot.cy())));
    MouseHits { buttons }
}

/// A headset we don't know: a plain over-ear one, from the front.
pub fn headset_plain(cv: &Canvas, r: R) {
    let m = Map::fit(r, 100.0, 100.0);
    backlight(cv, m.r(0.0, 0.0, 100.0, 100.0));
    let (cx, cy) = m.p(50.0, 50.0);
    // Headband: a thick arc with a lighter pad under it.
    let rad = m.d(36.0);
    cv.arc(cx, cy + m.d(4.0), rad, 180.0, 360.0, BODY, m.d(7.0));
    cv.arc(cx, cy + m.d(4.0), rad - m.d(4.5), 215.0, 325.0, rgba(0.32, 0.33, 0.37, 1.0), m.d(3.2));
    cv.arc(cx, cy + m.d(4.0), rad + m.d(3.2), 195.0, 345.0, SHINE, 1.0);
    for side in [-1.0f32, 1.0] {
        let x = 50.0 + side * 36.0;
        // Yoke down to the cup.
        let (yx, yy) = m.p(x, 54.0);
        cv.line(yx, yy - m.d(14.0), yx, yy - m.d(4.0), rgba(0.4, 0.42, 0.46, 1.0), m.d(2.4));
        // Cup and cushion.
        let cup = m.r(x - 10.0, 50.0, 20.0, 32.0);
        let cushion = m.r(x - 10.0 + if side < 0.0 { 9.0 } else { -3.0 }, 52.0, 14.0, 28.0);
        cv.fill_rrect(cushion, m.d(7.0), rgba(0.15, 0.15, 0.17, 1.0));
        cv.fill_rrect(cup, m.d(9.0), BODY);
        let g = cv.rad(cup.cx() - side * m.d(3.0), cup.y + m.d(9.0), m.d(14.0), m.d(20.0), &[(0.0, rgba(1.0, 1.0, 1.0, 0.1)), (1.0, rgba(1.0, 1.0, 1.0, 0.0))]);
        cv.fill_rrect_with(cup, m.d(9.0), &g);
        cv.stroke_rrect(cup.inset(0.5, 0.5), m.d(9.0), SHINE, 1.0);
    }
}

/// Anything else: a small faceless gadget with a status light.
pub fn gadget(cv: &Canvas, r: R) {
    let m = Map::fit(r, 100.0, 70.0);
    backlight(cv, m.r(0.0, 0.0, 100.0, 70.0));
    let body = m.r(18.0, 14.0, 64.0, 42.0);
    cv.shadow(body, m.d(12.0), m.d(5.0), m.d(2.0), 0.6);
    cv.fill_rrect(body, m.d(12.0), BODY);
    let g = cv.lin((body.x, body.y), (body.x, body.bottom()), &[(0.0, rgba(1.0, 1.0, 1.0, 0.1)), (1.0, rgba(1.0, 1.0, 1.0, 0.0))]);
    cv.fill_rrect_with(body, m.d(12.0), &g);
    cv.stroke_rrect(body.inset(0.5, 0.5), m.d(12.0), SHINE, 1.0);
    // A ring on top and a light.
    let (rx, ry) = m.p(50.0, 35.0);
    cv.stroke_ellipse(rx, ry, m.d(11.0), m.d(11.0), rgba(0.0, 0.0, 0.0, 0.35), m.d(2.0));
    cv.stroke_ellipse(rx, ry, m.d(11.0), m.d(11.0), SHINE, 1.0);
    let (lx, ly) = m.p(73.0, 21.0);
    cv.fill_circle(lx, ly, m.d(1.8), rgba(0.3, 0.85, 0.55, 0.9));
}
