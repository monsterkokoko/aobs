//! Claude's spark as Claude Desktop animates it while Claude works: the
//! app's own frame strips (`assets/claude-spark.json`: per state, SVG path
//! data of a 100 × 100·frames strip, the frame count and ms per frame),
//! drawn here as Direct2D geometry in any colour.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::ui::gfx::{self, Canvas, Color, R};

static DATA: &str = include_str!("../assets/claude-spark.json");

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    /// End point, radii, x-axis rotation (degrees), large arc, sweep.
    Arc(f32, f32, f32, f32, f32, bool, bool),
    Close,
}

pub struct State {
    /// Each frame's outline, in its own 0..100 cell.
    frames: Vec<Vec<Seg>>,
    /// Ms per frame.
    pub speed: f32,
}

fn states() -> &'static HashMap<String, State> {
    static S: OnceLock<HashMap<String, State>> = OnceLock::new();
    S.get_or_init(|| {
        let v: serde_json::Value = serde_json::from_str(DATA).unwrap_or_default();
        let mut out = HashMap::new();
        let Some(obj) = v.as_object() else { return out };
        for (name, s) in obj {
            // That one is drawn with clip paths and masks: not here.
            if name == "orbiting" {
                continue;
            }
            let n = s["frames"].as_u64().unwrap_or(1).max(1) as usize;
            let mut frames = vec![Vec::new(); n];
            for d in s["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str()) {
                for sub in subpaths(&parse(d)) {
                    // A subpath belongs to the cell its start lies in.
                    let Some(Seg::Move(_, y)) = sub.first() else { continue };
                    let k = (y / 100.0).floor().max(0.0) as usize;
                    if k < n {
                        let dy = -100.0 * k as f32;
                        frames[k].extend(sub.iter().map(|s| shift(*s, dy)));
                    }
                }
            }
            out.insert(name.clone(), State { frames, speed: s["speed"].as_f64().unwrap_or(90.0) as f32 });
        }
        out
    })
}

fn shift(s: Seg, dy: f32) -> Seg {
    match s {
        Seg::Move(x, y) => Seg::Move(x, y + dy),
        Seg::Line(x, y) => Seg::Line(x, y + dy),
        Seg::Cubic(a, b, c, d, e, f) => Seg::Cubic(a, b + dy, c, d + dy, e, f + dy),
        Seg::Arc(x, y, rx, ry, r, l, sw) => Seg::Arc(x, y + dy, rx, ry, r, l, sw),
        Seg::Close => Seg::Close,
    }
}

fn subpaths(segs: &[Seg]) -> Vec<Vec<Seg>> {
    let mut out: Vec<Vec<Seg>> = Vec::new();
    for s in segs {
        if matches!(s, Seg::Move(..)) || out.is_empty() {
            out.push(Vec::new());
        }
        out.last_mut().unwrap().push(*s);
    }
    out
}

