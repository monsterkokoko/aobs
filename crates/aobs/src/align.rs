//! Ruler alignment: a ruler in real millimetres along every edge of every
//! monitor, numbered in one space shared by all of them. Where two monitors
//! meet, the marks on both sides line up only when aobs knows where the
//! monitors really stand. Grab a screen and slide it until they do (arrow
//! keys for the last half millimetre). A level line follows the cursor
//! across every screen at the same real height (and a plumb line at the same
//! real x), so the result can be checked by eye.
//!
//! One topmost window per monitor, never seen by screen capture.

use std::path::{Path, PathBuf};

use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};

use crate::i18n::tr;
use crate::monitors::Placed;
use crate::ui::anim::{lerp, Anim};
use crate::ui::gfx::{self, rgba, theme, Align as TA, Canvas, Gfx, Weight, R};
use crate::ui::interact::Interact;
use crate::ui::window::{self, Ev, Spec, UiWindow};
use crate::ui::{MonitorRow, TickResult, UiAction, UiState};

/// Ruler band width, DIP.
const BAND: f32 = 46.0;
const CARD_W: f32 = 404.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Hit {
    /// The card itself: no dragging from it.
    Card,
    Done,
    Cancel,
    Reset,
}

struct Screen {
    win: UiWindow,
    mon: MonitorRow,
    ix: Interact<Hit>,
}

struct Drag {
    screen: usize,
    from: (i32, i32),
    start: [f32; 2],
}

pub struct Align {
    screens: Vec<Screen>,
    /// Working positions (x, y mm), same order as `screens`.
    pos: Vec<[f32; 2]>,
    drag: Option<Drag>,
    show: Anim,
    closing: bool,
    /// Cursor last painted for (the level line follows it).
    painted_at: Option<(i32, i32)>,
    dirty: bool,
}

impl Align {
    pub fn open(g: &Gfx, state: &UiState) -> Option<Self> {
        if state.monitors.is_empty() {
            return None;
        }
        let mut screens = Vec::new();
        for m in &state.monitors {
            let scale = window::monitor_at(m.rect.x + m.rect.w / 2, m.rect.y + m.rect.h / 2).scale;
            let spec = Spec {
                title: tr("aobs — линейки"),
                rect: m.rect,
                topmost: true,
                no_activate: false,
                app_window: false,
                exclude_from_capture: true,
            };
            screens.push(Screen { win: UiWindow::new(g, &spec, scale)?, mon: m.clone(), ix: Interact::default() });
        }
        let mut a = Self {
            pos: state.monitors.iter().map(|m| [m.mm[0], m.mm[1]]).collect(),
            screens,
            drag: None,
            show: Anim::new(0.0, 0.26, 1.0),
            closing: false,
            painted_at: None,
            dirty: true,
        };
        a.show.set(1.0);
        a.paint(g);
        // The one under the cursor last, with focus (Esc, Enter, arrows).
        let (cx, cy) = window::cursor();
        let here = a.screen_at(cx, cy).unwrap_or(0);
        for (i, s) in a.screens.iter_mut().enumerate() {
            if i != here {
                s.win.show(false);
            }
        }
        a.screens[here].win.show(true);
        Some(a)
    }

    pub fn hwnds(&self) -> Vec<crate::win::Hwnd> {
        self.screens.iter().map(|s| s.win.hwnd).collect()
    }

    fn screen_at(&self, x: i32, y: i32) -> Option<usize> {
        self.screens.iter().position(|s| {
            let r = s.mon.rect;
            x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
        })
    }

    fn placed(&self, i: usize) -> Placed {
        let m = &self.screens[i].mon;
        Placed { px: m.rect, mm: [self.pos[i][0], self.pos[i][1], m.mm[2], m.mm[3]] }
    }

