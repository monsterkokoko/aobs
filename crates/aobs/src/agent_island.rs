//! The agent notch: what Claude Code, Codex and others tell the user (see
//! `agents`), hanging from the top edge of the monitor under the cursor.
//!
//! Something new springs it open, bright, for a few seconds: a question
//! with "Разрешить" / "Нет", a finished turn, a message. Then it folds into
//! a small tab with Claude's spark, moving as in Claude Desktop while Claude
//! works (the aobs eye for the other agents), the tab glows amber while a
//! question waits, a dot tells of something unread. Hover the tab for the
//! whole list; a click on a line opens that session. With "hide" on, the
//! tab is there only under the cursor. Never takes focus. Shown on the
//! stream like any window.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use crate::agents::{Agent, ItemView, Kind, View, Working};
use crate::ui::anim::{lerp, ramp, Anim};
use crate::ui::gfx::{self, rgba, theme, Align, Canvas, Color, Gfx, Weight, R};
use crate::ui::interact::Interact;
use crate::ui::window::{self, Ev, Spec, UiWindow};
use crate::ui::{TickResult, UiAction};
use crate::win;

/// Window size, logical px (the open list plus its shadow).
const NW: f32 = 480.0;
const NH: f32 = 360.0;
const REST_W: f32 = 58.0;
const REST_H: f32 = 20.0;
/// Room for the unread dot next to the eye.
const DOT_W: f32 = 12.0;
const ROW_H: f32 = 54.0;
const PAD_T: f32 = 6.0;
const PAD_B: f32 = 8.0;
const BURST_W: f32 = 440.0;
const LIST_W: f32 = 420.0;
const MAX_ROWS: usize = 5;

pub const AMBER: Color = rgba(1.0, 0.68, 0.12, 1.0);

/// The agent's colour.
pub fn tint(a: Agent) -> Color {
    match a {
        Agent::Claude => rgba(0.85, 0.47, 0.34, 0.95),
        Agent::Codex => rgba(0.86, 0.88, 0.92, 0.95),
        Agent::Other => rgba(0.45, 0.42, 0.85, 0.95),
    }
}

/// The agents' own logos (from their Windows apps).
static CLAUDE_PNG: &[u8] = include_bytes!("../assets/agent-claude.png");
static CODEX_PNG: &[u8] = include_bytes!("../assets/agent-codex.png");

/// The agent's logo as a tile filling `r` (a well of 28-32 px).
pub fn logo(cv: &Canvas, r: R, a: Agent) {
    let rad = r.w * 0.28;
    match a {
        // The Claude app's icon: the white spark on its orange tile.
        Agent::Claude => match cv.g.bitmap((0, 30_001, 0), || crate::ui::devart::decode(CLAUDE_PNG)) {
            Some(b) => cv.image(&b, r, 1.0),
            None => cv.fill_rrect(r, rad, tint(a)),
        },
        // OpenAI's knot, black on white like the ChatGPT app.
        Agent::Codex => {
            cv.fill_rrect(r, rad, theme::WHITE);
            if let Some(b) = cv.g.bitmap((0, 30_002, 0), || crate::ui::devart::decode(CODEX_PNG)) {
                let k = r.w * 0.66;
                cv.image(&b, R::new(r.cx() - k * 0.5, r.cy() - k * 0.5, k, k), 1.0);
            }
        }
        Agent::Other => {
            cv.fill_rrect(r, rad, tint(a));
            cv.eye(r.cx(), r.cy() + 0.5, r.w * 0.7, 1.0, Some([1.0, 1.0, 1.0]), 1.0);
        }
    }
}

/// The agent's logo, with the clone's initial in a corner (as on its
/// taskbar icon) when the session runs in a second Claude app.
pub fn logo_app(cv: &Canvas, r: R, a: Agent, app: &str) {
    logo(cv, r, a);
    let Some(ch) = app.chars().next() else { return };
    let (bx, by) = (r.right() - 3.0, r.bottom() - 3.0);
    cv.fill_circle(bx, by, 7.5, rgba(0.03, 0.03, 0.04, 1.0));
    cv.fill_circle(bx, by, 6.2, rgba(0.16, 0.52, 0.95, 1.0));
    cv.text(&ch.to_uppercase().to_string(), R::new(bx - 6.0, by - 7.0, 12.0, 13.0), 9.0, Weight::Bold, theme::WHITE, Align::Center);
}

