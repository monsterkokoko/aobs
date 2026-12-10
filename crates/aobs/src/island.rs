//! The profile island: when the profile switches, a black pill drops from
//! the top edge of the screen (the one under the cursor) like a notch
//! coming alive: it springs open, the profile's icon pops in on its colour,
//! the name slides up, and a row of dots shows which profile of how many,
//! the lit one gliding over from the last. A second later it folds back up
//! into the edge. Never takes focus or clicks.
//!
//! The same island tells when a device's battery runs low (`show_battery`):
//! the device on red, its name, the charge; and when the microphone's
//! effect fell back to the plain mic (`show_mic`); and when a key flipped
//! one of the app's switches (`show_pin`): its icon, name, and a switch
//! that slides over.

use std::time::{Duration, Instant};

use crate::i18n::tr;
use crate::ui::anim::{lerp, ramp, Anim};
use crate::ui::gfx::{self, draw_switch, rgba, theme, Align, Canvas, Gfx, Weight, R, SWITCH_W};
use crate::ui::pins::Pin;
use crate::ui::widgets;
use crate::ui::window::{self, Spec, UiWindow};
use crate::ui::{TickResult, UiState};
use crate::win::{self, Hwnd};

/// Window size, logical px (the open island plus its shadow).
const NW: f32 = 460.0;
const NH: f32 = 104.0;
/// Folded into the edge: a short dark sliver.
const SHUT_W: f32 = 84.0;
const SHUT_H: f32 = 6.0;
const OPEN_H: f32 = 64.0;
/// How long it stays open after the last switch.
const HOLD: Duration = Duration::from_millis(1700);
/// A low battery stays longer: it's read, not glanced at.
const HOLD_BATTERY: Duration = Duration::from_millis(4500);

/// A device running low.
#[derive(Clone, Debug, PartialEq)]
pub struct LowBattery {
    pub name: String,
    pub kind: crate::devices::Kind,
    pub pct: u8,
}

#[derive(Clone, PartialEq)]
struct Shown {
    icon: String,
    name: String,
    idx: usize,
    n: usize,
    /// Telling of a low battery, not of a profile.
    bat: Option<LowBattery>,
    /// Telling of the microphone (the line under "Микрофон").
    mic: bool,
    /// Telling of a switch a key flipped.
    pin: Option<PinShown>,
}

/// A switch a key flipped: where it is now, or why it can't move.
#[derive(Clone, PartialEq)]
struct PinShown {
    pin: Pin,
    on: bool,
    note: Option<&'static str>,
}

impl PinShown {
    fn small(&self) -> &'static str {
        self.note.unwrap_or(if self.on { tr("Включено") } else { tr("Выключено") })
    }
}

pub struct Island {
    win: UiWindow,
    /// 0 = folded into the edge, 1 = open (springy).
    open: Anim,
    /// Opacity of the whole thing.
    appear: Anim,
    content: Anim,
    /// The icon's pop.
    pop: Anim,
    /// A flipped switch's knob (0 off … 1 on), and where it goes once the
    /// island is open enough to see it go.
    knob: Anim,
    knob_to: Option<f32>,
    /// What a pin's icon is drawn from (app icons, monitor numbers).
    pin_state: Option<Box<UiState>>,
    /// Old content out, new in (0 → 1) when it switches again while open.
    swap: Anim,
    /// The lit dot's position (profile index).
    dot: Anim,
    width: Anim,
    cur: Shown,
    prev: Option<Shown>,
    close_at: Instant,
    dirty: bool,
}

fn shown_of(state: &UiState) -> Shown {
    let cfg = &state.dev_cfg;
    let n = cfg.profiles.len().max(1);
    let idx = state.profile_now.min(n - 1);
    let p = cfg.profiles.get(idx);
    Shown {
        icon: p.map_or_else(|| "main".into(), |p| p.icon.clone()),
        name: p.map_or_else(String::new, |p| p.name.clone()),
        idx,
        n,
        bat: None,
        mic: false,
        pin: None,
    }
}