    fn finish(&mut self, save: bool, r: &mut TickResult) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.drag = None;
        self.show = Anim::new(self.show.v, 0.18, 1.0);
        self.show.set(0.0);
        for s in &mut self.screens {
            s.win.set_click_through(true);
        }
        let out = save.then(|| self.screens.iter().zip(&self.pos).map(|(s, p)| (s.mon.id.clone(), *p)).collect());
        r.actions.push(UiAction::EndAlign(out));
    }

    pub fn tick(&mut self, g: &Gfx, dt: f32, _state: &UiState) -> TickResult {
        let mut r = TickResult::default();
        let (cx, cy) = window::cursor();
        for i in 0..self.screens.len() {
            for ev in self.screens[i].win.events() {
                if self.closing {
                    continue;
                }
                match ev {
                    Ev::Move(x, y) => self.screens[i].ix.on_move(x, y),
                    Ev::Leave => self.screens[i].ix.on_leave(),
                    Ev::Down(x, y) => {
                        if self.screens[i].ix.on_down(x, y).is_none() {
                            self.drag = Some(Drag { screen: i, from: (cx, cy), start: self.pos[i] });
                        }
                    }
                    Ev::Up(x, y) => {
                        let hit = self.screens[i].ix.on_up(x, y);
                        if self.drag.take().is_none() {
                            match hit {
                                Some(Hit::Done) => self.finish(true, &mut r),
                                Some(Hit::Cancel) => self.finish(false, &mut r),
                                Some(Hit::Reset) => {
                                    self.pos = self.screens.iter().map(|s| s.mon.default_mm).collect();
                                    self.dirty = true;
                                }
                                Some(Hit::Card) | None => {}
                            }
                        }
                    }
                    Ev::Key(0x1B) | Ev::Close => self.finish(false, &mut r),
                    Ev::Key(0x0D) => self.finish(true, &mut r),
                    Ev::Key(k @ 0x25..=0x28) => {
                        // Arrows move the screen under the cursor the way
                        // its ruler goes: ↑ = marks up.
                        if let Some(s) = self.screen_at(cx, cy) {
                            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                            let step = if shift { 5.0 } else { 0.5 };
                            let p = &mut self.pos[s];
                            match k {
                                0x25 => p[0] += step,
                                0x26 => p[1] += step,
                                0x27 => p[0] -= step,
                                _ => p[1] -= step,
                            }
                            self.dirty = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        // Grab: the ruler follows the cursor.
        if let Some(d) = &self.drag {
            let m = &self.screens[d.screen].mon;
            let (kx, ky) = (m.mm[2] / m.rect.w.max(1) as f32, m.mm[3] / m.rect.h.max(1) as f32);
            let p = [d.start[0] - (cx - d.from.0) as f32 * kx, d.start[1] - (cy - d.from.1) as f32 * ky];
            if p != self.pos[d.screen] {
                self.pos[d.screen] = p;
                self.dirty = true;
            }
        }
        for s in &mut self.screens {
            let hand = matches!(s.ix.hover, Some(Hit::Done | Hit::Cancel | Hit::Reset)) && self.drag.is_none();
            s.win.set_hand_cursor(hand);
        }
        let mut moving = self.show.step(dt);
        for s in &mut self.screens {
            moving |= s.ix.step(dt);
        }
        if moving || self.dirty || self.painted_at != Some((cx, cy)) {
            self.paint(g);
            self.dirty = false;
        }
        r.animating = true; // the level line follows the cursor
        r.done = self.closing && self.show.v <= 0.02;
        r
    }

    /// Debug: paint every screen into `dir`.
    pub fn debug_snapshot(&mut self, g: &Gfx, _state: &UiState, dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for (i, s) in self.screens.iter_mut().enumerate() {
            let p = dir.join(format!("8-align-{}.png", i + 1));
            s.win.snapshot = Some(p.clone());
            out.push(p);
        }
        self.paint(g);
        out
    }

    fn paint(&mut self, g: &Gfx) {
        let (cx, cy) = window::cursor();
        self.painted_at = Some((cx, cy));
        // Cursor in mm (the level / plumb lines).
        let level = self.screen_at(cx, cy).map(|i| self.placed(i).to_mm(cx as f32, cy as f32));
        let placed: Vec<Placed> = (0..self.screens.len()).map(|i| self.placed(i)).collect();
        let alpha = self.show.v.clamp(0.0, 1.0);
        let dragging = self.drag.as_ref().map(|d| d.screen);
        for (i, s) in self.screens.iter_mut().enumerate() {
            let me = placed[i];
            let scale = s.win.scale;
            let (w, h) = (s.mon.rect.w as f32 / scale, s.mon.rect.h as f32 / scale);
            let (kx, ky) = (w / me.mm[2].max(1.0), h / me.mm[3].max(1.0)); // DIP per mm
            // Edges with a neighbour right across (within a hand's width).
            let near = 60.0;
            let ov_y = |o: &Placed| o.mm[1] < me.mm[1] + me.mm[3] && me.mm[1] < o.mm[1] + o.mm[3];
            let ov_x = |o: &Placed| o.mm[0] < me.mm[0] + me.mm[2] && me.mm[0] < o.mm[0] + o.mm[2];
            let others: Vec<&Placed> = placed.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, p)| p).collect();
            let shared = [
                others.iter().any(|o| ov_y(o) && (o.mm[0] + o.mm[2] - me.mm[0]).abs() < near), // left
                others.iter().any(|o| ov_y(o) && (o.mm[0] - me.mm[0] - me.mm[2]).abs() < near), // right
                others.iter().any(|o| ov_x(o) && (o.mm[1] + o.mm[3] - me.mm[1]).abs() < near),  // top
                others.iter().any(|o| ov_x(o) && (o.mm[1] - me.mm[1] - me.mm[3]).abs() < near),  // bottom
            ];
            let mon = s.mon.clone();
            let lifted = dragging == Some(i);
            let ix = &mut s.ix;
            s.win.draw(g, |cv: &Canvas| {
                cv.push_layer(alpha, None);
                cv.fill_rect(R::new(0.0, 0.0, w, h), rgba(0.015, 0.015, 0.02, 0.66));
                if lifted {
                    cv.fill_rect(R::new(0.0, 0.0, w, h), gfx::with_a(theme::ACCENT, 0.05));
                }
                // Horizontal rulers between the vertical ones; vertical ones
                // run the full height (side by side is the usual case).
                let hx = (BAND, w - 2.0 * BAND);
                ruler(cv, R::new(hx.0, 0.0, hx.1, BAND), Edge::Top, me.mm[0] + BAND / kx, kx, shared[2]);
                ruler(cv, R::new(hx.0, h - BAND, hx.1, BAND), Edge::Bottom, me.mm[0] + BAND / kx, kx, shared[3]);
                ruler(cv, R::new(0.0, 0.0, BAND, h), Edge::Left, me.mm[1], ky, shared[0]);
                ruler(cv, R::new(w - BAND, 0.0, BAND, h), Edge::Right, me.mm[1], ky, shared[1]);

                // Level and plumb lines.
                if let Some((lx, ly)) = level {
                    let yy = (ly - me.mm[1]) * ky;
                    if (0.0..=h).contains(&yy) {
                        cv.line(0.0, yy, w, yy, gfx::with_a(theme::ACCENT, 0.22), 6.0);
                        cv.line(0.0, yy, w, yy, gfx::with_a(theme::ACCENT, 0.95), 1.4);
                        marker(cv, 0.0, yy, true, false);
                        marker(cv, w, yy, true, true);
                    }
                    let xx = (lx - me.mm[0]) * kx;
                    if (0.0..=w).contains(&xx) {
                        cv.line(xx, 0.0, xx, h, gfx::with_a(theme::ACCENT, 0.12), 6.0);
                        cv.line(xx, 0.0, xx, h, gfx::with_a(theme::ACCENT, 0.55), 1.0);
                        marker(cv, xx, 0.0, false, false);
                        marker(cv, xx, h, false, true);
                    }
                }

                card(cv, ix, &mon, i, w, h);
                cv.pop_layer();
            });
            s.ix.end_frame();
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

/// One ruler: `band` on the screen, marks from the screen edge inward, mm
/// value `v0` at the band's start, `k` DIP per mm. `shared`: a neighbour
/// is right across this edge.
fn ruler(cv: &Canvas, band: R, edge: Edge, v0: f32, k: f32, shared: bool) {
    let vertical = matches!(edge, Edge::Left | Edge::Right);
    cv.fill_rect(band, rgba(0.085, 0.085, 0.095, 0.95));
    // Hairline on the inner side.
    let inner = match edge {
        Edge::Left => R::new(band.right() - 0.75, band.y, 0.75, band.h),
        Edge::Right => R::new(band.x, band.y, 0.75, band.h),
        Edge::Top => R::new(band.x, band.bottom() - 0.75, band.w, 0.75),
        Edge::Bottom => R::new(band.x, band.y, band.w, 0.75),
    };
    cv.fill_rect(inner, rgba(1.0, 1.0, 1.0, 0.10));
    if shared {
        // The edge that meets a neighbour: an accent strip along the bezel.
        let outer = match edge {
            Edge::Left => R::new(band.x, band.y, 2.0, band.h),
            Edge::Right => R::new(band.right() - 2.0, band.y, 2.0, band.h),
            Edge::Top => R::new(band.x, band.y, band.w, 2.0),
            Edge::Bottom => R::new(band.x, band.bottom() - 2.0, band.w, 2.0),
        };
        cv.fill_rect(outer, gfx::with_a(theme::ACCENT, 0.85));
    }
    let len = if vertical { band.h } else { band.w } / k;
    let first = v0.ceil() as i32;
    let last = (v0 + len).floor() as i32;
    let tick_c = if shared { rgba(1.0, 1.0, 1.0, 0.92) } else { rgba(1.0, 1.0, 1.0, 0.7) };
    for v in first..=last {
        let t = (v as f32 - v0) * k;
        let (l, wd, a) = if v % 10 == 0 {
            (20.0, 1.4, 1.0)
        } else if v % 5 == 0 {
            (13.0, 1.1, 0.85)
        } else {
            (7.0, 1.0, 0.6)
        };
        let c = gfx::with_a(tick_c, a * tick_c.a);
        match edge {
            Edge::Left => cv.line(band.x, band.y + t, band.x + l, band.y + t, c, wd),
            Edge::Right => cv.line(band.right(), band.y + t, band.right() - l, band.y + t, c, wd),
            Edge::Top => cv.line(band.x + t, band.y, band.x + t, band.y + l, c, wd),
            Edge::Bottom => cv.line(band.x + t, band.bottom(), band.x + t, band.bottom() - l, c, wd),
        }
        if v % 10 == 0 {
            let label = (v / 10).to_string();
            let big = v % 50 == 0;
            let (size, wt, tc) = if big { (12.5, Weight::Semibold, theme::TEXT) } else { (11.0, Weight::Regular, theme::TEXT2) };
            let r = match edge {
                Edge::Left => R::new(band.x + 22.0, band.y + t - 8.0, BAND - 24.0, 16.0),
                Edge::Right => R::new(band.x + 2.0, band.y + t - 8.0, BAND - 24.0, 16.0),
                Edge::Top => R::new(band.x + t - 20.0, band.y + 21.0, 40.0, 16.0),
                Edge::Bottom => R::new(band.x + t - 20.0, band.bottom() - 37.0, 40.0, 16.0),
            };
            let al = match edge {
                Edge::Left => TA::Left,
                Edge::Right => TA::Right,
                _ => TA::Center,
            };
            cv.text(&label, r, size, wt, tc, al);
        }
    }
}

/// A small accent triangle where the level / plumb line meets an edge.
fn marker(cv: &Canvas, x: f32, y: f32, horizontal: bool, far: bool) {
    let s = 7.0;
    let pts: [(f32, f32); 4] = match (horizontal, far) {
        (true, false) => [(x, y - s), (x + s * 1.2, y), (x, y + s), (x, y - s)],
        (true, true) => [(x, y - s), (x - s * 1.2, y), (x, y + s), (x, y - s)],
        (false, false) => [(x - s, y), (x, y + s * 1.2), (x + s, y), (x - s, y)],
        (false, true) => [(x - s, y), (x, y - s * 1.2), (x + s, y), (x - s, y)],
    };
    if let Some(geom) = cv.path(|sink| unsafe {
        use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F};
        sink.BeginFigure(D2D_POINT_2F { x: pts[0].0, y: pts[0].1 }, D2D1_FIGURE_BEGIN_FILLED);
        for p in &pts[1..3] {
            sink.AddLine(D2D_POINT_2F { x: p.0, y: p.1 });
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    }) {
        cv.fill_path_accent(&geom, 1.0);
    }
}

/// The card in the middle of each screen: which monitor, its real size, how
/// to align, and the buttons.
fn card(cv: &Canvas, ix: &mut Interact<Hit>, m: &MonitorRow, i: usize, w: f32, h: f32) {
    let pad = 22.0;
    let tw = CARD_W - 2.0 * pad;
    let how = tr("Тащи экран мышью, пока деления на соседних мониторах не совпадут. Стрелки — 0,5 мм, с Shift — 5 мм.");
    let (_, hh) = cv.g.measure(how, 13.0, Weight::Regular, tw);
    let ch = pad + 32.0 + 10.0 + hh + 20.0 + 40.0 + pad;
    let r = R::new((w - CARD_W) * 0.5, (h - ch) * 0.5, CARD_W, ch);
    cv.shadow(r, 24.0, 28.0, 10.0, 0.7);
    cv.fill_rrect(r, 24.0, theme::BG_POP);
    cv.stroke_rrect(r.inset(0.5, 0.5), 23.5, theme::HAIRLINE, 1.0);
    ix.hit(r, Hit::Card);
    let mut y = r.y + pad;
    // Number badge + name + real size.
    cv.fill_circle_accent(r.x + pad + 16.0, y + 16.0, 16.0, 1.0);
    cv.text(&(i + 1).to_string(), R::new(r.x + pad, y, 32.0, 32.0), 15.0, Weight::Bold, theme::WHITE, TA::Center);
    let nx = r.x + pad + 44.0;
    cv.text(&m.name, R::new(nx, y - 2.0, r.right() - pad - nx, 20.0), 16.0, Weight::Semibold, theme::TEXT, TA::Left);
    let size = tf!(
        "{} × {} мм{}",
        format!("{:.0}", m.mm[2]),
        format!("{:.0}", m.mm[3]),
        if m.mm_known { "" } else { tr(" · размер примерный") }
    );
    cv.text(&size, R::new(nx, y + 18.0, r.right() - pad - nx, 16.0), 12.0, Weight::Regular, theme::TEXT3, TA::Left);
    y += 32.0 + 10.0;
    cv.para(how, R::new(r.x + pad, y, tw, hh + 4.0), 13.0, Weight::Regular, theme::TEXT2, TA::Left);
    y += hh + 20.0;
    // Buttons: Сбросить (text) … Отмена, Готово.
    let bh = 36.0;
    let done_w = cv.measure(tr("Готово"), 14.0, Weight::Semibold) + 36.0;
    let cancel_w = cv.measure(tr("Отмена"), 14.0, Weight::Regular) + 32.0;
    let done = R::new(r.right() - pad - done_w, y, done_w, bh);
    let cancel = R::new(done.x - 10.0 - cancel_w, y, cancel_w, bh);
    let reset = R::new(r.x + pad - 8.0, y, cv.measure(tr("Сбросить"), 14.0, Weight::Regular) + 16.0, bh);
    let press = |ix: &Interact<Hit>, h: Hit| ix.press_v(h).max(0.0);
    cv.begin_anim(done.inset(-2.0, -2.0), 1.0 - 0.04 * press(ix, Hit::Done), done.cx(), done.cy(), 0.0, 0.0, 1.0);
    cv.fill_rrect_accent(done, bh * 0.5, 1.0);
    cv.fill_rrect(done, bh * 0.5, rgba(1.0, 1.0, 1.0, 0.10 * ix.hover_v(Hit::Done)));
    cv.text(tr("Готово"), done, 14.0, Weight::Semibold, theme::WHITE, TA::Center);
    cv.end_anim();
    cv.begin_anim(cancel.inset(-2.0, -2.0), 1.0 - 0.04 * press(ix, Hit::Cancel), cancel.cx(), cancel.cy(), 0.0, 0.0, 1.0);
    cv.fill_rrect(cancel, bh * 0.5, rgba(1.0, 1.0, 1.0, lerp(0.08, 0.14, ix.hover_v(Hit::Cancel))));
    cv.text(tr("Отмена"), cancel, 14.0, Weight::Regular, theme::TEXT, TA::Center);
    cv.end_anim();
    let rc = gfx::mix(theme::ACCENT, theme::TEXT, 0.25 * ix.hover_v(Hit::Reset));
    cv.text(tr("Сбросить"), reset, 14.0, Weight::Regular, rc, TA::Center);
    ix.hit(done, Hit::Done);
    ix.hit(cancel, Hit::Cancel);
    ix.hit(reset, Hit::Reset);
}
