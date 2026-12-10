//! The notch: a Dynamic-Island style pill hanging from the top edge of each
//! hidden window. At rest it is a small dark tab with the aobs eye peeking
//! out of the top edge; hover and it springs open:
//! "Скрыто на демонстрации · App" and an eye button that shows this one window
//! on the stream (and hides it again). Never visible to capture itself.

use std::time::{Duration, Instant};

use crate::i18n::tr;
use crate::ui::anim::{lerp, ramp, Anim};
use crate::ui::gfx::{self, rgba, theme, Align, Canvas, Gfx, Weight, R};
use crate::ui::interact::Interact;
use crate::ui::window::{self, Ev, Spec, UiWindow};
use crate::ui::{NotchInfo, TickResult, UiAction};
use crate::win::{self, Hwnd};

/// Window size, logical px (room for the open island + its shadow).
const NW: f32 = 420.0;
const NH: f32 = 84.0;

const REST_W: f32 = 58.0;
const REST_H: f32 = 20.0;
/// The eye in the resting tab.
pub const REST_EYE: f32 = 23.0;
/// Compact style (config `notch: "compact"`): the original faint sliver.
const SLIM_W: f32 = 66.0;
const SLIM_H: f32 = 5.0;
const OPEN_W: f32 = 340.0;
const OPEN_H: f32 = 50.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Hit {
    Island,
    /// Switch between the eye tab and the slim sliver.
    Size,
}

/// Resting size for compactness `c` (0 = eye tab, 1 = sliver).
pub fn rest_size(c: f32, revealed: bool) -> (f32, f32) {
    let w = lerp(REST_W, SLIM_W, c) + if revealed { lerp(8.0, 18.0, c) } else { 0.0 };
    let h = lerp(REST_H, SLIM_H, c) + if revealed { 1.5 * c } else { 0.0 };
    (w, h)
}

pub struct Notch {
    win: UiWindow,
    ix: Interact<Hit>,
    w: Anim,
    h: Anim,
    content: Anim,
    appear: Anim,
    rev: Anim,
    expanded: bool,
    leave_at: Option<Instant>,
    enter_at: Option<Instant>,
    /// What we asked for, until the app confirms it.
    pending: Option<bool>,
    /// 0 = eye tab, 1 = slim sliver (animated).
    compact: Anim,
    pending_compact: Option<bool>,
    dirty: bool,
}

fn rect_for(info: &NotchInfo) -> win::Rect {
    let s = info.scale;
    let (w, h) = ((NW * s) as i32, (NH * s) as i32);
    let b = info.bounds;
    win::Rect { x: b.x + b.w / 2 - w / 2, y: b.y, w, h }
}

impl Notch {
    pub fn new(g: &Gfx, info: &NotchInfo) -> Option<Self> {
        let mut win = UiWindow::new(
            g,
            &Spec {
                title: "aobs notch",
                rect: rect_for(info),
                topmost: false,
                no_activate: true,
                app_window: false,
                exclude_from_capture: true,
            },
            info.scale,
        )?;
        win.set_click_through(true);
        let rv = if info.revealed { 1.0 } else { 0.0 };
        let c = if info.compact { 1.0 } else { 0.0 };
        let (w0, h0) = rest_size(c, info.revealed);
        Some(Self {
            win,
            ix: Interact::default(),
            w: Anim::new(w0, 0.46, 0.72),
            h: Anim::new(h0, 0.42, 0.78),
            compact: Anim::new(c, 0.42, 0.85),
            pending_compact: None,
            content: Anim::new(0.0, 0.28, 1.0),
            appear: Anim::new(0.0, 0.35, 1.0),
            rev: Anim::new(rv, 0.4, 0.85),
            expanded: false,
            leave_at: None,
            enter_at: None,
            pending: None,
            dirty: true,
        })
    }

    pub fn hwnd(&self) -> Hwnd {
        self.win.hwnd
    }

    /// Widest the island may get inside this target.
    fn open_w(&self, info: &NotchInfo) -> f32 {
        let target_w = info.bounds.w as f32 / info.scale;
        OPEN_W.min(target_w - 24.0).max(180.0)
    }

    /// The island's current rect in window coordinates.
    fn island(&self) -> R {
        let (w, h) = (self.w.v.max(1.0), self.h.v.max(1.0));
        R::new(NW * 0.5 - w * 0.5, 0.0, w, h)
    }

    fn hover_zone(&self) -> R {
        if self.expanded {
            let i = self.island();
            R::new(i.x - 16.0, 0.0, i.w + 32.0, i.h + 14.0)
        } else {
            R::new(NW * 0.5 - 100.0, 0.0, 200.0, lerp(REST_H + 12.0, 24.0, self.compact.c01()))
        }
    }

