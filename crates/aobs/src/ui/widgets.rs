//! Pieces shared by the popup and the settings window.

use super::gfx::{self, draw_switch, rgba, theme, Align, Canvas, Weight, R};

/// The big Control-Center style "hide on screen share" tile.
/// `on` 0..1 animated, `hover`/`press` 0..1.
pub fn master_tile(cv: &Canvas, r: R, on: f32, hover: f32, press: f32, subtitle: &str) {
    let s = 1.0 - 0.035 * press.clamp(-0.5, 1.2);
    cv.begin_anim(r.inset(-2.0, -2.0), s, r.cx(), r.cy(), 0.0, 0.0, 1.0);
    let rad = 18.0;
    let onc = on.clamp(0.0, 1.0);
    // Flat: graphite when off, solid accent when on.
    cv.fill_rrect(r, rad, theme::CELL);
    cv.fill_rrect_accent(r, rad, onc);
    cv.fill_rrect(r, rad, rgba(1.0, 1.0, 1.0, 0.045 * hover));

    // Icon disc with the eye: closed while hiding.
    let (icx, icy, ir) = (r.x + 16.0 + 20.0, r.cy(), 20.0);
    cv.fill_circle(icx, icy, ir, gfx::mix(rgba(1.0, 1.0, 1.0, 0.09), rgba(1.0, 1.0, 1.0, 0.22), onc));
    let openness = 1.0 - onc;
    cv.eye(icx, icy + 0.5, 26.0, openness, None, 1.0 - onc);
    cv.eye(icx, icy + 0.5, 26.0, openness, Some([1.0, 1.0, 1.0]), onc);

    let tx = icx + ir + 12.0;
    let tw = r.right() - gfx::SWITCH_W - 16.0 - 10.0 - tx;
    cv.text(crate::i18n::tr("Скрывать на демонстрации"), R::new(tx, r.y + 13.0, tw, 22.0), 14.5, Weight::Semibold, theme::TEXT, Align::Left);
    let sub_c = gfx::mix(theme::TEXT2, rgba(1.0, 1.0, 1.0, 0.82), onc);
    cv.text(subtitle, R::new(tx, r.y + 34.0, tw, 20.0), 12.0, Weight::Regular, sub_c, Align::Left);

    draw_switch(cv, r.right() - gfx::SWITCH_W - 16.0, r.cy(), on, press.max(0.0), onc > 0.5);
    cv.end_anim();
}

// Design code for list rows: every row starts with a 28 px icon well at
// ICON_X, its text at TEXT_X, and the separator between rows lines up with
// the text (iOS Settings style). Each kind of row has its own well colour.

/// Icon well's left edge from the row's left edge.
pub const ICON_X: f32 = 15.0;
/// Row text from the row's left edge (well + 14 px).
pub const TEXT_X: f32 = ICON_X + 28.0 + 14.0;

/// Well colours, one per kind of row.
pub mod tint {
    use super::gfx::{rgba, Color};
    pub const PERF: Color = rgba(1.0, 0.58, 0.04, 0.92);
    pub const ALTTAB: Color = rgba(0.25, 0.52, 1.0, 0.9);
    pub const DEMO: Color = rgba(0.20, 0.70, 0.45, 0.9);
    pub const MONITORS: Color = rgba(0.37, 0.36, 0.92, 0.92);
    pub const SOUND: Color = rgba(0.16, 0.64, 0.80, 0.92);
    pub const HEADPHONES: Color = rgba(0.85, 0.35, 0.55, 0.9);
    pub const CURSOR: Color = rgba(0.05, 0.60, 0.95, 0.9);
    pub const EDGE: Color = rgba(0.90, 0.30, 0.40, 0.92);
    pub const RULER: Color = rgba(0.96, 0.45, 0.18, 0.92);
    pub const STARTUP: Color = rgba(0.45, 0.72, 0.15, 0.92);
    pub const WINDOWS: Color = rgba(0.0, 0.47, 0.84, 0.92);
    pub const PINS: Color = rgba(1.0, 0.72, 0.0, 0.92);
    pub const DEVICES: Color = rgba(0.38, 0.42, 0.50, 0.95);
    pub const MOUSE: Color = rgba(0.10, 0.62, 0.55, 0.92);
    pub const KNOB: Color = rgba(0.95, 0.40, 0.25, 0.92);
    pub const KEYS: Color = rgba(0.55, 0.40, 0.95, 0.92);
    pub const LIGHT: Color = rgba(0.98, 0.70, 0.10, 0.92);
    pub const DPI: Color = rgba(0.15, 0.58, 0.92, 0.92);
    pub const BLINK: Color = rgba(0.30, 0.68, 0.30, 0.92);
    pub const ISLAND: Color = rgba(0.24, 0.26, 0.32, 0.98);
    pub const CHIME: Color = rgba(1.0, 0.22, 0.38, 0.92);
    pub const WAVE: Color = rgba(0.10, 0.60, 0.85, 0.92);
    pub const APPS: Color = rgba(0.20, 0.55, 0.95, 0.92);
    pub const ACTIONS: Color = rgba(0.95, 0.55, 0.15, 0.92);
    pub const MACRO: Color = rgba(0.88, 0.22, 0.35, 0.92);
    pub const FILES: Color = rgba(0.30, 0.62, 0.85, 0.92);
    pub const MEMORY: Color = rgba(0.20, 0.66, 0.50, 0.92);
    pub const AGENTS: Color = rgba(0.62, 0.40, 0.95, 0.92);
    pub const LANG: Color = rgba(0.12, 0.62, 0.72, 0.92);
    /// Run as admin.
    pub const ADMIN: Color = rgba(0.95, 0.62, 0.10, 0.92);
    /// Low battery notice.
    pub const LOW: Color = rgba(0.92, 0.26, 0.22, 0.94);
    pub const MIC: Color = rgba(0.86, 0.30, 0.52, 0.92);
    pub const DENOISE: Color = rgba(0.16, 0.66, 0.60, 0.92);
    pub const PITCH: Color = rgba(0.98, 0.52, 0.18, 0.92);
    pub const GLITCH: Color = rgba(0.55, 0.42, 0.95, 0.92);
    /// The taskbar page and its situations.
    pub const TASKBAR: Color = rgba(0.16, 0.50, 0.96, 0.92);
    pub const DESKTOP: Color = rgba(0.10, 0.64, 0.80, 0.92);
    pub const WINDOW: Color = rgba(0.42, 0.47, 0.58, 0.95);
    pub const MAXIMIZED: Color = rgba(0.52, 0.38, 0.94, 0.92);
    pub const SEARCH: Color = rgba(0.96, 0.46, 0.18, 0.92);
    pub const TASKVIEW: Color = rgba(0.13, 0.62, 0.54, 0.92);
    pub const SAVER: Color = rgba(0.36, 0.72, 0.22, 0.92);
    pub const IGNORE: Color = rgba(0.86, 0.28, 0.32, 0.92);
    pub const PEEK: Color = rgba(0.40, 0.46, 0.62, 0.95);
    pub const LINE: Color = rgba(0.70, 0.52, 0.26, 0.92);
    /// The sensors page and its numbers.
    pub const SENSORS: Color = rgba(0.96, 0.40, 0.32, 0.92);
    pub const CPU: Color = rgba(0.20, 0.55, 0.98, 0.92);
    pub const RAM: Color = rgba(0.70, 0.38, 0.90, 0.92);
    pub const GPU: Color = rgba(0.30, 0.74, 0.25, 0.92);
    pub const DISK: Color = rgba(0.95, 0.62, 0.12, 0.92);
    pub const NET: Color = rgba(0.10, 0.66, 0.82, 0.92);
    pub const TEMP: Color = rgba(0.94, 0.33, 0.25, 0.92);
}