/// "Claude" or "Claude Personal".
fn who(a: Agent, app: &str) -> String {
    if app.is_empty() {
        a.name().to_string()
    } else {
        format!("{} {app}", a.name())
    }
}

/// Claude waiting (idle, or asking): its spark at rest, breathing slowly.
pub fn claude_waiting(cv: &Canvas, r: R, t: f32, calm: bool, c: Color) {
    let f = if calm { 0 } else { crate::claude_spark::frame_at("waiting", t) };
    crate::claude_spark::draw(cv, "waiting", f, r, c);
}

/// Claude at work: its spark wriggling, as Claude Desktop draws it while
/// Claude writes (the app's own frames, see `claude_spark`), in `r`.
pub fn claude_working(cv: &Canvas, r: R, t: f32, calm: bool, c: Color) {
    let f = if calm { 0 } else { crate::claude_spark::frame_at("writing", t) };
    crate::claude_spark::draw(cv, "writing", f, r, c);
}

/// The agents row (settings): a four-point sparkle.
pub fn glyph_agents(cv: &Canvas, r: R) {
    let (x, y) = (r.cx() - 1.5, r.cy() + 1.0);
    let star = |cx: f32, cy: f32, s: f32| {
        let k = 0.22 * s;
        if let Some(g) = cv.path(|sink| unsafe {
            use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F};
            let p = |x: f32, y: f32| D2D_POINT_2F { x, y };
            sink.BeginFigure(p(cx, cy - s), D2D1_FIGURE_BEGIN_FILLED);
            for (px, py) in [(cx + k, cy - k), (cx + s, cy), (cx + k, cy + k), (cx, cy + s), (cx - k, cy + k), (cx - s, cy), (cx - k, cy - k)] {
                sink.AddLine(p(px, py));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        }) {
            cv.fill_path(&g, theme::WHITE);
        }
    };
    star(x, y, 7.5);
    star(x + 7.0, y - 6.5, 3.6);
}

/// "Hide when idle": the notch's outline with the cursor under it.
pub fn glyph_hover(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.polyline(&[(x - 9.0, y - 7.0), (x - 6.0, y - 7.0), (x - 4.5, y - 3.5), (x + 4.5, y - 3.5), (x + 6.0, y - 7.0), (x + 9.0, y - 7.0)], rgba(1.0, 1.0, 1.0, 0.55), 1.6);
    if let Some(g) = cv.path(|sink| unsafe {
        use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F};
        let p = |a: f32, b: f32| D2D_POINT_2F { x: x - 2.0 + a, y: y + b };
        sink.BeginFigure(p(0.0, -1.0), D2D1_FIGURE_BEGIN_FILLED);
        for (a, b) in [(0.0, 10.5), (2.6, 8.0), (4.4, 11.8), (6.2, 11.0), (4.5, 7.3), (8.0, 7.3)] {
            sink.AddLine(p(a, b));
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    }) {
        cv.fill_path(&g, theme::WHITE);
    }
}

