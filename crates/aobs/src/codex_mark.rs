//! Codex's sign (the Codex app's own icon: a six-lobed cloud outline round a
//! `>_` prompt), drawn as vector geometry in any colour, and its animation
//! while Codex works: a ripple runs round the outline's lobes, each
//! swelling a little in turn, the prompt stays still and its cursor blinks. Codex ships no such animation, so
//! this one is ours.

use std::f32::consts::TAU;
use std::sync::OnceLock;

use crate::claude_spark::{geometry_map, parse, Seg};
use crate::ui::gfx::{self, Canvas, Color, R};

/// The Codex app's icon, in a 20 × 20 cell: the outline (an even-odd ring),
/// the `>` and the `_`.
const RING: &str = "M7.79788 1.78026C9.31113 1.37492 10.8493 1.79464 11.9385 2.75878C13.365 2.46738 14.9091 2.87391 16.0176 3.98241C17.1255 5.09072 17.5303 6.63371 17.2393 8.05956C18.2041 9.14893 18.6251 10.6875 18.2198 12.2012C17.8139 13.715 16.6793 14.837 15.2989 15.2978C14.8382 16.6783 13.7171 17.8128 12.2032 18.2187C10.6893 18.6244 9.15004 18.2033 8.06058 17.2383C6.63475 17.5294 5.09176 17.1246 3.98343 16.0166C2.87526 14.9084 2.46879 13.3647 2.7598 11.9385C1.79537 10.8489 1.37594 9.31012 1.78128 7.79686C2.18691 6.28323 3.31979 5.16038 4.70023 4.69921C5.1613 3.31879 6.28422 2.18595 7.79788 1.78026ZM11.1094 3.79979C10.3375 3.08594 9.23002 2.77333 8.14261 3.06444C7.05488 3.3559 6.25114 4.18036 5.93949 5.18456C5.82791 5.54387 5.54587 5.82695 5.18656 5.93846C4.18211 6.24995 3.35702 7.05347 3.06546 8.14159C2.77429 9.22936 3.08701 10.3376 3.80081 11.1094C4.05589 11.3856 4.15916 11.771 4.0762 12.1377C3.844 13.1631 4.1275 14.2798 4.92386 15.0762C5.72013 15.8721 6.83591 16.1552 7.86136 15.9228L8.00003 15.9004C8.32338 15.868 8.64895 15.9747 8.89066 16.1982C9.66269 16.9123 10.7707 17.225 11.8584 16.9336C12.9458 16.6421 13.749 15.8179 14.0606 14.8135L14.1094 14.6826C14.243 14.3859 14.4987 14.1571 14.8135 14.0596C15.8182 13.7481 16.644 12.9452 16.9356 11.8574C17.2269 10.7698 16.9131 9.66163 16.1993 8.88964C15.9438 8.61338 15.8408 8.22731 15.9239 7.86034C16.1562 6.83493 15.873 5.71912 15.0772 4.92284C14.2807 4.12638 13.1643 3.8428 12.1387 4.07518C11.7718 4.1584 11.3858 4.05506 11.1094 3.79979Z";
const CHEVRON: &str = "M6.74222 7.34569C7.05709 7.15708 7.46546 7.25942 7.65433 7.57421L8.77542 9.44237C8.98061 9.78481 8.98081 10.2133 8.77542 10.5557L7.65433 12.4248C7.46553 12.7393 7.05697 12.8414 6.74222 12.6533C6.42734 12.4644 6.32486 12.0551 6.5137 11.7402L7.55765 9.99901L6.5137 8.2578C6.32498 7.94291 6.42739 7.53459 6.74222 7.34569Z";
const CURSOR: &str = "M13.334 11.417C13.701 11.4172 13.9989 11.715 13.9991 12.082C13.9991 12.4491 13.7011 12.7468 13.334 12.7471H10.834C10.4667 12.7471 10.169 12.4493 10.169 12.082C10.1691 11.7149 10.4668 11.417 10.834 11.417H13.334Z";

fn parts() -> &'static [Vec<Seg>; 3] {
    static S: OnceLock<[Vec<Seg>; 3]> = OnceLock::new();
    S.get_or_init(|| [parse(RING), parse(CHEVRON), parse(CURSOR)])
}

/// Seconds per lap of the ripple round the lobes, per cursor blink.
const RIPPLE: f32 = 1.3;
const BLINK: f32 = 1.3;

/// The outline drawn as six round lobes (circles on a ring, cut where
/// neighbours meet), fitted to the app's icon: its stroke runs through the
/// lobe tips at 7.85 and the notches at 6.9 from the centre (of 20).
const LOBE_AT: f32 = 3.736;
const LOBE_R: f32 = 4.114;
const STROKE: f32 = 1.3;
/// How far a lobe swells and sinks in the ripple (of 20).
const SWELL: f32 = 0.42;

/// Where circles `(c0, r0)` and `(c1, r1)` cross, away from the centre.
fn meet(c0: (f32, f32), r0: f32, c1: (f32, f32), r1: f32) -> (f32, f32) {
    let (dx, dy) = (c1.0 - c0.0, c1.1 - c0.1);
    let d = (dx * dx + dy * dy).sqrt().max(1e-4);
    let a = (r0 * r0 - r1 * r1 + d * d) / (2.0 * d);
    let h = (r0 * r0 - a * a).max(0.0).sqrt();
    let (mx, my) = (c0.0 + a * dx / d, c0.1 + a * dy / d);
    let p = (mx + h * dy / d, my - h * dx / d);
    let q = (mx - h * dy / d, my + h * dx / d);
    if p.0 * p.0 + p.1 * p.1 > q.0 * q.0 + q.1 * q.1 { p } else { q }
}