/// The separator above a row of an icon group.
pub fn row_sep(cv: &Canvas, row: R) {
    cv.fill_rect(R::new(row.x + TEXT_X, row.y, row.w - TEXT_X, 0.75), theme::SEP);
}

/// The row's icon well, at the design-code spot.
pub fn row_well(cv: &Canvas, row: R, color: gfx::Color) -> R {
    icon_well(cv, row.x + ICON_X, row.cy(), color)
}

/// A filled white polygon (closed), for glyphs.
fn poly(cv: &Canvas, pts: &[(f32, f32)]) {
    if pts.len() < 3 {
        return;
    }
    if let Some(geom) = cv.path(|sink| unsafe {
        use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F};
        sink.BeginFigure(D2D_POINT_2F { x: pts[0].0, y: pts[0].1 }, D2D1_FIGURE_BEGIN_FILLED);
        for p in &pts[1..] {
            sink.AddLine(D2D_POINT_2F { x: p.0, y: p.1 });
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    }) {
        cv.fill_path(&geom, theme::WHITE);
    }
}

/// Lightning bolt (performance mode).
pub fn glyph_bolt(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    poly(cv, &[(x + 1.8, y - 8.0), (x - 5.2, y + 1.4), (x - 0.6, y + 1.4), (x - 1.8, y + 8.0), (x + 5.2, y - 1.4), (x + 0.6, y - 1.4)]);
}

/// Start with Windows: a turning arrow — comes back on its own.
pub fn glyph_launch(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    let (rad, from, to) = (7.0_f32, -50.0_f32, 235.0_f32);
    cv.arc(x, y, rad, from, to, theme::WHITE, 1.6);
    // Arrowhead at the end, pointing along the clockwise turn.
    let a = to.to_radians();
    let (c, sn) = (a.cos(), a.sin());
    let (px, py) = (x + c * rad, y + sn * rad);
    let (tx, ty) = (-sn, c);
    poly(cv, &[(px + tx * 3.6, py + ty * 3.6), (px + c * 3.2, py + sn * 3.2), (px - c * 3.2, py - sn * 3.2)]);
}

/// Language: a globe, its meridian and two parallels — one path, one stroke.
pub fn glyph_globe(cv: &Canvas, r: R) {
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D_POINT_2F, D2D_SIZE_F};
    use windows::Win32::Graphics::Direct2D::{D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_SWEEP_DIRECTION_CLOCKWISE};
    let (x, y) = (r.cx(), r.cy());
    let (rad, mer) = (7.8_f32, 3.6_f32);
    let p = |px: f32, py: f32| D2D_POINT_2F { x: px, y: py };
    let half_arc = |to: D2D_POINT_2F, w: f32, h: f32| D2D1_ARC_SEGMENT {
        point: to,
        size: D2D_SIZE_F { width: w, height: h },
        rotationAngle: 0.0,
        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    let k = rad * 0.42;
    let half = (rad * rad - k * k).sqrt();
    if let Some(geom) = cv.path(|s| unsafe {
        // The outline and the meridian: each two half-ellipses, top to bottom and back.
        for w in [rad, mer] {
            s.BeginFigure(p(x, y - rad), D2D1_FIGURE_BEGIN_HOLLOW);
            s.AddArc(&half_arc(p(x, y + rad), w, rad));
            s.AddArc(&half_arc(p(x, y - rad), w, rad));
            s.EndFigure(D2D1_FIGURE_END_CLOSED);
        }
        for py in [y - k, y + k] {
            s.BeginFigure(p(x - half, py), D2D1_FIGURE_BEGIN_HOLLOW);
            s.AddLine(p(x + half, py));
            s.EndFigure(D2D1_FIGURE_END_OPEN);
        }
    }) {
        cv.stroke_path(&geom, theme::WHITE, 1.4);
    }
}

/// Speaker with two sound waves.
pub fn glyph_speaker(cv: &Canvas, r: R) {
    let (x, y) = (r.cx() - 2.5, r.cy());
    poly(cv, &[(x - 6.0, y - 2.6), (x - 3.0, y - 2.6), (x + 1.2, y - 6.6), (x + 1.2, y + 6.6), (x - 3.0, y + 2.6), (x - 6.0, y + 2.6)]);
    cv.arc(x + 2.0, y, 3.6, -50.0, 50.0, theme::WHITE, 1.5);
    cv.arc(x + 2.0, y, 7.0, -50.0, 50.0, theme::WHITE, 1.5);
}

/// Switch sound: a little bell with its clapper.
pub fn glyph_chime(cv: &Canvas, r: R) {
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F};
    let (cx, cy) = (r.cx(), r.cy() - 0.5);
    let p = |x: f32, y: f32| D2D_POINT_2F { x: cx + x, y: cy + y };
    let seg = |a, b, c| D2D1_BEZIER_SEGMENT { point1: a, point2: b, point3: c };
    if let Some(g) = cv.path(|s| unsafe {
        s.BeginFigure(p(-6.5, 4.5), D2D1_FIGURE_BEGIN_FILLED);
        s.AddBezier(&seg(p(-5.0, 3.0), p(-5.0, 1.0), p(-5.0, -1.0)));
        s.AddBezier(&seg(p(-5.0, -5.0), p(-2.8, -7.0), p(0.0, -7.0)));
        s.AddBezier(&seg(p(2.8, -7.0), p(5.0, -5.0), p(5.0, -1.0)));
        s.AddBezier(&seg(p(5.0, 1.0), p(5.0, 3.0), p(6.5, 4.5)));
        s.EndFigure(D2D1_FIGURE_END_CLOSED);
    }) {
        cv.fill_path(&g, theme::WHITE);
    }
    cv.fill_circle(cx, cy + 6.6, 1.9, theme::WHITE);
    cv.fill_circle(cx, cy - 7.6, 1.2, theme::WHITE);
}