/// SVG path data → absolute segments (M L H V C S Q T A Z, both cases;
/// quadratics become cubics).
pub(crate) fn parse(d: &str) -> Vec<Seg> {
    let b = d.as_bytes();
    let mut i = 0;
    let skip = |i: &mut usize| {
        while *i < b.len() && (b[*i] == b' ' || b[*i] == b',' || b[*i] == b'\n' || b[*i] == b'\t' || b[*i] == b'\r') {
            *i += 1;
        }
    };
    let num = |i: &mut usize| -> Option<f32> {
        skip(i);
        let s = *i;
        if *i < b.len() && (b[*i] == b'-' || b[*i] == b'+') {
            *i += 1;
        }
        let mut dot = false;
        let mut digits = false;
        while *i < b.len() {
            let c = b[*i];
            if c.is_ascii_digit() {
                digits = true;
            } else if c == b'.' && !dot {
                dot = true;
            } else {
                break;
            }
            *i += 1;
        }
        if *i < b.len() && (b[*i] == b'e' || b[*i] == b'E') && digits {
            let save = *i;
            *i += 1;
            if *i < b.len() && (b[*i] == b'-' || b[*i] == b'+') {
                *i += 1;
            }
            if *i < b.len() && b[*i].is_ascii_digit() {
                while *i < b.len() && b[*i].is_ascii_digit() {
                    *i += 1;
                }
            } else {
                *i = save;
            }
        }
        if !digits {
            *i = s;
            return None;
        }
        std::str::from_utf8(&b[s..*i]).ok()?.parse().ok()
    };
    let flag = |i: &mut usize| -> Option<bool> {
        skip(i);
        let c = *b.get(*i)?;
        if c == b'0' || c == b'1' {
            *i += 1;
            Some(c == b'1')
        } else {
            None
        }
    };
    let mut out = Vec::new();
    let (mut x, mut y) = (0.0f32, 0.0f32);
    let (mut sx, mut sy) = (0.0f32, 0.0f32);
    // The last control point (for S / T reflection).
    let mut last_c: Option<(f32, f32)> = None;
    let mut last_q: Option<(f32, f32)> = None;
    let mut cmd = b'M';
    loop {
        skip(&mut i);
        if i >= b.len() {
            break;
        }
        if b[i].is_ascii_alphabetic() {
            cmd = b[i];
            i += 1;
            if cmd == b'z' || cmd == b'Z' {
                out.push(Seg::Close);
                x = sx;
                y = sy;
                last_c = None;
                last_q = None;
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        let before = i;
        match cmd.to_ascii_uppercase() {
            b'M' => {
                let (Some(a), Some(c)) = (num(&mut i), num(&mut i)) else { break };
                x = ox + a;
                y = oy + c;
                sx = x;
                sy = y;
                out.push(Seg::Move(x, y));
                // Further pairs are lines.
                cmd = if rel { b'l' } else { b'L' };
                last_c = None;
                last_q = None;
            }
            b'L' => {
                let (Some(a), Some(c)) = (num(&mut i), num(&mut i)) else { break };
                x = ox + a;
                y = oy + c;
                out.push(Seg::Line(x, y));
                last_c = None;
                last_q = None;
            }
            b'H' => {
                let Some(a) = num(&mut i) else { break };
                x = if rel { x + a } else { a };
                out.push(Seg::Line(x, y));
                last_c = None;
                last_q = None;
            }
            b'V' => {
                let Some(a) = num(&mut i) else { break };
                y = if rel { y + a } else { a };
                out.push(Seg::Line(x, y));
                last_c = None;
                last_q = None;
            }
            b'C' | b'S' => {
                let (c1x, c1y) = if cmd.to_ascii_uppercase() == b'C' {
                    let (Some(a), Some(c)) = (num(&mut i), num(&mut i)) else { break };
                    (ox + a, oy + c)
                } else {
                    last_c.map_or((x, y), |(px, py)| (2.0 * x - px, 2.0 * y - py))
                };
                let (Some(a), Some(c), Some(e), Some(f)) = (num(&mut i), num(&mut i), num(&mut i), num(&mut i)) else { break };
                let (c2x, c2y, ex, ey) = (ox + a, oy + c, ox + e, oy + f);
                out.push(Seg::Cubic(c1x, c1y, c2x, c2y, ex, ey));
                last_c = Some((c2x, c2y));
                last_q = None;
                x = ex;
                y = ey;
            }
            b'Q' | b'T' => {
                let (qx, qy) = if cmd.to_ascii_uppercase() == b'Q' {
                    let (Some(a), Some(c)) = (num(&mut i), num(&mut i)) else { break };
                    (ox + a, oy + c)
                } else {
                    last_q.map_or((x, y), |(px, py)| (2.0 * x - px, 2.0 * y - py))
                };
                let (Some(a), Some(c)) = (num(&mut i), num(&mut i)) else { break };
                let (ex, ey) = (ox + a, oy + c);
                let k = 2.0 / 3.0;
                out.push(Seg::Cubic(x + k * (qx - x), y + k * (qy - y), ex + k * (qx - ex), ey + k * (qy - ey), ex, ey));
                last_q = Some((qx, qy));
                last_c = None;
                x = ex;
                y = ey;
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(rot)) = (num(&mut i), num(&mut i), num(&mut i)) else { break };
                let (Some(large), Some(sweep)) = (flag(&mut i), flag(&mut i)) else { break };
                let (Some(a), Some(c)) = (num(&mut i), num(&mut i)) else { break };
                x = ox + a;
                y = oy + c;
                out.push(Seg::Arc(x, y, rx.abs(), ry.abs(), rot, large, sweep));
                last_c = None;
                last_q = None;
            }
            _ => break,
        }
        if i == before {
            break; // nothing read: malformed
        }
    }
    out
}

/// Which frame shows `secs` into the loop.
pub fn frame_at(state: &str, secs: f32) -> usize {
    let Some(s) = states().get(state) else { return 0 };
    let n = s.frames.len().max(1);
    ((secs * 1000.0 / s.speed.max(1.0)) as usize) % n
}

/// How many frames the state has (0 if unknown).
#[cfg(test)]
fn frames(state: &str) -> usize {
    states().get(state).map_or(0, |s| s.frames.len())
}

/// Draw `frame` of `state` filling `r`, in `c`.
pub fn draw(cv: &Canvas, state: &str, frame: usize, r: R, c: Color) {
    let Some(s) = states().get(state) else { return };
    let Some(segs) = s.frames.get(frame % s.frames.len().max(1)) else { return };
    if segs.is_empty() {
        return;
    }
    if let Some(g) = geometry(cv, segs, r.x, r.y, r.w / 100.0) {
        cv.fill_path(&g, c);
    }
}

/// Parsed segments as a Direct2D path, each point mapped to
/// `(x0 + x·k, y0 + y·k)` (non-zero fill).
fn geometry(cv: &Canvas, segs: &[Seg], x0: f32, y0: f32, k: f32) -> Option<windows::Win32::Graphics::Direct2D::ID2D1PathGeometry> {
    geometry_map(cv, segs, false, k, |x, y| (x0 + x * k, y0 + y * k))
}

/// Parsed segments as a Direct2D path, every point (control points too)
/// put through `map`; arc radii scale by `k`. `evenodd` picks the fill rule.
pub(crate) fn geometry_map(cv: &Canvas, segs: &[Seg], evenodd: bool, k: f32, map: impl Fn(f32, f32) -> (f32, f32)) -> Option<windows::Win32::Graphics::Direct2D::ID2D1PathGeometry> {
    use windows::Win32::Graphics::Direct2D::Common::*;
    use windows::Win32::Graphics::Direct2D::*;
    let p = |x: f32, y: f32| {
        let (x, y) = map(x, y);
        D2D_POINT_2F { x, y }
    };
    cv.path(|sink| unsafe {
        sink.SetFillMode(if evenodd { D2D1_FILL_MODE_ALTERNATE } else { D2D1_FILL_MODE_WINDING });
        let mut open = false;
        for sg in segs {
            match *sg {
                Seg::Move(x, y) => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                    sink.BeginFigure(p(x, y), D2D1_FIGURE_BEGIN_FILLED);
                    open = true;
                }
                Seg::Line(x, y) if open => sink.AddLine(p(x, y)),
                Seg::Cubic(a, b2, c2, d, e, f) if open => sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p(a, b2), point2: p(c2, d), point3: p(e, f) }),
                Seg::Arc(x, y, rx, ry, rot, large, sweep) if open => sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: p(x, y),
                    size: D2D_SIZE_F { width: rx * k, height: ry * k },
                    rotationAngle: rot,
                    sweepDirection: if sweep { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
                    arcSize: if large { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                }),
                Seg::Close if open => {
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    open = false;
                }
                _ => {}
            }
        }
        if open {
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
    })
}