/// The outline; `swell[i]` (-1..1) pushes lobe i out or in.
fn ring(cv: &Canvas, r: R, swell: [f32; 6], c: Color) {
    use windows::Win32::Graphics::Direct2D::Common::*;
    use windows::Win32::Graphics::Direct2D::*;
    let k = r.w / 20.0;
    let (cx, cy) = (r.cx(), r.cy());
    // Lobe centres and radii, the first at the icon's top left.
    let lobes: Vec<((f32, f32), f32)> = (0..6)
        .map(|i| {
            let a = (-105.0 + 60.0 * i as f32).to_radians();
            let at = LOBE_AT + SWELL * swell[i];
            ((at * a.cos(), at * a.sin()), LOBE_R + SWELL * 0.5 * swell[i])
        })
        .collect();
    let notch = |i: usize| {
        let (a, b) = (lobes[i % 6], lobes[(i + 1) % 6]);
        meet(a.0, a.1, b.0, b.1)
    };
    let p = |(x, y): (f32, f32)| D2D_POINT_2F { x: cx + x * k, y: cy + y * k };
    if let Some(g) = cv.path(|sink| unsafe {
        sink.BeginFigure(p(notch(5)), D2D1_FIGURE_BEGIN_HOLLOW);
        for (i, l) in lobes.iter().enumerate() {
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: p(notch(i)),
                size: D2D_SIZE_F { width: l.1 * k, height: l.1 * k },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    }) {
        cv.stroke_path(&g, c, STROKE * k);
    }
}

/// One of the prompt's pieces, still.
fn piece(cv: &Canvas, r: R, i: usize, c: Color) {
    let k = r.w / 20.0;
    if let Some(g) = geometry_map(cv, &parts()[i], false, k, |x, y| (r.x + x * k, r.y + y * k)) {
        cv.fill_path(&g, c);
    }
}

/// The sign filling `r`, still.
pub fn draw(cv: &Canvas, r: R, c: Color) {
    ring(cv, r, [0.0; 6], c);
    piece(cv, r, 1, c);
    piece(cv, r, 2, c);
}

/// Codex waiting on the user: the sign, its outline breathing.
pub fn waiting(cv: &Canvas, r: R, t: f32, calm: bool, c: Color) {
    let o = if calm { 1.0 } else { 0.7 + 0.3 * (0.5 + 0.5 * (t * TAU / 2.4).cos()) };
    ring(cv, r, [0.0; 6], gfx::with_a(c, c.a * o));
    piece(cv, r, 1, c);
    piece(cv, r, 2, c);
}

/// Codex at work: a ripple running round the lobes (each swells a little
/// in turn, staying round), the cursor blinking.
pub fn working(cv: &Canvas, r: R, t: f32, calm: bool, c: Color) {
    if calm {
        return draw(cv, r, c);
    }
    let phase = (t / RIPPLE).fract() * TAU;
    let swell: [f32; 6] = std::array::from_fn(|i| (phase - i as f32 * TAU / 6.0).sin());
    ring(cv, r, swell, c);
    piece(cv, r, 1, c);
    // The cursor: on, then a soft off, like a terminal's.
    let b = (t / BLINK).fract();
    let on = if b < 0.55 { 1.0 } else { 1.0 - ((b - 0.55) / 0.08).min(1.0) * (1.0 - ((b - 0.92) / 0.08).clamp(0.0, 1.0)) };
    piece(cv, r, 2, gfx::with_a(c, c.a * (0.15 + 0.85 * on)));
}

/// Debug (`--render-agents`): ours over the app's outline, the sign big,
/// then two laps of its ripple in frames.
pub fn debug_sheet(cv: &Canvas, x: f32, y: f32, cell: f32, c: Color) {
    // The app's own outline in black, ours over it in red.
    let big = R::new(x, y, cell * 2.0, cell * 2.0);
    cv.fill_rect(big, gfx::rgba(1.0, 1.0, 1.0, 1.0));
    let b = big.inset(6.0, 6.0);
    let k = b.w / 20.0;
    if let Some(g) = geometry_map(cv, &parts()[0], true, k, |px, py| (b.x + px * k, b.y + py * k)) {
        cv.fill_path(&g, gfx::rgba(0.0, 0.0, 0.0, 1.0));
    }
    ring(cv, b, [0.0; 6], gfx::rgba(1.0, 0.1, 0.1, 0.55));
    let b2 = R::new(big.right() + 8.0, y, cell * 2.0, cell * 2.0);
    cv.fill_rect(b2, gfx::rgba(1.0, 1.0, 1.0, 1.0));
    draw(cv, b2.inset(6.0, 6.0), gfx::rgba(0.0, 0.0, 0.0, 1.0));
    let n = 20;
    for k in 0..n {
        let (col, row) = ((k % 10) as f32, (k / 10) as f32);
        let r = R::new(x + col * (cell * 1.4 + 4.0), y + cell * 2.0 + 10.0 + row * (cell * 1.4 + 4.0), cell * 1.4, cell * 1.4);
        cv.fill_rect(r, gfx::rgba(1.0, 1.0, 1.0, 0.04));
        working(cv, r.inset(4.0, 4.0), 2.0 * RIPPLE * k as f32 / n as f32, false, c);
    }
    for (k, s) in [16.0f32, 18.0].iter().enumerate() {
        let r = R::new(x + cell * 4.0 + 32.0 + k as f32 * 34.0, y + 10.0, *s, *s);
        working(cv, r, 0.3, false, c);
    }
}