/// Cursor crossing: a low "water" square and a higher empty one; the pointer
/// has come out onto the higher one at the same height, a drop of water
/// still clinging behind it.
pub fn glyph_cursor(cv: &Canvas, r: R) {
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F};
    let (ox, oy) = (r.x, r.y);
    let p = |x: f32, y: f32| D2D_POINT_2F { x: ox + x, y: oy + y };

    // Water: the low square and the drop, one shape at one opacity.
    cv.push_layer(0.34, None);
    cv.fill_rrect(R::new(ox + 2.5, oy + 10.0, 11.0, 11.0), 2.5, theme::WHITE);
    if let Some(drop) = cv.path(|s| unsafe {
        s.BeginFigure(p(13.0, 10.8), D2D1_FIGURE_BEGIN_FILLED);
        s.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p(15.0, 10.8), point2: p(15.6, 12.4), point3: p(17.2, 13.8) });
        s.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p(15.8, 15.4), point2: p(15.2, 16.4), point3: p(13.0, 16.4) });
        s.EndFigure(D2D1_FIGURE_END_CLOSED);
    }) {
        cv.fill_path(&drop, theme::WHITE);
    }
    cv.pop_layer();

    // Land: the higher square, outlined.
    cv.stroke_rrect(R::new(ox + 14.5, oy + 6.0, 10.5, 10.0), 2.5, theme::WHITE, 1.3);

    // Pointer, cut out of what is under it by a ring of the well's colour.
    let (tx, ty, k) = (16.6, 8.6, 0.8);
    let pts = [(0.0, 0.0), (0.0, 9.7), (2.3, 7.6), (4.1, 11.4), (5.8, 10.7), (4.0, 7.0), (7.0, 6.8)];
    if let Some(ptr) = cv.path(|s| unsafe {
        s.BeginFigure(p(tx, ty), D2D1_FIGURE_BEGIN_FILLED);
        for &(x, y) in &pts[1..] {
            s.AddLine(p(tx + x * k, ty + y * k));
        }
        s.EndFigure(D2D1_FIGURE_END_CLOSED);
    }) {
        cv.stroke_path(&ptr, tint::CURSOR, 2.0);
        cv.fill_path(&ptr, theme::WHITE);
    }
}

/// Hold at the edge: a pointer pressed against a wall.
pub fn glyph_edge(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.fill_rrect(R::new(x + 4.0, y - 8.5, 2.6, 17.0), 1.3, theme::WHITE);
    // Pointer tip touching the wall, aimed right.
    let (tx, ty) = (x + 2.6, y);
    poly(cv, &[(tx, ty), (tx - 8.6, ty - 5.4), (tx - 6.6, ty), (tx - 8.6, ty + 5.4)]);
    // Push lines behind it.
    cv.push_layer(0.55, None);
    cv.line(x - 10.0, y - 3.0, x - 7.4, y - 3.0, theme::WHITE, 1.4);
    cv.line(x - 10.0, y + 3.0, x - 7.4, y + 3.0, theme::WHITE, 1.4);
    cv.pop_layer();
}

/// A ruler with marks.
pub fn glyph_ruler(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy() + 1.0);
    cv.stroke_rrect(R::new(x - 9.0, y - 3.5, 18.0, 7.5), 1.6, theme::WHITE, 1.5);
    for (i, l) in [3.0_f32, 2.0, 3.0, 2.0, 3.0].iter().enumerate() {
        let tx = x - 6.0 + i as f32 * 3.0;
        cv.line(tx, y - 3.5, tx, y - 3.5 + l, theme::WHITE, 1.2);
    }
}

/// A monitor with its number on the screen.
pub fn glyph_monitor_n(cv: &Canvas, r: R, n: usize) {
    let (x, y) = (r.cx(), r.cy() - 1.5);
    cv.stroke_rrect(R::new(x - 8.5, y - 6.0, 17.0, 12.0), 2.2, theme::WHITE, 1.5);
    cv.line(x, y + 6.0, x, y + 8.5, theme::WHITE, 1.5);
    cv.line(x - 4.0, y + 8.8, x + 4.0, y + 8.8, theme::WHITE, 1.5);
    cv.text(&n.to_string(), R::new(x - 8.0, y - 6.0, 16.0, 12.0), 9.0, Weight::Bold, theme::WHITE, Align::Center);
}

/// Four panes (Windows' own choice).
pub fn glyph_windows(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    let (s, g) = (6.0, 1.4);
    for (i, j) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        cv.fill_rect(R::new(x - s - g * 0.5 + i * (s + g), y - s - g * 0.5 + j * (s + g), s, s), theme::WHITE);
    }
}

/// Headphones: a band and two cups.
pub fn glyph_headphones(cv: &Canvas, r: R) {
    let (cx, cy) = (r.cx(), r.cy() + 1.5);
    cv.arc(cx, cy, 6.5, 180.0, 360.0, theme::WHITE, 1.7);
    cv.fill_rrect(R::new(cx - 8.2, cy - 0.5, 4.0, 6.5), 1.5, theme::WHITE);
    cv.fill_rrect(R::new(cx + 4.2, cy - 0.5, 4.0, 6.5), 1.5, theme::WHITE);
}

/// Rounded square icon well. Quiet graphite unless `color` says otherwise.
pub fn icon_well(cv: &Canvas, x: f32, cy: f32, color: gfx::Color) -> R {
    let r = R::new(x, cy - 14.0, 28.0, 28.0);
    cv.fill_rrect(r, 8.0, color);
    r
}

/// Gear glyph (settings): eight teeth and a round hole.
pub fn glyph_gear(cv: &Canvas, r: R) {
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F};
    let (cx, cy) = (r.cx(), r.cy());
    let (teeth, outer, inner, hole) = (8, 8.6_f32, 6.4_f32, 2.9_f32);
    let at = |rad: f32, a: f32| D2D_POINT_2F { x: cx + rad * a.cos(), y: cy + rad * a.sin() };
    let step = std::f32::consts::TAU / teeth as f32;
    // Each tooth: flat top (narrow) on a wider base, so it tapers a little.
    let (top, base) = (step * 0.17, step * 0.27);
    if let Some(geom) = cv.path(|s| unsafe {
        for i in 0..teeth {
            let a = i as f32 * step;
            let p = [at(inner, a - base), at(outer, a - top), at(outer, a + top), at(inner, a + base)];
            if i == 0 {
                s.BeginFigure(p[0], D2D1_FIGURE_BEGIN_FILLED);
            } else {
                s.AddLine(p[0]);
            }
            for q in &p[1..] {
                s.AddLine(*q);
            }
        }
        s.EndFigure(D2D1_FIGURE_END_CLOSED);
        // The hole: a second figure; the default alternate fill cuts it out.
        let n = 24;
        s.BeginFigure(at(hole, 0.0), D2D1_FIGURE_BEGIN_FILLED);
        for i in 1..n {
            s.AddLine(at(hole, i as f32 * std::f32::consts::TAU / n as f32));
        }
        s.EndFigure(D2D1_FIGURE_END_CLOSED);
    }) {
        cv.fill_path(&geom, theme::WHITE);
    }
}

/// Power glyph (quit).
pub fn glyph_power(cv: &Canvas, r: R) {
    let (cx, cy) = (r.cx(), r.cy() + 0.5);
    cv.arc(cx, cy, 6.0, -60.0, 240.0, theme::WHITE, 1.8);
    cv.line(cx, cy - 8.0, cx, cy - 2.5, theme::WHITE, 1.8);
}

/// Two stacked windows (Alt+Tab).
pub fn glyph_alttab(cv: &Canvas, r: R) {
    let (cx, cy) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(cx - 7.0, cy - 6.5, 10.5, 8.5), 2.0, theme::WHITE, 1.5);
    cv.fill_rrect(R::new(cx - 3.0, cy - 1.5, 10.0, 8.0), 2.0, theme::WHITE);
}

// ------------------------------------------------------------ devices --

/// A keyboard: outline, two rows of keys, a space bar.
pub fn glyph_keyboard(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 9.5, y - 6.0, 19.0, 12.0), 2.4, theme::WHITE, 1.4);
    for row in 0..2 {
        for i in 0..4 {
            cv.fill_rrect(R::new(x - 6.6 + i as f32 * 3.6, y - 3.4 + row as f32 * 2.9, 2.0, 1.8), 0.5, theme::WHITE);
        }
    }
    cv.fill_rrect(R::new(x - 4.2, y + 2.6, 8.4, 1.6), 0.6, theme::WHITE);
}