    /// Keep the notch directly above our top overlay for this target.
    fn restack(&self, info: &NotchInfo) {
        let me = self.win.hwnd;
        let top = win::is_topmost(info.above);
        if win::is_topmost(me) != top {
            win::set_topmost(me, top);
        }
        if win::window_above(info.above) == Some(me) {
            return;
        }
        match win::window_above(info.above) {
            Some(a) if win::is_topmost(a) == top => win::place_below(me, a),
            _ => win::place_top(me, top),
        }
    }

    pub fn tick(&mut self, g: &Gfx, dt: f32, info: &NotchInfo) -> TickResult {
        let mut r = TickResult::default();
        let now = Instant::now();

        // Follow the target.
        let rc = rect_for(info);
        if rc != self.win.rect || info.scale != self.win.scale {
            self.win.place(g, rc, info.scale);
            self.dirty = true;
        }

        // Show only over a covered, on-screen window.
        if info.visible {
            if !self.win.is_visible() {
                self.win.show(false);
                self.dirty = true;
            }
            self.appear.set(1.0);
            self.restack(info);
        } else {
            self.appear.set(0.0);
            self.expanded = false;
        }

        if self.pending == Some(info.revealed) {
            self.pending = None;
        }
        let revealed = self.pending.unwrap_or(info.revealed);
        self.rev.set_bool(revealed);
        if self.pending_compact == Some(info.compact) {
            self.pending_compact = None;
        }
        let compact = self.pending_compact.unwrap_or(info.compact);
        self.compact.set_bool(compact);

        // Hover: poll the cursor (we are click-through most of the time and
        // get no mouse messages then).
        let (cx, cy) = window::cursor();
        let local = self.win.cursor_local();
        let under = win::root_at(cx, cy);
        let ours = under == self.win.hwnd || under == info.target;
        let in_zone = info.visible && ours && self.hover_zone().contains(local);
        if in_zone {
            self.leave_at = None;
            if !self.expanded {
                let t = *self.enter_at.get_or_insert(now);
                if now - t >= Duration::from_millis(40) {
                    self.expanded = true;
                }
            }
        } else {
            self.enter_at = None;
            if self.expanded {
                let t = *self.leave_at.get_or_insert(now);
                if now - t >= Duration::from_millis(320) && self.ix.press.is_none() {
                    self.expanded = false;
                    self.leave_at = None;
                }
            }
        }
        let ow = self.open_w(info);
        let (rw, rh) = rest_size(if compact { 1.0 } else { 0.0 }, revealed);
        self.w.set(if self.expanded { ow } else { rw });
        self.h.set(if self.expanded { OPEN_H } else { rh });
        self.content.set_bool(self.expanded);

        // Clicks only on the island itself; everything else falls through.
        let on_island = self.expanded && ours && self.island().contains(local);
        self.win.set_click_through(!on_island);
        self.win.set_hand_cursor(on_island);

        for ev in self.win.events() {
            match ev {
                Ev::Move(x, y) => self.ix.on_move(x, y),
                Ev::Leave => self.ix.on_leave(),
                Ev::Down(x, y) => {
                    self.ix.on_down(x, y);
                }
                Ev::Up(x, y) => match self.ix.on_up(x, y) {
                    Some(Hit::Island) => {
                        let on = !revealed;
                        self.pending = Some(on);
                        self.rev.set_bool(on);
                        r.actions.push(UiAction::Reveal { target: info.target, on });
                    }
                    Some(Hit::Size) => {
                        let on = !compact;
                        self.pending_compact = Some(on);
                        self.compact.set_bool(on);
                        r.actions.push(UiAction::SetNotch(if on { "compact" } else { "eye" }.into()));
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        if !on_island && self.ix.mouse.is_some() {
            self.ix.on_leave();
        }

        let mut moving = false;
        moving |= self.w.step(dt);
        moving |= self.h.step(dt);
        moving |= self.content.step(dt);
        moving |= self.appear.step(dt);
        moving |= self.rev.step(dt);
        moving |= self.compact.step(dt);
        moving |= self.ix.step(dt);
        if (moving || self.dirty) && self.win.is_visible() {
            self.paint(g, info);
            self.dirty = false;
        }
        if !info.visible && self.appear.v <= 0.01 && self.win.is_visible() {
            self.win.hide();
        }
        // Poll faster while the cursor is near.
        // (Performance mode: the usual ~30 Hz hover poll is enough.)
        r.animating = moving || (!crate::config::perf() && (in_zone || self.expanded));
        r
    }

    fn paint(&mut self, g: &Gfx, info: &NotchInfo) {
        let isl = self.island();
        let cmp = self.compact.c01();
        let open = ramp(self.h.v, lerp(REST_H, SLIM_H, cmp) + 4.0, OPEN_H);
        let content = self.content.c01() * ramp(open, 0.45, 1.0);
        let appear = self.appear.c01();
        let rev = self.rev.c01();
        let hv = self.ix.hover_v(Hit::Island);
        let ps = self.ix.press_v(Hit::Island).max(0.0);
        let size_hv = self.ix.hover_v(Hit::Size);
        let size_ps = self.ix.press_v(Hit::Size).max(0.0);
        let size_target_compact = self.compact.to < 0.5;
        let app = info.app.clone();
        let ix = &mut self.ix;

        self.win.draw(g, |cv: &Canvas| {
            cv.push_layer(appear, None);
            let s = 1.0 - 0.025 * ps;
            cv.push_transform(gfx::scale_around(s, isl.cx(), 0.0, 0.0, 0.0));

            // Shadow only once it has some body.
            if open > 0.05 {
                cv.push_layer(open, None);
                cv.shadow(R::new(isl.x + 6.0, isl.y - 10.0, isl.w - 12.0, isl.h + 6.0), isl.h * 0.5, 14.0, 4.0, 0.5);
                cv.pop_layer();
            }

            let geom = notch_path(cv, isl);
            if let Some(geom) = geom.as_ref() {
            // At rest: a dark tab with a hairline (eye style), or a faint
            // graphite sliver (compact); accent-tinted when the window is
            // shown on the stream. Open: Dynamic-Island black.
            let rest_c = gfx::mix(rgba(0.045, 0.045, 0.055, 0.94), rgba(0.08, 0.08, 0.1, 0.42), cmp);
            let base = gfx::mix(rest_c, rgba(0.035, 0.035, 0.045, 0.985), open);
            cv.fill_path(geom, base);
            let accent_rest = rev * (1.0 - open);
            if accent_rest > 0.01 {
                cv.fill_path_accent(geom, 0.95 * accent_rest);
            }
            let line = lerp(0.13 * (1.0 - cmp), 0.07, open);
            if line > 0.005 {
                cv.stroke_path(geom, rgba(1.0, 1.0, 1.0, line), 1.0);
            }
            if open > 0.01 {
                cv.fill_path(geom, rgba(1.0, 1.0, 1.0, 0.035 * hv * open));
            }
            }

            // Resting tab: the eye, half shut while hidden, open (white on the
            // accent) while the window is shown. Fades as the island opens.
            let tab = (1.0 - ramp(open, 0.0, 0.35)) * appear * (1.0 - ramp(cmp, 0.0, 0.6));
            if tab > 0.01 {
                let (ex, ey) = (isl.cx(), isl.cy() + 0.5);
                cv.eye(ex, ey, REST_EYE, 0.55, None, tab * (1.0 - rev));
                cv.eye(ex, ey, REST_EYE, 1.0, Some([1.0, 1.0, 1.0]), tab * rev);
            }

            if content > 0.01 {
                cv.push_layer(content, Some((isl, isl.h * 0.5)));
                let cy = isl.cy() + 1.0;
                let slide = (1.0 - content) * -6.0;

                // Status glyph: closed gradient eye, or a live "on air" dot.
                let gx = isl.x + 26.0;
                cv.eye(gx, cy + slide, 24.0, 0.0, None, 1.0 - rev);
                if rev > 0.01 {
                    cv.fill_circle_accent(gx, cy + slide, 5.5 * rev, rev);
                }

                let tx = isl.x + 46.0;
                let bw = 34.0;
                let sw = 28.0;
                let tw = isl.right() - bw - 14.0 - sw - 6.0 - 8.0 - tx;
                let (t1, mut t2) = if rev > 0.5 {
                    (tr("Видно на демонстрации"), tf!("{} · зрители видят окно", app))
                } else {
                    (tr("Скрыто на демонстрации"), tf!("{} · видите только вы", app))
                };
                if size_hv > 0.5 {
                    t2 = if size_target_compact { tr("Сделать челку тонкой полоской") } else { tr("Вернуть челку с глазиком") }.into();
                }
                cv.text(t1, R::new(tx, cy - 17.0 + slide, tw, 18.0), 13.5, Weight::Semibold, theme::TEXT, Align::Left);
                cv.text(&t2, R::new(tx, cy + 1.0 + slide, tw, 16.0), 11.5, Weight::Regular, theme::TEXT2, Align::Left);

                // Eye button: open eye = "show it", closed = "hide again".
                let bx = isl.right() - 14.0 - bw * 0.5;
                let br = bw * 0.5;
                cv.fill_circle(bx, cy, br, rgba(1.0, 1.0, 1.0, 0.11 + 0.08 * hv));
                cv.fill_circle_accent(bx, cy, br, rev);
                cv.eye(bx, cy + 0.5, 22.0, 1.0 - rev, Some([1.0, 1.0, 1.0]), 1.0);

                // Size button: a tiny picture of the notch it switches to.
                let sx = bx - br - 6.0 - sw * 0.5;
                let sr = sw * 0.5;
                cv.push_transform(gfx::scale_around(1.0 - 0.08 * size_ps, sx, cy, 0.0, 0.0));
                cv.fill_circle(sx, cy, sr, rgba(1.0, 1.0, 1.0, 0.07 + 0.09 * size_hv));
                let gc = gfx::mix(theme::TEXT2, theme::TEXT, size_hv);
                let top = cy - 5.5;
                cv.line(sx - 8.0, top, sx + 8.0, top, gc, 1.4);
                if size_target_compact {
                    cv.fill_rrect(R::new(sx - 5.5, top, 11.0, 3.0), 1.5, gc);
                } else {
                    cv.fill_rrect(R::new(sx - 6.0, top, 12.0, 9.0), 4.0, gc);
                    cv.fill_circle(sx, top + 4.5, 1.8, rgba(0.035, 0.035, 0.045, 1.0));
                }
                cv.pop_transform();
                cv.pop_layer();
                if open > 0.6 {
                    ix.hit(isl, Hit::Island);
                    ix.hit(R::new(sx - sr - 3.0, cy - sr - 3.0, sw + 6.0, sw + 6.0), Hit::Size);
                }
            } else if open > 0.6 {
                ix.hit(isl, Hit::Island);
            }
            cv.pop_transform();
            cv.pop_layer();
        });
        self.ix.end_frame();
    }
}

impl Notch {
    /// Debug (`--render-settings`): paint the notch at rest or open into a PNG.
    pub fn debug_snapshot(&mut self, g: &Gfx, info: &NotchInfo, open: bool, path: std::path::PathBuf) {
        let set = |a: &mut Anim, v: f32| *a = Anim::new(v, 0.3, 1.0);
        let c = if info.compact { 1.0 } else { 0.0 };
        let (rest_w, rest_h) = rest_size(c, info.revealed);
        let open_w = self.open_w(info);
        set(&mut self.compact, c);
        set(&mut self.w, if open { open_w } else { rest_w });
        set(&mut self.h, if open { OPEN_H } else { rest_h });
        set(&mut self.content, if open { 1.0 } else { 0.0 });
        set(&mut self.appear, 1.0);
        set(&mut self.rev, if info.revealed { 1.0 } else { 0.0 });
        self.win.snapshot = Some(path);
        self.paint(g, info);
    }
}

/// Island hanging from the top edge, with soft inverse "shoulders" where it
/// meets the edge (like a MacBook notch) and a fully rounded bottom.
pub fn notch_path(cv: &Canvas, r: R) -> Option<windows::Win32::Graphics::Direct2D::ID2D1PathGeometry> {
    use windows::Win32::Graphics::Direct2D::Common::*;
    use windows::Win32::Graphics::Direct2D::*;
    let p = |x: f32, y: f32| D2D_POINT_2F { x, y };
    let h = r.h;
    let rad = (h * 0.5).min(r.w * 0.5).min(lerp(h * 0.5, 22.0, ramp(h, 10.0, OPEN_H)));
    let sh = (h * 0.55).min(9.0); // shoulder
    let (x0, x1) = (r.x, r.right());
    cv.path(|s| unsafe {
        s.BeginFigure(p(x0 - sh, 0.0), D2D1_FIGURE_BEGIN_FILLED);
        s.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: p(x0, 0.0), point2: p(x0, sh) });
        s.AddLine(p(x0, h - rad));
        s.AddArc(&D2D1_ARC_SEGMENT {
            point: p(x0 + rad, h),
            size: D2D_SIZE_F { width: rad, height: rad },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        s.AddLine(p(x1 - rad, h));
        s.AddArc(&D2D1_ARC_SEGMENT {
            point: p(x1, h - rad),
            size: D2D_SIZE_F { width: rad, height: rad },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        s.AddLine(p(x1, sh));
        s.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: p(x1, 0.0), point2: p(x1 + sh, 0.0) });
        s.EndFigure(D2D1_FIGURE_END_CLOSED);
    })
}