/// "Answer in the notch": a tick in a speech bubble.
pub fn glyph_answer(cv: &Canvas, r: R) {
    let (x, y) = (r.cx(), r.cy());
    cv.stroke_rrect(R::new(x - 8.0, y - 7.0, 16.0, 12.5), 4.0, theme::WHITE, 1.6);
    cv.polyline(&[(x - 3.0, y + 5.5), (x - 4.5, y + 9.0), (x + 0.5, y + 5.5)], theme::WHITE, 1.6);
    cv.polyline(&[(x - 3.8, y - 1.0), (x - 1.0, y + 1.8), (x + 4.0, y - 3.4)], theme::WHITE, 1.8);
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Hit {
    Row(u64),
    /// A working session (`Working::key`).
    Work(u64),
    Allow(u64),
    Deny(u64),
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Folded into the eye tab.
    Rest,
    /// One new thing, open for a while.
    Burst(u64),
    /// Everything (the tab was hovered).
    List,
}

#[derive(Clone)]
enum Line {
    Item(ItemView),
    Work(Working),
    More(usize),
}

pub struct AgentIsland {
    win: UiWindow,
    ix: Interact<Hit>,
    w: Anim,
    h: Anim,
    content: Anim,
    appear: Anim,
    /// The folded tab shown (0 while hidden until hovered).
    peek: Anim,
    /// What the last paint showed of the moving spark and the clock: a
    /// new frame is painted only when it changes.
    shown_frame: (usize, usize, u32),
    /// The burst's colour glow (0..1), flaring on something new.
    flare: Anim,
    mode: Mode,
    burst_until: Instant,
    /// Ids already shown (or known when it came out).
    known: HashSet<u64>,
    /// Cursor over it (hover polling: it's click-through most of the time).
    hovered: bool,
    enter_at: Option<Instant>,
    leave_at: Option<Instant>,
    list_since: Option<Instant>,
    /// Clock for the breathing eye, the amber pulse, the spinner.
    t: f32,
    lines: Vec<Line>,
    dirty: bool,
}

/// The top middle of the monitor under the cursor.
fn rect_now() -> (win::Rect, f32) {
    let (cx, cy) = window::cursor();
    let m = window::monitor_at(cx, cy);
    let s = m.scale;
    let (w, h) = ((NW * s) as i32, (NH * s) as i32);
    (win::Rect { x: m.work.x + m.work.w / 2 - w / 2, y: m.work.y, w, h }, s)
}

fn unread(v: &View) -> Option<Agent> {
    v.items.iter().find(|i| !matches!(i.kind, Kind::Ask { live: true, .. })).map(|i| i.agent)
}

fn rest_w(v: &View) -> f32 {
    REST_W + if unread(v).is_some() { DOT_W } else { 0.0 }
}

impl AgentIsland {
    pub fn new(g: &Gfx) -> Option<Self> {
        let (rc, s) = rect_now();
        let mut win = UiWindow::new(
            g,
            &Spec { title: "aobs agents", rect: rc, topmost: true, no_activate: true, app_window: false, exclude_from_capture: false },
            s,
        )?;
        win.set_click_through(true);
        Some(Self {
            win,
            ix: Interact::default(),
            w: Anim::new(REST_W * 0.6, 0.46, 0.72),
            h: Anim::new(4.0, 0.42, 0.78),
            content: Anim::new(0.0, 0.28, 1.0),
            appear: Anim::new(0.0, 0.3, 1.0),
            peek: Anim::new(1.0, 0.24, 1.0),
            shown_frame: (usize::MAX, 0, 0),
            flare: Anim::new(0.0, 0.5, 1.0),
            mode: Mode::Rest,
            burst_until: Instant::now(),
            known: HashSet::new(),
            hovered: false,
            enter_at: None,
            leave_at: None,
            list_since: None,
            t: 0.0,
            lines: Vec::new(),
            dirty: true,
        })
    }

    fn island(&self) -> R {
        let (w, h) = (self.w.v.max(1.0), self.h.v.max(1.0));
        R::new(NW * 0.5 - w * 0.5, 0.0, w, h)
    }

    fn lines_for(&self, v: &View) -> Vec<Line> {
        match self.mode {
            Mode::Rest => Vec::new(),
            Mode::Burst(id) => v.items.iter().filter(|i| i.id == id).cloned().map(Line::Item).collect(),
            Mode::List => {
                let mut out: Vec<Line> = v.items.iter().cloned().map(Line::Item).collect();
                out.extend(v.working.iter().cloned().map(Line::Work));
                if out.len() > MAX_ROWS {
                    let more = out.len() - (MAX_ROWS - 1);
                    out.truncate(MAX_ROWS - 1);
                    out.push(Line::More(more));
                }
                out
            }
        }
    }

    fn open_size(&self, n: usize) -> (f32, f32) {
        let mon_w = self.win.rect.w as f32 / self.win.scale;
        let w = if matches!(self.mode, Mode::List) { LIST_W } else { BURST_W };
        (w.min(mon_w - 24.0).min(NW - 40.0), PAD_T + n.max(1) as f32 * ROW_H + PAD_B)
    }

    /// Returns done once nothing is left to show and it has faded away.
    pub fn tick(&mut self, g: &Gfx, dt: f32, v: &View, cfg: &crate::config::AgentsCfg) -> TickResult {
        let hold = cfg.hold;
        let mut r = TickResult::default();
        let now = Instant::now();
        let calm = crate::config::perf();
        self.t += dt;

        // Something new: open with it (a live question beats the rest).
        let fresh: Vec<&ItemView> = v.items.iter().filter(|i| !self.known.contains(&i.id)).collect();
        let pick = fresh.iter().find(|i| matches!(i.kind, Kind::Ask { live: true, .. })).or(fresh.iter().max_by_key(|i| i.id)).map(|i| i.id);
        let ids: HashSet<u64> = v.items.iter().map(|i| i.id).collect();
        self.known.retain(|id| ids.contains(id));
        self.known.extend(ids.iter().copied());
        if let Some(id) = pick {
            if !matches!(self.mode, Mode::List) && !(self.hovered && matches!(self.mode, Mode::Burst(_))) {
                let folded = !self.win.is_visible() || self.h.v < REST_H + 6.0;
                if folded {
                    let (rc, s) = rect_now();
                    if rc != self.win.rect || s != self.win.scale {
                        self.win.place(g, rc, s);
                    }
                }
                self.mode = Mode::Burst(id);
                let ask = v.items.iter().any(|i| i.id == id && matches!(i.kind, Kind::Ask { live: true, .. }));
                let hold = hold.clamp(1.5, 30.0) + if ask { 2.0 } else { 0.0 };
                self.burst_until = now + Duration::from_secs_f32(hold);
                self.flare = Anim::new(1.0, 0.5, 1.0);
                self.flare.set(0.0);
            }
        }
        if let Mode::Burst(id) = self.mode {
            if !ids.contains(&id) || (now >= self.burst_until && !self.hovered) {
                self.mode = Mode::Rest;
            }
        }

        // Hover: poll the cursor.
        let local = self.win.cursor_local();
        let zone = match self.mode {
            // Hidden: a wider strip along the edge to find it by.
            Mode::Rest if cfg.hover => R::new(NW * 0.5 - 90.0, 0.0, 180.0, REST_H + 4.0),
            Mode::Rest => R::new(NW * 0.5 - 50.0, 0.0, 100.0, REST_H + 10.0),
            _ => {
                let i = self.island();
                R::new(i.x - 16.0, 0.0, i.w + 32.0, i.h + 14.0)
            }
        };
        let (cx, cy) = window::cursor();
        let rc = self.win.rect;
        let inside = cx >= rc.x && cx < rc.x + rc.w && cy >= rc.y && cy < rc.y + rc.h;
        let in_zone = self.win.is_visible() && self.appear.to > 0.5 && inside && zone.contains(local);
        if in_zone {
            self.leave_at = None;
            if !self.hovered {
                let t = *self.enter_at.get_or_insert(now);
                if now - t >= Duration::from_millis(60) {
                    self.hovered = true;
                    if self.mode == Mode::Rest && !v.is_empty() {
                        self.mode = Mode::List;
                        self.list_since = Some(now);
                    }
                }
            }
        } else {
            self.enter_at = None;
            if self.hovered {
                let t = *self.leave_at.get_or_insert(now);
                if now - t >= Duration::from_millis(320) && self.ix.press.is_none() {
                    self.hovered = false;
                    self.leave_at = None;
                    if self.mode == Mode::List {
                        // What was on the list long enough to be read leaves.
                        if self.list_since.is_some_and(|t| now - t >= Duration::from_millis(700)) {
                            let seen: Vec<u64> = self
                                .lines
                                .iter()
                                .filter_map(|l| match l {
                                    Line::Item(i) if !matches!(i.kind, Kind::Ask { live: true, .. }) => Some(i.id),
                                    _ => None,
                                })
                                .collect();
                            if !seen.is_empty() {
                                r.actions.push(UiAction::AgentSeen(seen));
                            }
                        }
                        self.list_since = None;
                    }
                    self.mode = Mode::Rest;
                }
            }
        }
        if self.mode == Mode::List && v.is_empty() {
            self.mode = Mode::Rest;
        }

        // Sizes.
        let lines = self.lines_for(v);
        if self.mode == Mode::Rest {
            self.w.set(rest_w(v));
            self.h.set(REST_H);
            self.content.set(0.0);
        } else {
            let (w, h) = self.open_size(lines.len());
            self.w.set(w);
            self.h.set(h);
            self.content.set(1.0);
        }
        // Keep what's leaving on screen while it shrinks.
        if !lines.is_empty() {
            self.lines = lines;
        }
        let gone = v.is_empty() && self.mode == Mode::Rest;
        if gone {
            self.appear.set(0.0);
        } else {
            self.appear.set(1.0);
            if !self.win.is_visible() {
                self.win.show(false);
                win::place_top(self.win.hwnd, true);
                self.dirty = true;
            }
        }

        // Clicks only on the open island; everything else falls through.
        let on_island = self.mode != Mode::Rest && inside && self.island().contains(local);
        self.win.set_click_through(!on_island);
        self.win.set_hand_cursor(on_island && self.ix.hover.is_some());
        for ev in self.win.events() {
            match ev {
                Ev::Move(x, y) => self.ix.on_move(x, y),
                Ev::Leave => self.ix.on_leave(),
                Ev::Down(x, y) => {
                    self.ix.on_down(x, y);
                }
                Ev::Up(x, y) => match self.ix.on_up(x, y) {
                    Some(Hit::Allow(id)) => r.actions.push(UiAction::AgentAnswer { id, allow: true }),
                    Some(Hit::Deny(id)) => r.actions.push(UiAction::AgentAnswer { id, allow: false }),
                    Some(Hit::Row(id)) => r.actions.push(UiAction::AgentFocus(id)),
                    Some(Hit::Work(key)) => r.actions.push(UiAction::AgentFocusWork(key)),
                    _ => {}
                },
                _ => {}
            }
        }
        if !on_island && self.ix.mouse.is_some() {
            self.ix.on_leave();
        }

        // Hidden until hovered: only the folded, quiet tab hides (a
        // question waiting keeps it out).
        let tab_out = !cfg.hover || self.mode != Mode::Rest || self.hovered || in_zone || v.asking();
        self.peek.set(if tab_out { 1.0 } else { 0.0 });

        let mut moving = false;
        moving |= self.w.step(dt);
        moving |= self.h.step(dt);
        moving |= self.content.step(dt);
        moving |= self.appear.step(dt);
        moving |= self.peek.step(dt);
        moving |= self.flare.step(dt);
        moving |= self.ix.step(dt);
        let seen = self.peek.v > 0.01 || self.mode != Mode::Rest;
        // Living things: the amber pulse, the countdown, other agents'
        // breathing eye and arc (every frame).
        let alive = !calm && seen && (v.asking() || v.working.iter().any(|w| w.agent != Agent::Claude));
        // Claude's spark and the work clock: a paint per new frame.
        let claude = v.working.iter().any(|w| w.agent == Agent::Claude) || v.items.iter().any(|i| i.agent == Agent::Claude);
        let frame = if calm || !seen || !claude {
            (0, 0, 0)
        } else {
            let secs = if v.working.is_empty() { 0 } else { self.t as u32 };
            (crate::claude_spark::frame_at("writing", self.t), crate::claude_spark::frame_at("waiting", self.t), secs)
        };
        if frame != self.shown_frame {
            self.dirty = true;
        }
        if (moving || alive || self.dirty) && self.win.is_visible() {
            self.paint(g, v);
            self.dirty = false;
            self.shown_frame = frame;
        }
        if gone && self.appear.v <= 0.01 && !self.appear.moving() {
            self.win.hide();
            r.done = true;
        }
        r.animating = moving || (!calm && (self.hovered || in_zone || (seen && claude && !v.working.is_empty())));
        r
    }

    fn paint(&mut self, g: &Gfx, v: &View) {
        let isl = self.island();
        let open = ramp(self.h.v, REST_H + 4.0, 46.0);
        let content = self.content.c01() * ramp(open, 0.5, 1.0);
        let appear = self.appear.c01() * self.peek.c01().max(ramp(self.h.v, REST_H + 1.0, REST_H + 12.0));
        let flare = self.flare.v.clamp(0.0, 1.0);
        let t = self.t;
        let calm = crate::config::perf();
        let asking = v.asking();
        let work_tint = v.working.first().map(|w| tint(w.agent));
        let claude_works = v.working.iter().any(|w| w.agent == Agent::Claude);
        // Whose tab it is: Claude's spark if Claude is in it at all.
        let asker = v.items.iter().find(|i| matches!(i.kind, Kind::Ask { live: true, .. })).map(|i| i.agent);
        let claude_here = claude_works || v.items.iter().any(|i| i.agent == Agent::Claude);
        let dot = unread(v);
        let lines = self.lines.clone();
        let ix = &mut self.ix;

        self.win.draw(g, |cv: &Canvas| {
            cv.push_layer(appear, None);
            if open > 0.05 {
                cv.push_layer(open, None);
                cv.shadow(R::new(isl.x + 8.0, isl.y - 10.0, isl.w - 16.0, isl.h + 8.0), 22.0, 18.0, 5.0, 0.55);
                cv.pop_layer();
            }
            let Some(geom) = crate::notch::notch_path(cv, isl) else {
                cv.pop_layer();
                return;
            };
            let rest_c = rgba(0.045, 0.045, 0.055, 0.96);
            cv.fill_path(&geom, gfx::mix(rest_c, rgba(0.03, 0.03, 0.04, 0.985), open));
            // A question waits: the tab glows amber, gently pulsing.
            if asking {
                let pulse = if calm { 0.8 } else { 0.62 + 0.3 * (t * 3.2).sin() };
                cv.fill_path(&geom, gfx::with_a(AMBER, pulse * (1.0 - open)));
            }
            cv.stroke_path(&geom, rgba(1.0, 1.0, 1.0, lerp(0.13, 0.07, open)), 1.0);

            // The tab: Claude's spark (moving while it works) or the eye, the dot.
            let tab = 1.0 - ramp(open, 0.0, 0.35);
            if tab > 0.01 {
                let ex = isl.cx() - if dot.is_some() { DOT_W * 0.5 } else { 0.0 };
                let ey = isl.cy() + 0.5;
                let spark = R::new(ex - 8.5, ey - 8.5, 17.0, 17.0);
                if asking && asker == Some(Agent::Claude) {
                    claude_waiting(cv, spark, t, calm, gfx::with_a(theme::WHITE, tab));
                } else if asking {
                    cv.eye(ex, ey, 23.0, 1.0, Some([1.0, 1.0, 1.0]), tab);
                } else if claude_works {
                    // Claude at work: its own spinner where the eye was.
                    let c = tint(Agent::Claude);
                    claude_working(cv, R::new(ex - 8.5, ey - 8.5, 17.0, 17.0), t, calm, gfx::with_a(c, tab));
                } else if let Some(c) = work_tint {
                    let o = if calm { 0.8 } else { 0.55 + 0.4 * (0.5 + 0.5 * (t * 2.4).sin()) };
                    cv.eye(ex, ey, 23.0, o, Some([c.r, c.g, c.b]), tab);
                } else if claude_here {
                    claude_waiting(cv, spark, t, calm, gfx::with_a(theme::TEXT2, theme::TEXT2.a * tab));
                } else {
                    cv.eye(ex, ey, 23.0, 0.55, None, tab);
                }
                if let Some(a) = dot {
                    let c = if asking { theme::WHITE } else { tint(a) };
                    cv.fill_circle(isl.right() - 11.0, ey, 3.2, gfx::with_a(c, c.a * tab));
                }
            }

            if content > 0.01 {
                cv.push_clip_path(&geom);
                // Burst: the colour of what came, glowing from behind it.
                if let (Some(Line::Item(i)), true) = (lines.first(), lines.len() == 1) {
                    let c = if matches!(i.kind, Kind::Ask { live: true, .. }) { AMBER } else { tint(i.agent) };
                    let (gx, gy) = (isl.x + 30.0, isl.y + PAD_T + ROW_H * 0.5);
                    let a = content * (0.28 + 0.25 * flare);
                    let stops = [(0.0, gfx::with_a(c, a)), (0.45, gfx::with_a(c, a * 0.4)), (1.0, gfx::with_a(c, 0.0))];
                    let glow = cv.rad(gx, gy, 190.0, 80.0, &stops);
                    cv.fill_ellipse_with(gx, gy, 190.0, 80.0, &glow);
                }
                cv.push_layer(content, None);
                let slide = (1.0 - content) * -6.0;
                for (k, l) in lines.iter().enumerate() {
                    let row = R::new(isl.x + 8.0, isl.y + PAD_T + k as f32 * ROW_H + slide, isl.w - 16.0, ROW_H);
                    if row.bottom() > isl.bottom() + 2.0 {
                        break;
                    }
                    if k > 0 {
                        cv.line(row.x + 50.0, row.y, row.right() - 8.0, row.y, theme::SEP, 1.0);
                    }
                    paint_line(cv, ix, l, row, t, calm, open > 0.9);
                }
                cv.pop_layer();
                cv.pop_layer();
            }
            cv.pop_layer();
        });
        self.ix.end_frame();
    }

    /// Debug (`--render-agents`): settle in `mode` (0 rest, 1 burst of the
    /// first item, 2 list) and paint into a PNG.
    pub fn debug_snapshot(&mut self, g: &Gfx, v: &View, mode: u8, path: std::path::PathBuf) {
        self.known = v.items.iter().map(|i| i.id).collect();
        self.mode = match (mode, v.items.first()) {
            (1, Some(i)) => Mode::Burst(i.id),
            (2, _) => Mode::List,
            _ => Mode::Rest,
        };
        self.lines = self.lines_for(v);
        let (w, h) = if self.mode == Mode::Rest { (rest_w(v), REST_H) } else { self.open_size(self.lines.len()) };
        let set = |a: &mut Anim, x: f32| *a = Anim::new(x, 0.3, 1.0);
        set(&mut self.w, w);
        set(&mut self.h, h);
        set(&mut self.content, if self.mode == Mode::Rest { 0.0 } else { 1.0 });
        set(&mut self.appear, 1.0);
        set(&mut self.flare, 0.4);
        self.t = 0.5;
        self.win.snapshot = Some(path);
        self.paint(g, v);
    }
}

fn mins(secs: f32) -> String {
    let s = secs as u32;
    if s < 60 {
        format!("{s} с")
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn paint_line(cv: &Canvas, ix: &mut Interact<Hit>, l: &Line, row: R, t: f32, calm: bool, live: bool) {
    let well = R::new(row.x + 6.0, row.cy() - 16.0, 32.0, 32.0);
    let tx = well.right() + 12.0;
    match l {
        Line::More(n) => {
            cv.text(&format!("Ещё {n}"), row, 12.5, Weight::Regular, theme::TEXT3, Align::Center);
        }
        Line::Work(w) => {
            let hh = Hit::Work(w.key);
            let hv = ix.hover_v(hh);
            if hv > 0.001 {
                cv.fill_rrect(row.inset(0.0, 2.0), 14.0, rgba(1.0, 1.0, 1.0, 0.05 * hv));
            }
            if live {
                ix.hit(row, hh);
            }
            logo_app(cv, well, w.agent, &w.app);
            let tw = row.right() - 40.0 - tx;
            cv.text(&format!("{} · {}", who(w.agent, &w.app), w.project), R::new(tx, row.y + 8.0, tw, 16.0), 11.5, Weight::Regular, theme::TEXT3, Align::Left);
            cv.text(&format!("Работает · {}", mins(w.secs)), R::new(tx, row.y + 25.0, tw, 20.0), 13.5, Weight::Semibold, theme::TEXT, Align::Left);
            let (sx, sy) = (row.right() - 20.0, row.cy());
            if w.agent == Agent::Claude {
                claude_working(cv, R::new(sx - 11.0, sy - 11.0, 22.0, 22.0), t, calm, tint(Agent::Claude));
            } else {
                // A turning arc.
                cv.arc(sx, sy, 7.0, 0.0, 360.0, rgba(1.0, 1.0, 1.0, 0.1), 2.0);
                let a = if calm { 0.0 } else { t * 300.0 };
                cv.arc(sx, sy, 7.0, a, a + 100.0, tint(w.agent), 2.0);
            }
        }
        Line::Item(i) => {
            let live_ask = matches!(i.kind, Kind::Ask { live: true, .. });
            let hh = Hit::Row(i.id);
            let hv = ix.hover_v(hh);
            if hv > 0.001 {
                cv.fill_rrect(row.inset(0.0, 2.0), 14.0, rgba(1.0, 1.0, 1.0, 0.05 * hv));
            }
            logo_app(cv, well, i.agent, &i.app);
            if matches!(i.kind, Kind::Ask { .. }) {
                // A small amber badge: it asks.
                cv.fill_circle(well.right() - 2.0, well.y + 2.0, 5.5, rgba(0.03, 0.03, 0.04, 1.0));
                cv.fill_circle(well.right() - 2.0, well.y + 2.0, 4.0, AMBER);
            }
            let (small, big) = match &i.kind {
                Kind::Ask { tool, what, live } => (
                    if *live { "просит разрешения".to_string() } else { "ждёт ответа в окне".to_string() },
                    if what.is_empty() { crate::agents::tool_word(tool) } else { format!("{}: {}", crate::agents::tool_word(tool), what) },
                ),
                Kind::Done { text } => ("закончил".to_string(), text.clone()),
                Kind::Say { title, text } => (if title.is_empty() { "пишет".to_string() } else { title.clone() }, text.clone()),
            };
            let name = who(i.agent, &i.app);
            let head = if i.project.is_empty() { format!("{name} · {small}") } else { format!("{name} · {} · {small}", i.project) };
            // Buttons on the right of a live question.
            let mut right = row.right() - 8.0;
            if live_ask {
                let bh = 30.0;
                let yes = "Разрешить";
                let yw = cv.measure(yes, 13.0, Weight::Semibold) + 26.0;
                let yr = R::new(right - yw, row.cy() - bh * 0.5, yw, bh);
                let no = "Нет";
                let nw = cv.measure(no, 13.0, Weight::Semibold) + 26.0;
                let nr = R::new(yr.x - 8.0 - nw, yr.y, nw, bh);
                for (r, label, h, accent) in [(yr, yes, Hit::Allow(i.id), true), (nr, no, Hit::Deny(i.id), false)] {
                    let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
                    cv.push_transform(gfx::scale_around(1.0 - 0.05 * pv, r.cx(), r.cy(), 0.0, 0.0));
                    if accent {
                        cv.fill_rrect_accent(r, bh * 0.5, 1.0);
                        cv.fill_rrect(r, bh * 0.5, rgba(1.0, 1.0, 1.0, 0.12 * hv));
                    } else {
                        cv.fill_rrect(r, bh * 0.5, rgba(1.0, 1.0, 1.0, 0.12 + 0.08 * hv));
                    }
                    cv.text(label, r, 13.0, Weight::Semibold, theme::WHITE, Align::Center);
                    cv.pop_transform();
                    if live {
                        ix.hit(r.inset(-3.0, -4.0), h);
                    }
                }
                right = nr.x - 10.0;
                // Time left before it goes back to the agent's window.
                let track = R::new(tx, row.bottom() - 5.0, right - tx, 2.0);
                cv.fill_rrect(track, 1.0, rgba(1.0, 1.0, 1.0, 0.08));
                cv.fill_rrect(R::new(track.x, track.y, track.w * i.left, track.h), 1.0, gfx::with_a(AMBER, 0.7));
            }
            let tw = right - tx;
            cv.text(&head, R::new(tx, row.y + 8.0, tw, 16.0), 11.5, Weight::Regular, theme::TEXT3, Align::Left);
            cv.text(&big, R::new(tx, row.y + 25.0, tw, 20.0), 13.5, Weight::Semibold, theme::TEXT, Align::Left);
            if live {
                // Left of the buttons: brings the agent's window up.
                ix.hit(R::new(row.x, row.y, right - row.x, row.h), hh);
            }
        }
    }
}