/// A mouse: a rounded body, the split between the buttons, the wheel.
pub fn glyph_mouse(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 5.5, y - 8.5, 11.0, 17.0), 5.5, theme::WHITE, 1.5);
    cv.line(x - 5.0, y - 1.5, x + 5.0, y - 1.5, theme::WHITE, 1.2);
    cv.line(x, y - 8.0, x, y - 1.5, theme::WHITE, 1.2);
    cv.fill_rrect(R::new(x - 0.9, y - 6.0, 1.8, 3.2), 0.9, theme::WHITE);
}

/// The volume knob: a dial with its mark and an arc of travel.
pub fn glyph_knob(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.arc(x, y, 8.6, 130.0, 410.0, gfx::with_a(theme::WHITE, 0.55), 1.3);
    cv.fill_circle(x, y, 5.6, theme::WHITE);
    let a = (-60.0_f32).to_radians();
    cv.line(x, y, x + a.cos() * 4.2, y + a.sin() * 4.2, gfx::rgba(0.0, 0.0, 0.0, 0.55), 1.6);
}

/// Remapped keys: a key, an arrow, another key.
pub fn glyph_remap(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 9.5, y - 4.0, 7.0, 7.0), 1.8, theme::WHITE, 1.4);
    cv.fill_rrect(R::new(x + 2.5, y - 4.0, 7.0, 7.0), 1.8, theme::WHITE);
    cv.line(x - 1.6, y - 0.5, x + 1.4, y - 0.5, theme::WHITE, 1.3);
    poly(cv, &[(x + 2.2, y - 0.5), (x + 0.4, y - 2.3), (x + 0.4, y + 1.3)]);
}

/// Backlight: a sun.
pub fn glyph_light(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.fill_circle(x, y, 3.8, theme::WHITE);
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::TAU / 8.0;
        let (c, s) = (a.cos(), a.sin());
        cv.line(x + c * 6.0, y + s * 6.0, x + c * 8.4, y + s * 8.4, theme::WHITE, 1.5);
    }
}

/// Mouse sensitivity: crosshairs.
pub fn glyph_dpi(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.arc(x, y, 6.2, 0.0, 360.0, theme::WHITE, 1.5);
    cv.fill_circle(x, y, 1.6, theme::WHITE);
    for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
        cv.line(x + dx * 4.0, y + dy * 4.0, x + dx * 9.0, y + dy * 9.0, theme::WHITE, 1.5);
    }
}

/// Start a program: a window with an arrow out of its corner.
pub fn glyph_run(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 8.0, y - 5.5, 13.0, 13.0), 2.2, theme::WHITE, 1.5);
    cv.line(x - 1.0, y + 1.0, x + 7.0, y - 7.0, theme::WHITE, 1.6);
    poly(cv, &[(x + 8.4, y - 8.4), (x + 8.4, y - 2.4), (x + 2.4, y - 8.4)]);
}

/// The device's own memory: a chip with pins.
pub fn glyph_chip(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 5.5, y - 5.5, 11.0, 11.0), 2.0, theme::WHITE, 1.5);
    cv.fill_rrect(R::new(x - 2.2, y - 2.2, 4.4, 4.4), 1.0, theme::WHITE);
    for k in [-2.8_f32, 0.0, 2.8] {
        cv.line(x + k, y - 5.5, x + k, y - 8.5, theme::WHITE, 1.3);
        cv.line(x + k, y + 5.5, x + k, y + 8.5, theme::WHITE, 1.3);
        cv.line(x - 5.5, y + k, x - 8.5, y + k, theme::WHITE, 1.3);
        cv.line(x + 5.5, y + k, x + 8.5, y + k, theme::WHITE, 1.3);
    }
}

/// Save to a file: a tray with an arrow up out of it.
pub fn glyph_export(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.polyline(&[(x - 7.5, y + 1.0), (x - 7.5, y + 7.0), (x + 7.5, y + 7.0), (x + 7.5, y + 1.0)], theme::WHITE, 1.6);
    cv.line(x, y + 3.0, x, y - 5.0, theme::WHITE, 1.7);
    poly(cv, &[(x, y - 8.5), (x - 4.2, y - 3.8), (x + 4.2, y - 3.8)]);
}

/// Run as admin: a shield with a tick.
pub fn glyph_shield(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.polyline(&[(x, y - 8.5), (x + 7.0, y - 5.8), (x + 6.4, y + 1.5), (x, y + 8.5), (x - 6.4, y + 1.5), (x - 7.0, y - 5.8), (x, y - 8.5)], theme::WHITE, 1.6);
    cv.polyline(&[(x - 3.2, y - 0.2), (x - 0.8, y + 2.4), (x + 3.4, y - 2.8)], theme::WHITE, 1.6);
}

/// Load from a file: a tray with an arrow down into it.
pub fn glyph_import(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.polyline(&[(x - 7.5, y + 1.0), (x - 7.5, y + 7.0), (x + 7.5, y + 7.0), (x + 7.5, y + 1.0)], theme::WHITE, 1.6);
    cv.line(x, y - 8.0, x, y + 0.5, theme::WHITE, 1.7);
    poly(cv, &[(x, y + 4.0), (x - 4.2, y - 0.7), (x + 4.2, y - 0.7)]);
}

/// A site: a globe.
pub fn glyph_link(cv: &Canvas, r: R) {
    // Two links of a chain, slanting up to the right, each through the other.
    let (x, y) = (r.cx(), r.cy());
    let a = -std::f32::consts::FRAC_PI_4;
    let (dx, dy) = (a.cos(), a.sin());
    let (half, rad) = (2.6_f32, 3.3_f32);
    for off in [-3.0_f32, 3.0] {
        let (cx, cy) = (x + dx * off, y + dy * off);
        let mut pts: Vec<(f32, f32)> = Vec::with_capacity(42);
        // Round end ahead, then the round end behind: a capsule.
        for (end, from) in [(half, a - std::f32::consts::FRAC_PI_2), (-half, a + std::f32::consts::FRAC_PI_2)] {
            let (ex, ey) = (cx + dx * end, cy + dy * end);
            for i in 0..=20 {
                let t = from + i as f32 / 20.0 * std::f32::consts::PI;
                pts.push((ex + t.cos() * rad, ey + t.sin() * rad));
            }
        }
        pts.push(pts[0]);
        cv.polyline(&pts, theme::WHITE, 1.8);
    }
}

/// Typed text: a capital T over a line.
pub fn glyph_text(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.line(x - 6.5, y - 6.5, x + 6.5, y - 6.5, theme::WHITE, 2.0);
    cv.line(x, y - 6.5, x, y + 5.0, theme::WHITE, 2.0);
    cv.line(x - 8.0, y + 8.0, x + 8.0, y + 8.0, theme::WHITE, 1.2);
}

/// A macro: a record dot and the presses after it.
pub fn glyph_macro(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.fill_circle(x - 4.5, y, 4.0, theme::WHITE);
    for (i, h) in [5.0_f32, 9.0, 6.0].iter().enumerate() {
        let bx = x + 2.5 + i as f32 * 3.4;
        cv.line(bx, y - h / 2.0, bx, y + h / 2.0, theme::WHITE, 1.8);
    }
}