fn battery_word(k: crate::devices::Kind) -> &'static str {
    use crate::devices::Kind;
    match k {
        Kind::Keyboard => tr("Клавиатура садится"),
        Kind::Mouse => tr("Мышь садится"),
        Kind::Headset => tr("Наушники садятся"),
        Kind::Other => tr("Заряд на исходе"),
    }
}

fn pct_label(b: &LowBattery) -> String {
    format!("{}%", b.pct)
}

/// Where it goes: the top middle of the monitor under the cursor.
fn rect_now() -> (win::Rect, f32) {
    let (cx, cy) = window::cursor();
    let m = window::monitor_at(cx, cy);
    let s = m.scale;
    let (w, h) = ((NW * s) as i32, (NH * s) as i32);
    (win::Rect { x: m.work.x + m.work.w / 2 - w / 2, y: m.work.y, w, h }, s)
}

/// Open width for this content.
fn open_w(g: &Gfx, s: &Shown) -> f32 {
    let (tw, _) = g.measure(&s.name, 16.0, Weight::Semibold, 400.0);
    if let Some(p) = &s.pin {
        let (sw, _) = g.measure(p.small(), 11.5, Weight::Regular, 400.0);
        return (20.0 + 40.0 + 14.0 + tw.max(sw) + 22.0 + SWITCH_W + 20.0).clamp(260.0, NW - 40.0);
    }
    if s.mic {
        let (sw, _) = g.measure(tr("Микрофон"), 11.5, Weight::Regular, 400.0);
        return (20.0 + 40.0 + 14.0 + tw.max(sw) + 26.0).clamp(260.0, NW - 40.0);
    }
    if let Some(b) = &s.bat {
        let (sw, _) = g.measure(battery_word(b.kind), 11.5, Weight::Regular, 400.0);
        let (pw, _) = g.measure(&pct_label(b), 16.0, Weight::Semibold, 200.0);
        return (20.0 + 40.0 + 14.0 + tw.max(sw).max(64.0) + 22.0 + pw + 10.0 + 26.0 + 22.0).clamp(260.0, NW - 40.0);
    }
    let dots = if s.n > 1 { dots_w(s.n) + 22.0 } else { 0.0 };
    (20.0 + 40.0 + 14.0 + tw.max(64.0) + 26.0 + dots).clamp(240.0, NW - 40.0)
}

fn dots_w(n: usize) -> f32 {
    n as f32 * 6.0 + (n - 1) as f32 * 6.0 + 12.0
}

impl Island {
    pub fn new(g: &Gfx, state: &UiState) -> Option<Self> {
        Self::with(g, shown_of(state))
    }

    /// Out with a low battery.
    pub fn new_battery(g: &Gfx, b: LowBattery) -> Option<Self> {
        Self::with(g, Shown { icon: String::new(), name: b.name.clone(), idx: 0, n: 1, bat: Some(b), mic: false, pin: None })
    }

    /// Out with a word about the microphone.
    pub fn new_mic(g: &Gfx, text: &str) -> Option<Self> {
        Self::with(g, Shown { icon: String::new(), name: text.into(), idx: 0, n: 1, bat: None, mic: true, pin: None })
    }

    /// Out with a switch a key flipped (`on`: where it is now; `note`: why
    /// it didn't move).
    pub fn new_pin(g: &Gfx, pin: Pin, on: bool, note: Option<&'static str>, state: &UiState) -> Option<Self> {
        let mut me = Self::with(g, pin_shown(pin, on, note, state, 0, 1))?;
        me.pin_state = Some(Box::new(state.clone()));
        me.aim_knob(on, note, false);
        Some(me)
    }

    fn with(g: &Gfx, cur: Shown) -> Option<Self> {
        let (rc, s) = rect_now();
        let mut win = UiWindow::new(
            g,
            &Spec { title: "aobs profile", rect: rc, topmost: true, no_activate: true, app_window: false, exclude_from_capture: true },
            s,
        )?;
        win.set_click_through(true);
        let w = open_w(g, &cur);
        let mut me = Self {
            win,
            open: Anim::new(0.0, 0.52, 0.66),
            appear: Anim::new(0.0, 0.18, 1.0),
            content: Anim::new(0.0, 0.3, 1.0),
            pop: Anim::new(0.0, 0.42, 0.5),
            knob: Anim::new(0.0, 0.34, 0.8),
            knob_to: None,
            pin_state: None,
            swap: Anim::new(1.0, 0.36, 0.9),
            dot: Anim::new(cur.idx as f32, 0.42, 0.72),
            width: Anim::new(w, 0.45, 0.8),
            cur,
            prev: None,
            close_at: Instant::now() + HOLD,
            dirty: true,
        };
        me.start();
        Some(me)
    }

