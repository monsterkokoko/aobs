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
    cv.text("Скрывать на демонстрации", R::new(tx, r.y + 13.0, tw, 22.0), 14.5, Weight::Semibold, theme::TEXT, Align::Left);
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

/// Speaker with two sound waves.
pub fn glyph_speaker(cv: &Canvas, r: R) {
    let (x, y) = (r.cx() - 2.5, r.cy());
    poly(cv, &[(x - 6.0, y - 2.6), (x - 3.0, y - 2.6), (x + 1.2, y - 6.6), (x + 1.2, y + 6.6), (x - 3.0, y + 2.6), (x - 6.0, y + 2.6)]);
    cv.arc(x + 2.0, y, 3.6, -50.0, 50.0, theme::WHITE, 1.5);
    cv.arc(x + 2.0, y, 7.0, -50.0, 50.0, theme::WHITE, 1.5);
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

/// Russian plural: 1 окно, 2 окна, 5 окон.
pub fn plural<'a>(n: usize, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let (m10, m100) = (n % 10, n % 100);
    if m10 == 1 && m100 != 11 {
        one
    } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
        few
    } else {
        many
    }
}