/// Profile shown on the keyboard: a key with flash marks around it.
pub fn glyph_blink(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy() + 1.5);
    cv.fill_rrect(R::new(x - 4.0, y - 3.0, 8.0, 7.0), 1.8, theme::WHITE);
    for (a, l) in [(-90.0_f32, 2.6), (-35.0, 2.4), (-145.0, 2.4)] {
        let (c, s) = (a.to_radians().cos(), a.to_radians().sin());
        cv.line(x + c * 6.6, y - 0.5 + s * 6.6, x + c * (6.6 + l), y - 0.5 + s * (6.6 + l), theme::WHITE, 1.5);
    }
}

/// Shown at the top of the screen: the edge with an island hanging off it.
pub fn glyph_island(cv: &Canvas, r: R) {
    use windows::Win32::Graphics::Direct2D::Common::*;
    let (x, y) = (r.cx(), r.cy());
    // The screen edge, and a notch like a real one hanging off it: straight
    // sides, a flat bottom with small soft corners, concave shoulders.
    let t = y - 4.2;
    cv.line(x - 9.5, t, x + 9.5, t, theme::WHITE, 1.5);
    let (x0, x1) = (x - 7.5, x + 7.5);
    let (top, lb, bot) = (t - 0.75, t + 0.75, t + 9.0);
    let (rad, sh, k) = (2.4_f32, 1.8_f32, 0.4_f32);
    let p = |x: f32, y: f32| D2D_POINT_2F { x, y };
    let curve = |s: &windows::Win32::Graphics::Direct2D::ID2D1GeometrySink, a: D2D_POINT_2F, b: D2D_POINT_2F, c: D2D_POINT_2F| unsafe {
        s.AddBezier(&D2D1_BEZIER_SEGMENT { point1: a, point2: b, point3: c });
    };
    if let Some(geom) = cv.path(|s| unsafe {
        s.BeginFigure(p(x0 - sh, top), D2D1_FIGURE_BEGIN_FILLED);
        s.AddLine(p(x0 - sh, lb));
        curve(s, p(x0 - sh * k, lb), p(x0, lb + sh * k), p(x0, lb + sh));
        s.AddLine(p(x0, bot - rad));
        curve(s, p(x0, bot - rad * k), p(x0 + rad * k, bot), p(x0 + rad, bot));
        s.AddLine(p(x1 - rad, bot));
        curve(s, p(x1 - rad * k, bot), p(x1, bot - rad * k), p(x1, bot - rad));
        s.AddLine(p(x1, lb + sh));
        curve(s, p(x1, lb + sh * k), p(x1 + sh * k, lb), p(x1 + sh, lb));
        s.AddLine(p(x1 + sh, top));
        s.EndFigure(D2D1_FIGURE_END_CLOSED);
    }) {
        cv.fill_path(&geom, theme::WHITE);
    }
    cv.fill_circle(x, (lb + bot) * 0.5, 1.5, gfx::rgba(0.0, 0.0, 0.0, 0.45));
}

/// A light running over the keys: a wave.
pub fn glyph_wave(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    let pts: Vec<(f32, f32)> = (0..=16).map(|i| {
        let t = i as f32 / 16.0;
        (x - 9.0 + 18.0 * t, y + (t * std::f32::consts::TAU * 1.25).sin() * 4.0)
    }).collect();
    cv.polyline(&pts, theme::WHITE, 1.7);
}

/// A plus in a well (add something).
pub fn glyph_plus(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.line(x - 6.0, y, x + 6.0, y, theme::WHITE, 1.8);
    cv.line(x, y - 6.0, x, y + 6.0, theme::WHITE, 1.8);
}

/// Apps: four tiles.
pub fn glyph_apps(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    for (i, j) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        cv.fill_rrect(R::new(x - 7.5 + i * 8.0, y - 7.5 + j * 8.0, 7.0, 7.0), 2.0, theme::WHITE);
    }
}

/// A battery at `pct`, `w` wide, left edge at `x` (charging: a bolt).
pub fn battery(cv: &Canvas, x: f32, cy: f32, pct: u8, charging: bool, c: gfx::Color) {
    let body = R::new(x, cy - 5.5, 22.0, 11.0);
    cv.stroke_rrect(body, 3.0, gfx::with_a(c, 0.55), 1.2);
    cv.fill_rrect(R::new(body.right() + 1.2, cy - 2.2, 1.8, 4.4), 0.8, gfx::with_a(c, 0.55));
    let fill = if pct <= 15 { theme::RED } else if charging { gfx::rgba(0.2, 0.8, 0.35, 1.0) } else { c };
    let w = (body.w - 4.0) * (pct.min(100) as f32 / 100.0);
    if w > 0.5 {
        cv.fill_rrect(R::new(body.x + 2.0, body.y + 2.0, w, body.h - 4.0), 1.6, fill);
    }
}

/// Charge unknown (signal lost): three dots ending at `right`; their width.
pub fn dots_unknown(cv: &Canvas, right: f32, cy: f32, c: gfx::Color) -> f32 {
    for i in 0..3 {
        cv.fill_circle(right - 2.0 - i as f32 * 6.0, cy, 1.9, c);
    }
    16.0
}

/// A bell centred at (cx, cy), `k` its scale (1: about 18 px tall).
pub fn glyph_bell(cv: &Canvas, cx: f32, cy: f32, k: f32, c: gfx::Color) {
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F};
    let p = |x: f32, y: f32| D2D_POINT_2F { x: cx + x * k, y: cy + y * k };
    if let Some(geom) = cv.path(|sink| unsafe {
        // Dome, straight sides, the rim flaring out.
        sink.BeginFigure(p(-5.6, 3.2), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(p(-5.6, -1.4));
        sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p(-5.6, -8.4), point2: p(5.6, -8.4), point3: p(5.6, -1.4) });
        sink.AddLine(p(5.6, 3.2));
        sink.AddLine(p(7.4, 5.4));
        sink.AddLine(p(-7.4, 5.4));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    }) {
        cv.fill_path(&geom, c);
    }
    cv.fill_circle(cx, cy - 7.6 * k, 1.3 * k, c);
    cv.fill_circle(cx, cy + 7.3 * k, 1.9 * k, c);
}

/// Profile looks: (id, name, well colour).
pub const PROFILES: [(&str, &str, gfx::Color); 9] = [
    ("main", "Основной", gfx::rgba(0.62, 0.40, 0.90, 0.95)),
    ("music", "Музыка", gfx::rgba(0.98, 0.30, 0.45, 0.92)),
    ("games", "Игры", gfx::rgba(0.25, 0.72, 0.35, 0.92)),
    ("work", "Работа", gfx::rgba(0.80, 0.52, 0.22, 0.92)),
    ("video", "Кино", gfx::rgba(0.92, 0.25, 0.25, 0.92)),
    ("code", "Код", gfx::rgba(0.10, 0.62, 0.70, 0.92)),
    ("chat", "Звонки", gfx::rgba(0.18, 0.70, 0.55, 0.92)),
    ("draw", "Рисование", gfx::rgba(0.95, 0.62, 0.10, 0.92)),
    ("night", "Ночь", gfx::rgba(0.30, 0.32, 0.75, 0.95)),
];