    fn start(&mut self) {
        self.open.set(1.0);
        self.appear.set(1.0);
        self.content.set(1.0);
        self.pop = Anim::new(0.0, 0.42, 0.5);
        self.pop.set(1.0);
        let hold = if self.cur.bat.is_some() || self.cur.mic { HOLD_BATTERY } else { HOLD };
        self.close_at = Instant::now() + hold + Duration::from_millis(250);
        self.win.show(false);
        win::place_top(self.win.hwnd, true);
        self.dirty = true;
    }

    pub fn hwnd(&self) -> Hwnd {
        self.win.hwnd
    }

    /// The profile switched (again).
    pub fn show(&mut self, g: &Gfx, state: &UiState) {
        self.show_shown(g, shown_of(state));
    }

    /// A battery ran low (over whatever is out).
    pub fn show_battery(&mut self, g: &Gfx, b: LowBattery) {
        // Keeps the profile dots where they are for the way back.
        let next = Shown { icon: String::new(), name: b.name.clone(), idx: self.cur.idx, n: self.cur.n, bat: Some(b), mic: false, pin: None };
        self.show_shown(g, next);
    }

    /// The microphone's effect fell back (over whatever is out).
    pub fn show_mic(&mut self, g: &Gfx, text: &str) {
        let next = Shown { icon: String::new(), name: text.into(), idx: self.cur.idx, n: self.cur.n, bat: None, mic: true, pin: None };
        self.show_shown(g, next);
    }

    /// A key flipped a switch (over whatever is out).
    pub fn show_pin(&mut self, g: &Gfx, pin: Pin, on: bool, note: Option<&'static str>, state: &UiState) {
        // The same switch again while it's out: the knob just goes back.
        let again = self.cur.pin.as_ref().is_some_and(|p| p.pin == pin) && self.open.to > 0.5;
        self.pin_state = Some(Box::new(state.clone()));
        self.show_shown(g, pin_shown(pin, on, note, state, self.cur.idx, self.cur.n));
        self.aim_knob(on, note, again);
    }

    /// The knob starts where the switch was and goes where it is now.
    fn aim_knob(&mut self, on: bool, note: Option<&'static str>, again: bool) {
        let to = if on { 1.0 } else { 0.0 };
        if note.is_some() {
            self.knob = Anim::new(to, 0.34, 0.8);
            self.knob_to = None;
        } else if again {
            self.knob.set(to);
            self.knob_to = None;
        } else {
            self.knob = Anim::new(1.0 - to, 0.34, 0.8);
            self.knob_to = Some(to);
        }
        self.dirty = true;
    }

    fn show_shown(&mut self, g: &Gfx, next: Shown) {
        let folded = self.open.to < 0.5 || !self.win.is_visible();
        if folded {
            // Gone or going: open again where the cursor is now.
            let (rc, s) = rect_now();
            if rc != self.win.rect || s != self.win.scale {
                self.win.place(g, rc, s);
            }
            if self.open.v < 0.05 {
                // Coming out fresh: no swap, the dot starts where it is.
                self.prev = None;
                self.swap = Anim::new(1.0, 0.36, 0.9);
                self.width = Anim::new(open_w(g, &next), 0.45, 0.8);
                if next.n != self.cur.n {
                    self.dot = Anim::new(next.idx as f32, 0.42, 0.72);
                }
            } else if next != self.cur {
                self.prev = Some(self.cur.clone());
                self.swap = Anim::new(0.0, 0.36, 0.9);
                self.swap.set(1.0);
            }
        } else if next != self.cur {
            self.prev = Some(self.cur.clone());
            self.swap = Anim::new(0.0, 0.36, 0.9);
            self.swap.set(1.0);
        }
        if next.n != self.cur.n {
            self.dot = Anim::new(self.dot.v.min(next.n.saturating_sub(1) as f32), 0.42, 0.72);
        }
        self.dot.set(next.idx as f32);
        self.width.set(open_w(g, &next));
        self.cur = next;
        self.start();
    }