/// Debug (`--render-agents`): every frame of every state, in rows.
pub fn debug_sheet(cv: &Canvas, x: f32, y: f32, cell: f32, c: Color) {
    let mut names: Vec<&String> = states().keys().collect();
    names.sort();
    for (row, n) in names.iter().enumerate() {
        let st = &states()[n.as_str()];
        cv.text(n, R::new(x, y + row as f32 * (cell + 6.0), 70.0, cell), 11.0, gfx::Weight::Regular, gfx::theme::TEXT2, gfx::Align::Left);
        for k in 0..st.frames.len() {
            let r = R::new(x + 72.0 + k as f32 * (cell + 4.0), y + row as f32 * (cell + 6.0), cell, cell);
            cv.fill_rect(r, gfx::rgba(1.0, 1.0, 1.0, 0.04));
            draw(cv, n, k, r, c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_compact_numbers() {
        let s = parse("M.6 1.5l-1.4-2 .5.3h2v-1c1 2 3 4 5 6a2 2 0 011 1z");
        assert_eq!(s[0], Seg::Move(0.6, 1.5));
        let near = |s: Seg, x: f32, y: f32| matches!(s, Seg::Line(a, b) if (a - x).abs() < 1e-4 && (b - y).abs() < 1e-4);
        assert!(near(s[1], -0.8, -0.5));
        assert!(near(s[2], -0.3, -0.2));
        assert!(matches!(s[6], Seg::Arc(_, _, rx, _, _, false, true) if rx == 2.0));
        assert_eq!(*s.last().unwrap(), Seg::Close);
    }

    #[test]
    fn states_load() {
        assert_eq!(frames("thinking"), 9);
        assert_eq!(frames("writing"), 8);
        assert!(states()["thinking"].frames.iter().all(|f| !f.is_empty()));
    }
}