/// A profile look's well colour.
pub fn profile_tint(icon: &str) -> gfx::Color {
    PROFILES.iter().find(|p| p.0 == icon).map_or(PROFILES[0].2, |p| p.2)
}

/// Profile looks: a glyph per kind, drawn white on its well.
pub fn glyph_profile(cv: &Canvas, r: R, icon: &str) {
    let (x, y) = (r.cx(), r.cy());
    match icon {
        "music" => {
            cv.fill_circle(x - 3.0, y + 4.5, 3.0, theme::WHITE);
            cv.line(x - 0.6, y + 4.5, x - 0.6, y - 7.5, theme::WHITE, 1.6);
            poly(cv, &[(x - 1.4, y - 8.0), (x + 6.0, y - 5.2), (x + 6.0, y - 2.2), (x - 1.4, y - 5.0)]);
        }
        "games" => {
            cv.fill_rrect(R::new(x - 9.5, y - 5.0, 19.0, 10.5), 5.0, theme::WHITE);
            let k = gfx::rgba(0.0, 0.0, 0.0, 0.55);
            cv.line(x - 6.6, y, x - 2.6, y, k, 1.5);
            cv.line(x - 4.6, y - 2.0, x - 4.6, y + 2.0, k, 1.5);
            cv.fill_circle(x + 3.8, y - 1.2, 1.2, k);
            cv.fill_circle(x + 6.0, y + 1.2, 1.2, k);
        }
        "work" => {
            cv.fill_rrect(R::new(x - 9.0, y - 4.0, 18.0, 12.0), 2.5, theme::WHITE);
            cv.stroke_rrect(R::new(x - 3.6, y - 8.0, 7.2, 5.0), 1.5, theme::WHITE, 1.5);
            cv.line(x - 9.0, y + 0.8, x + 9.0, y + 0.8, gfx::rgba(0.0, 0.0, 0.0, 0.35), 1.2);
        }
        "video" => {
            cv.fill_rrect(R::new(x - 9.5, y - 6.5, 19.0, 13.0), 3.0, theme::WHITE);
            let k = gfx::rgba(0.0, 0.0, 0.0, 0.55);
            if let Some(g) = cv.path(|s| unsafe {
                use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F};
                s.BeginFigure(D2D_POINT_2F { x: x - 2.5, y: y - 4.0 }, D2D1_FIGURE_BEGIN_FILLED);
                s.AddLine(D2D_POINT_2F { x: x + 4.0, y });
                s.AddLine(D2D_POINT_2F { x: x - 2.5, y: y + 4.0 });
                s.EndFigure(D2D1_FIGURE_END_CLOSED);
            }) {
                cv.fill_path(&g, k);
            }
        }
        "code" => {
            cv.polyline(&[(x - 4.5, y - 5.5), (x - 9.0, y), (x - 4.5, y + 5.5)], theme::WHITE, 1.8);
            cv.polyline(&[(x + 4.5, y - 5.5), (x + 9.0, y), (x + 4.5, y + 5.5)], theme::WHITE, 1.8);
            cv.line(x + 1.8, y - 7.0, x - 1.8, y + 7.0, theme::WHITE, 1.6);
        }
        "chat" => {
            cv.fill_rrect(R::new(x - 9.0, y - 7.5, 18.0, 12.5), 4.5, theme::WHITE);
            poly(cv, &[(x - 5.0, y + 3.0), (x - 6.5, y + 8.5), (x - 0.5, y + 4.0)]);
        }
        "draw" => {
            let (c, s) = (45.0_f32.to_radians().cos(), 45.0_f32.to_radians().sin());
            let p = |u: f32, v: f32| (x + u * c - v * s, y + u * s + v * c);
            poly(cv, &[p(-9.0, -2.4), p(4.0, -2.4), p(8.5, 0.0), p(4.0, 2.4), p(-9.0, 2.4)]);
        }
        "night" => {
            if let Some(g) = cv.path(|sk| unsafe {
                use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F, D2D_SIZE_F};
                use windows::Win32::Graphics::Direct2D::{D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE};
                sk.BeginFigure(D2D_POINT_2F { x: x + 1.0, y: y - 8.0 }, D2D1_FIGURE_BEGIN_FILLED);
                sk.AddArc(&D2D1_ARC_SEGMENT { point: D2D_POINT_2F { x: x + 7.5, y: y + 4.0 }, size: D2D_SIZE_F { width: 8.0, height: 8.0 }, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, arcSize: D2D1_ARC_SIZE_LARGE });
                sk.AddArc(&D2D1_ARC_SEGMENT { point: D2D_POINT_2F { x: x + 1.0, y: y - 8.0 }, size: D2D_SIZE_F { width: 7.0, height: 7.0 }, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE, arcSize: D2D1_ARC_SIZE_SMALL });
                sk.EndFigure(D2D1_FIGURE_END_CLOSED);
            }) {
                cv.fill_path(&g, theme::WHITE);
            }
        }
        _ => {
            // Main: a star.
            let mut pts = Vec::new();
            for i in 0..10 {
                let a = (-90.0 + i as f32 * 36.0).to_radians();
                let rad = if i % 2 == 0 { 8.6 } else { 3.8 };
                pts.push((x + a.cos() * rad, y + 0.8 + a.sin() * rad));
            }
            poly(cv, &pts);
        }
    }
}

/// The word for `n` things in the current language, given in Russian:
/// 1 окно, 2 окна, 5 окон.
pub fn plural<'a>(n: usize, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    crate::i18n::plural(n, one, few, many)
}

/// Microphone: a capsule on a stand.
pub fn glyph_mic(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy() - 1.5);
    cv.fill_rrect(R::new(x - 3.4, y - 7.5, 6.8, 11.5), 3.4, theme::WHITE);
    cv.arc(x, y - 0.5, 6.2, 0.0, 180.0, theme::WHITE, 1.6);
    cv.line(x, y + 5.7, x, y + 8.8, theme::WHITE, 1.6);
    cv.line(x - 3.4, y + 9.0, x + 3.4, y + 9.0, theme::WHITE, 1.6);
}

/// Noise suppression: a scratchy line smoothing out into a clean wave.
pub fn glyph_denoise(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    let jag = [(-9.5, 0.0), (-8.0, -3.5), (-6.8, 2.8), (-5.4, -2.2), (-4.2, 3.4), (-3.0, -1.0), (-1.6, 0.6)];
    let mut pts: Vec<(f32, f32)> = jag.iter().map(|(a, b)| (x + a, y + b)).collect();
    for i in 0..=12 {
        let t = i as f32 / 12.0;
        pts.push((x - 1.6 + 11.1 * t, y + (t * std::f32::consts::TAU).sin() * -4.0 * (0.4 + 0.6 * t)));
    }
    cv.polyline(&pts, theme::WHITE, 1.6);
}

/// Pitch: a note with arrows up and down.
pub fn glyph_pitch(cv: &Canvas, r: R) {
    let (x, y) = (r.cx() - 2.5, r.cy());
    cv.fill_circle(x - 1.5, y + 5.0, 3.0, theme::WHITE);
    cv.line(x + 1.2, y + 5.0, x + 1.2, y - 7.5, theme::WHITE, 1.6);
    cv.polyline(&[(x + 1.2, y - 7.5), (x + 4.5, y - 5.5), (x + 4.5, y - 3.0)], theme::WHITE, 1.6);
    let ax = x + 8.0;
    cv.polyline(&[(ax - 2.4, y - 4.0), (ax, y - 6.6), (ax + 2.4, y - 4.0)], theme::WHITE, 1.5);
    cv.polyline(&[(ax - 2.4, y + 4.0), (ax, y + 6.6), (ax + 2.4, y + 4.0)], theme::WHITE, 1.5);
}