    /// Returns done when folded away and hidden.
    pub fn tick(&mut self, g: &Gfx, dt: f32) -> TickResult {
        let mut r = TickResult::default();
        let now = Instant::now();
        if now >= self.close_at && self.open.to > 0.5 {
            self.open.set(0.0);
            self.content.set(0.0);
        }
        if self.open.to < 0.5 && self.open.v < 0.08 {
            self.appear.set(0.0);
        }
        if let Some(to) = self.knob_to.filter(|_| self.content.v > 0.6 && self.open.v > 0.6) {
            self.knob.set(to);
            self.knob_to = None;
        }
        let mut moving = self.knob_to.is_some();
        moving |= self.knob.step(dt);
        moving |= self.open.step(dt);
        moving |= self.appear.step(dt);
        moving |= self.content.step(dt);
        moving |= self.pop.step(dt);
        moving |= self.swap.step(dt);
        moving |= self.dot.step(dt);
        moving |= self.width.step(dt);
        if (moving || self.dirty) && self.win.is_visible() {
            self.paint(g);
            self.dirty = false;
        }
        if self.open.to < 0.5 && self.appear.v <= 0.01 && !self.appear.moving() {
            self.win.hide();
            r.done = true;
        }
        r.animating = moving;
        r
    }

    /// When it next needs a tick while nothing moves (the fold).
    pub fn wake_at(&self) -> Option<Instant> {
        (self.open.to > 0.5).then_some(self.close_at)
    }

    fn island(&self) -> R {
        let o = self.open.v;
        let w = lerp(SHUT_W, self.width.v, o).max(1.0);
        let h = lerp(SHUT_H, OPEN_H, o).max(1.0);
        R::new(NW * 0.5 - w * 0.5, 0.0, w, h)
    }

    fn paint(&mut self, g: &Gfx) {
        let isl = self.island();
        let open = ramp(self.open.v, 0.0, 1.0);
        let appear = self.appear.c01();
        let content = self.content.c01() * ramp(self.open.v, 0.55, 0.95);
        let pop = self.pop.v;
        let swap = self.swap.c01();
        let dot = self.dot.v;
        let knob = self.knob.v;
        let cur = self.cur.clone();
        let prev = self.prev.clone();
        let st = self.pin_state.take();
        self.win.draw(g, |cv: &Canvas| paint(cv, isl, open, appear, content, pop, swap, dot, knob, &cur, prev.as_ref(), st.as_deref()));
        self.pin_state = st;
    }

    /// Debug (`--render-settings`): the island open, into a PNG.
    pub fn debug_snapshot(&mut self, g: &Gfx, t: f32, path: std::path::PathBuf) {
        let set = |a: &mut Anim, v: f32| *a = Anim::new(v, 0.3, 1.0);
        set(&mut self.open, t);
        set(&mut self.appear, 1.0);
        set(&mut self.content, 1.0);
        set(&mut self.pop, 1.0);
        set(&mut self.swap, 1.0);
        if let Some(to) = self.knob_to.take() {
            set(&mut self.knob, to);
        }
        self.win.snapshot = Some(path);
        self.paint(g);
    }
}

fn pin_shown(pin: Pin, on: bool, note: Option<&'static str>, state: &UiState, idx: usize, n: usize) -> Shown {
    Shown { icon: String::new(), name: pin.label(state), idx, n, bat: None, mic: false, pin: Some(PinShown { pin, on, note }) }
}