/// Bad connection: signal bars, the last ones broken off.
pub fn glyph_glitch(cv: &Canvas, r: R) {
    let (x, y) = (r.cx() - 7.5, r.cy() + 7.0);
    for i in 0..4 {
        let h = 4.0 + 3.6 * i as f32;
        let a = if i < 2 { 1.0 } else { 0.38 };
        cv.fill_rrect(R::new(x + i as f32 * 4.4, y - h, 3.0, h), 1.0, gfx::with_a(theme::WHITE, a));
    }
    cv.line(x + 9.0, y - 12.5, x + 16.0, y - 5.5, theme::WHITE, 1.6);
    cv.line(x + 16.0, y - 12.5, x + 9.0, y - 5.5, theme::WHITE, 1.6);
}

/// The voices along the pitch slider: (semitones, name).
pub const VOICES: [(f32, &str); 6] = [(-12.0, "Великан"), (-5.0, "Мужчина"), (0.0, "Ты"), (5.0, "Женщина"), (9.0, "Ребёнок"), (12.0, "Бурундук")];

/// Name of the voice nearest to `st` semitones (the pitch slider's pictures).
pub fn voice_name(st: f32) -> &'static str {
    if st.abs() < 0.05 {
        return crate::i18n::tr("свой");
    }
    let mut best = (f32::MAX, "свой");
    for (v, name) in VOICES {
        let d = (v - st).abs();
        if d < best.0 && v != 0.0 {
            best = (d, name);
        }
    }
    crate::i18n::tr(best.1)
}

/// A horizontal slider: track, filled part from `from` (0..1) to `v`, knob.
pub fn slider(cv: &Canvas, r: R, from: f32, v: f32, hover: f32, press: f32, fill: gfx::Color) {
    let cy = r.cy();
    let (x0, x1) = (r.x + 10.0, r.right() - 10.0);
    let at = |t: f32| x0 + (x1 - x0) * t.clamp(0.0, 1.0);
    cv.fill_rrect(R::new(x0 - 2.0, cy - 2.5, x1 - x0 + 4.0, 5.0), 2.5, gfx::rgba(1.0, 1.0, 1.0, 0.12));
    let (a, b) = (at(from.min(v)), at(from.max(v)));
    if b - a > 0.5 {
        cv.fill_rrect(R::new(a - 2.0, cy - 2.5, b - a + 4.0, 5.0), 2.5, fill);
    }
    let k = at(v);
    let rad = 9.5 + 1.5 * hover - 1.0 * press;
    cv.fill_circle(k, cy + 1.0, rad + 1.0, gfx::rgba(0.0, 0.0, 0.0, 0.25));
    cv.fill_circle(k, cy, rad, theme::WHITE);
}

/// Where along a slider in `r` the x coordinate falls, 0..1.
pub fn slider_at(r: R, x: f32) -> f32 {
    let (x0, x1) = (r.x + 10.0, r.right() - 10.0);
    ((x - x0) / (x1 - x0)).clamp(0.0, 1.0)
}

// ------------------------------------------------------------ taskbar --

/// A screen with the taskbar along its bottom.
pub fn glyph_taskbar(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 9.0, y - 7.5, 18.0, 15.0), 2.4, theme::WHITE, 1.5);
    cv.fill_rrect(R::new(x - 9.0, y + 3.0, 18.0, 4.5), 1.6, theme::WHITE);
}

/// A monitor on its stand (the bare desktop).
pub fn glyph_desktop(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy() - 1.5);
    cv.stroke_rrect(R::new(x - 8.5, y - 6.0, 17.0, 12.0), 2.2, theme::WHITE, 1.5);
    cv.line(x, y + 6.0, x, y + 8.5, theme::WHITE, 1.5);
    cv.line(x - 4.0, y + 8.8, x + 4.0, y + 8.8, theme::WHITE, 1.5);
    cv.fill_circle(x + 3.0, y - 1.5, 1.8, theme::WHITE);
}

/// A window with its title bar.
pub fn glyph_window(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 8.0, y - 6.5, 16.0, 13.0), 2.2, theme::WHITE, 1.5);
    cv.line(x - 8.0, y - 2.6, x + 8.0, y - 2.6, theme::WHITE, 1.5);
}

/// A window with a cross in it (close it).
pub fn glyph_window_close(cv: &Canvas, r: R) {
    glyph_window(cv, r);
    let (x, y) = (r.cx(), r.cy() + 2.0);
    cv.line(x - 2.4, y - 2.4, x + 2.4, y + 2.4, theme::WHITE, 1.5);
    cv.line(x - 2.4, y + 2.4, x + 2.4, y - 2.4, theme::WHITE, 1.5);
}

/// A window stretched to the corners.
pub fn glyph_maximized(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 9.0, y - 7.5, 18.0, 15.0), 2.0, theme::WHITE, 1.5);
    for (sx, sy) in [(-1.0_f32, -1.0_f32), (1.0, 1.0)] {
        let (cx, cy) = (x + sx * 4.6, y + sy * 3.4);
        cv.line(x + sx * 1.0, y + sy * 0.6, cx, cy, theme::WHITE, 1.4);
        cv.line(cx, cy, cx - sx * 2.6, cy, theme::WHITE, 1.4);
        cv.line(cx, cy, cx, cy - sy * 2.6, theme::WHITE, 1.4);
    }
}

/// A magnifying glass.
pub fn glyph_search(cv: &Canvas, r: R) {
    let (x, y) = (r.cx() - 1.5, r.cy() - 1.5);
    cv.stroke_ellipse(x, y, 5.0, 5.0, theme::WHITE, 1.8);
    cv.line(x + 3.7, y + 3.7, x + 7.6, y + 7.6, theme::WHITE, 2.0);
}

/// Two windows side by side (Task View).
pub fn glyph_taskview(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 9.0, y - 5.5, 8.0, 11.0), 1.8, theme::WHITE, 1.5);
    cv.stroke_rrect(R::new(x + 1.0, y - 5.5, 8.0, 11.0), 1.8, theme::WHITE, 1.5);
}

/// A battery with a leaf of charge (battery saver).
pub fn glyph_saver(cv: &Canvas, r: R) {
    let (x, y) = (r.cx() - 1.0, r.cy());
    cv.stroke_rrect(R::new(x - 8.0, y - 5.0, 16.0, 10.0), 2.2, theme::WHITE, 1.5);
    cv.fill_rrect(R::new(x + 8.6, y - 2.2, 2.2, 4.4), 1.0, theme::WHITE);
    cv.fill_rrect(R::new(x - 5.6, y - 2.6, 5.0, 5.2), 1.0, theme::WHITE);
}

/// "Doesn't count": a circle crossed out.
pub fn glyph_ignore(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_ellipse(x, y, 7.0, 7.0, theme::WHITE, 1.7);
    cv.line(x - 4.9, y + 4.9, x + 4.9, y - 4.9, theme::WHITE, 1.7);
}

/// The taskbar's "show desktop" sliver at its right end.
pub fn glyph_peek(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 9.0, y - 3.0, 18.0, 7.0), 1.8, theme::WHITE, 1.4);
    cv.fill_rect(R::new(x + 5.4, y - 3.0, 1.6, 7.0), theme::WHITE);
    cv.polyline(&[(x + 6.2, y - 9.0), (x + 6.2, y - 5.2)], theme::WHITE, 1.4);
    cv.polyline(&[(x + 4.4, y - 7.0), (x + 6.2, y - 5.2), (x + 8.0, y - 7.0)], theme::WHITE, 1.4);
}

/// A line along the top of a bar.
pub fn glyph_line(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.line(x - 9.0, y - 3.4, x + 9.0, y - 3.4, theme::WHITE, 1.6);
    cv.push_layer(0.55, None);
    cv.fill_rrect(R::new(x - 9.0, y - 1.0, 18.0, 6.5), 1.6, theme::WHITE);
    cv.pop_layer();
}

/// Sensors: a gauge with its needle.
pub fn glyph_gauge(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy() + 2.0);
    cv.arc(x, y, 8.0, 150.0, 390.0, theme::WHITE, 1.6);
    let a = (-55.0_f32).to_radians();
    cv.line(x, y, x + a.cos() * 6.0, y + a.sin() * 6.0, theme::WHITE, 1.7);
    cv.fill_circle(x, y, 1.9, theme::WHITE);
}

/// A closed outline through `pts`, offset by (x, y).
fn outline(cv: &Canvas, x: f32, y: f32, pts: &[(f32, f32)], width: f32) {
    let mut v: Vec<(f32, f32)> = pts.iter().map(|&(a, b)| (x + a, y + b)).collect();
    v.push(v[0]);
    v.push(v[1]);
    cv.polyline(&v, theme::WHITE, width);
}

/// Memory: a stick with notches in its sides, four chips and the contacts
/// below, split by the key.
pub fn glyph_ram(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy() - 1.0);
    #[rustfmt::skip]
    outline(cv, x, y, &[
        (-10.0, -5.5), (10.0, -5.5), (10.0, -2.6), (8.9, -2.6), (8.9, -0.4), (10.0, -0.4),
        (10.0, 3.0), (-10.0, 3.0), (-10.0, -0.4), (-8.9, -0.4), (-8.9, -2.6), (-10.0, -2.6),
    ], 1.4);
    for i in 0..4 {
        cv.fill_rrect(R::new(x - 7.0 + i as f32 * 3.8, y - 3.2, 2.6, 4.2), 0.6, theme::WHITE);
    }
    for px in [-8.2, -5.9, -3.6, -1.3, 1.0, 5.6, 7.9] {
        cv.fill_rect(R::new(x + px - 0.65, y + 3.0, 1.3, 2.6), theme::WHITE);
    }
}

/// Freeing memory: a big four-point sparkle and two small ones.
pub fn glyph_purge(cv: &Canvas, r: R) {
    let star = |x: f32, y: f32, a: f32| {
        let k = a * 0.26;
        poly(cv, &[(x, y - a), (x + k, y - k), (x + a, y), (x + k, y + k), (x, y + a), (x - k, y + k), (x - a, y), (x - k, y - k)]);
    };
    let (x, y) = (r.cx(), r.cy());
    star(x - 2.2, y + 1.6, 7.4);
    star(x + 5.8, y - 5.6, 3.6);
    star(x + 6.4, y + 5.8, 2.4);
}

/// Graphics card: the bracket, the shroud with a big fan and vents, and the
/// slot contacts below.
pub fn glyph_gpu(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.polyline(&[(x - 8.6, y - 7.2), (x - 10.6, y - 7.2), (x - 10.6, y + 7.6)], theme::WHITE, 1.4);
    #[rustfmt::skip]
    outline(cv, x, y, &[
        (-8.4, -5.8), (8.6, -5.8), (10.6, -3.8), (10.6, 2.8), (7.6, 2.8), (6.6, 4.6), (-8.4, 4.6),
    ], 1.4);
    let (fx, fy, fr) = (x + 4.7, y - 1.5, 3.8);
    cv.arc(fx, fy, fr, 0.0, 360.0, theme::WHITE, 1.2);
    for k in 0..4 {
        let a = k as f32 * 90.0 + 20.0;
        let p = |d: f32, rad: f32| {
            let t = (a + d).to_radians();
            (fx + t.cos() * rad, fy + t.sin() * rad)
        };
        cv.polyline(&[p(0.0, 0.8), p(30.0, 1.9), p(70.0, 2.8)], theme::WHITE, 1.1);
    }
    cv.fill_circle(fx, fy, 1.1, theme::WHITE);
    for i in 0..3 {
        cv.fill_rrect(R::new(x - 6.4, y - 3.8 + i as f32 * 2.3, 5.0, 1.2), 0.6, theme::WHITE);
    }
    cv.fill_rect(R::new(x - 6.2, y + 4.6, 5.0, 1.8), theme::WHITE);
    cv.fill_rect(R::new(x - 0.2, y + 4.6, 3.6, 1.8), theme::WHITE);
}

/// Disk: a drive with its light.
pub fn glyph_disk(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 8.5, y - 6.0, 17.0, 12.0), 2.4, theme::WHITE, 1.4);
    cv.line(x - 8.0, y + 1.0, x + 8.0, y + 1.0, theme::WHITE, 1.2);
    cv.fill_circle(x + 4.6, y + 3.6, 1.2, theme::WHITE);
    cv.line(x - 5.0, y + 3.6, x + 0.5, y + 3.6, theme::WHITE, 1.2);
}

/// Network: an arrow down and an arrow up.
pub fn glyph_net(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.line(x - 3.5, y - 7.0, x - 3.5, y + 5.0, theme::WHITE, 1.6);
    poly(cv, &[(x - 3.5, y + 8.0), (x - 7.2, y + 3.6), (x + 0.2, y + 3.6)]);
    cv.line(x + 3.5, y + 7.0, x + 3.5, y - 5.0, theme::WHITE, 1.6);
    poly(cv, &[(x + 3.5, y - 8.0), (x - 0.2, y - 3.6), (x + 7.2, y - 3.6)]);
}

/// Temperature: a thermometer, `level` 0..1 how far it's filled.
pub fn glyph_thermo(cv: &Canvas, r: R, level: f32) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 2.6, y - 8.6, 5.2, 12.0), 2.6, theme::WHITE, 1.4);
    cv.fill_circle(x, y + 5.0, 3.9, theme::WHITE);
    let top = y + 2.0 - 8.0 * level.clamp(0.15, 1.0);
    cv.fill_rrect(R::new(x - 1.0, top, 2.0, y + 4.0 - top), 1.0, theme::WHITE);
}

/// A small meter at the right of a row (where a battery would be): 0..1.
pub fn meter(cv: &Canvas, x: f32, cy: f32, level: f32, c: gfx::Color) {
    let body = R::new(x, cy - 3.0, 25.0, 6.0);
    cv.fill_rrect(body, 3.0, rgba(1.0, 1.0, 1.0, 0.12));
    let w = body.w * level.clamp(0.0, 1.0);
    if w > 0.5 {
        cv.fill_rrect(R::new(body.x, body.y, w.max(6.0), body.h), 3.0, c);
    }
}