#[allow(clippy::too_many_arguments)]
fn paint(cv: &Canvas, isl: R, open: f32, appear: f32, content: f32, pop: f32, swap: f32, dot: f32, knob: f32, cur: &Shown, prev: Option<&Shown>, st: Option<&UiState>) {
    cv.push_layer(appear, None);
    if open > 0.05 {
        cv.push_layer(open.min(1.0), None);
        cv.shadow(R::new(isl.x + 8.0, isl.y - 10.0, isl.w - 16.0, isl.h + 8.0), isl.h * 0.5, 18.0, 5.0, 0.55);
        cv.pop_layer();
    }
    let Some(geom) = crate::notch::notch_path(cv, isl) else {
        cv.pop_layer();
        return;
    };
    cv.fill_path(&geom, rgba(0.03, 0.03, 0.04, 0.985));
    cv.stroke_path(&geom, rgba(1.0, 1.0, 1.0, 0.07), 1.0);

    if content > 0.005 {
        cv.push_clip_path(&geom);
        let tint_of = |s: &Shown| match &s.pin {
            Some(p) => p.pin.tint(),
            None if s.bat.is_some() || s.mic => widgets::tint::LOW,
            None => widgets::profile_tint(&s.icon),
        };
        let tint = tint_of(cur);
        // The profile's colour glowing up from behind its icon.
        let (gx, gy) = (isl.x + 40.0, isl.cy() + 4.0);
        let stops = [(0.0, gfx::with_a(tint, 0.32 * content)), (0.45, gfx::with_a(tint, 0.12 * content)), (1.0, gfx::with_a(tint, 0.0))];
        let glow = cv.rad(gx, gy, 170.0, 80.0, &stops);
        cv.fill_ellipse_with(gx, gy, 170.0, 80.0, &glow);

        let cy = isl.cy() + 2.0;
        // Icon: pops in (springy scale), crossfades on a swap.
        let well = R::new(isl.x + 20.0, cy - 20.0, 40.0, 40.0);
        let s = lerp(0.55, 1.0, pop) * lerp(0.9, 1.0, content);
        let draw_icon = |sh: &Shown, a: f32, s: f32| {
            if a <= 0.005 {
                return;
            }
            cv.push_layer(a, None);
            cv.push_transform(gfx::scale_around(s, well.cx(), well.cy(), 0.0, 0.0));
            if let Some(p) = &sh.pin {
                // The tray's own icon (well and all), grown to the island's size.
                let small = R::new(well.cx() - 14.0, well.cy() - 14.0, 28.0, 28.0);
                cv.push_transform(gfx::scale_around(well.w / small.w, well.cx(), well.cy(), 0.0, 0.0));
                p.pin.draw_icon(cv, small, st.unwrap_or(&UiState::default()));
                cv.pop_transform();
                cv.pop_transform();
                cv.pop_layer();
                return;
            }
            cv.fill_rrect(well, 13.0, tint_of(sh));
            cv.push_transform(gfx::scale_around(1.15, well.cx(), well.cy(), 0.0, 0.0));
            match &sh.bat {
                Some(b) => {
                    use crate::devices::Kind;
                    match b.kind {
                        Kind::Keyboard => widgets::glyph_keyboard(cv, well),
                        Kind::Mouse => widgets::glyph_mouse(cv, well),
                        _ => widgets::glyph_headphones(cv, well),
                    }
                }
                None if sh.mic => widgets::glyph_mic(cv, well),
                None => widgets::glyph_profile(cv, well, &sh.icon),
            }
            cv.pop_transform();
            cv.pop_transform();
            cv.pop_layer();
        };
        if let Some(p) = prev.filter(|_| swap < 1.0) {
            draw_icon(p, content * (1.0 - swap), lerp(1.0, 0.7, swap));
        }
        draw_icon(cur, content * if prev.is_some() { swap } else { 1.0 }, s * if prev.is_some() { lerp(0.7, 1.0, swap) } else { 1.0 });

        // Text: "Профиль" over the name; the name slides up into place.
        let tx = well.right() + 14.0;
        let right_w = |s: &Shown| match &s.bat {
            None if s.pin.is_some() => SWITCH_W + 20.0,
            Some(b) => cv.measure(&pct_label(b), 16.0, Weight::Semibold) + 10.0 + 26.0 + 14.0,
            None if s.n > 1 && !s.mic => dots_w(s.n) + 16.0,
            None => 0.0,
        };
        let rise = (1.0 - content) * 8.0;
        let name_y = cy - 2.0 + rise;
        // One side's words: the small line over the name, sliding by `dy`.
        // `small_a`: the small line's own opacity (it stays put between
        // two profiles: both say "Профиль").
        let words = |s: &Shown, a: f32, dy: f32, small_a: f32, small_dy: f32| {
            let tw = isl.right() - 20.0 - right_w(s) - tx;
            if small_a > 0.005 {
                let small = match &s.pin {
                    Some(p) => p.small(),
                    None if s.mic => tr("Микрофон"),
                    None => s.bat.as_ref().map_or(tr("Профиль"), |b| battery_word(b.kind)),
                };
                cv.text(small, R::new(tx, cy - 19.0 + rise * 0.5 + small_dy, tw, 16.0), 11.5, Weight::Regular, gfx::with_a(theme::TEXT3, small_a), Align::Left);
            }
            if a <= 0.005 {
                return;
            }
            cv.text(&s.name, R::new(tx, name_y + dy, tw, 22.0), 16.0, Weight::Semibold, gfx::with_a(theme::TEXT, a), Align::Left);
            // The charge, red, by an emptying battery.
            if let Some(b) = &s.bat {
                let bx = isl.right() - 20.0 - 26.0;
                let label = pct_label(b);
                let lw = cv.measure(&label, 16.0, Weight::Semibold);
                cv.text(&label, R::new(bx - 10.0 - lw, cy - 11.0 + dy, lw + 2.0, 22.0), 16.0, Weight::Semibold, gfx::with_a(gfx::mix(widgets::tint::LOW, theme::WHITE, 0.25), a), Align::Right);
                cv.push_layer(a, None);
                widgets::battery(cv, bx, cy + dy, b.pct, false, gfx::mix(widgets::tint::LOW, theme::WHITE, 0.25));
                cv.pop_layer();
            }
        };
        match prev.filter(|_| swap < 1.0) {
            Some(p) if p.bat.is_none() && cur.bat.is_none() && !p.mic && !cur.mic && p.pin.is_none() && cur.pin.is_none() => {
                words(p, content * (1.0 - swap), -10.0 * swap, 0.0, 0.0);
                words(cur, content * swap, 10.0 * (1.0 - swap), content, 0.0);
            }
            Some(p) => {
                words(p, content * (1.0 - swap), -10.0 * swap, content * (1.0 - swap), -10.0 * swap);
                words(cur, content * swap, 10.0 * (1.0 - swap), content * swap, 10.0 * (1.0 - swap));
            }
            None => words(cur, content, 0.0, content, 0.0),
        }

        // Which of how many: dots; the lit one is a pill in the profile's
        // colour that flows over from the last one (each dot widens as the
        // pill passes it, so the row keeps its length).
        // A flipped switch: its knob slides over (still, when it couldn't).
        if let Some(p) = &cur.pin {
            let a = content * if prev.is_some() { swap } else { 1.0 };
            cv.push_layer(a * if p.note.is_some() { 0.45 } else { 1.0 }, None);
            draw_switch(cv, isl.right() - 20.0 - SWITCH_W, cy, knob, 0.0, false);
            cv.pop_layer();
        }
        if cur.n > 1 && cur.bat.is_none() && !cur.mic && cur.pin.is_none() {
            let mut x = isl.right() - 20.0 - dots_w(cur.n);
            let lit_c = gfx::mix(tint, theme::WHITE, 0.3);
            for i in 0..cur.n {
                let lit = (1.0 - (i as f32 - dot).abs()).clamp(0.0, 1.0);
                let w = 6.0 + 12.0 * lit;
                let c = gfx::mix(rgba(1.0, 1.0, 1.0, 0.22), lit_c, lit);
                cv.fill_rrect(R::new(x, cy - 3.0, w, 6.0), 3.0, gfx::with_a(c, c.a * content));
                x += w + 6.0;
            }
        }
        cv.pop_layer();
    }
    cv.pop_layer();
}
