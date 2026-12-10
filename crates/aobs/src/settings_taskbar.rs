//! The "Таскбар" page: the taskbar's look per situation (see
//! `taskbar`), each one's editor with a live picture, apps with their own
//! look and windows that don't count.

use super::micpage::{note, row_hover, texts};
use super::*;
use crate::config::{TaskbarCfg, TbLook, TbRule};
use crate::i18n::tr;
use crate::taskbar::{self as tb, Kind, ACCENTS, STATES};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TbHit {
    /// The row on the main page.
    Open,
    /// aobs paints the taskbar.
    On,
    CloseTtb,
    /// A situation: open its editor.
    State(u8),
    /// "Не считать окнами": open that list.
    Ignore,
    /// Editor: the situation has its own look.
    Enabled,
    Accent(u8),
    Swatch(u8),
    /// The colour square (saturation × brightness).
    Sv,
    Hue,
    Alpha,
    Peek,
    Line,
    /// An app's own look: open its editor.
    Rule(u8),
    AddRule,
    /// An app of the list (index into the settings' app rows).
    PickApp(u16),
    RemoveRule,
    /// An app in "Не считать окнами".
    IgnoreApp(u16),
}

/// A page sliding in over the taskbar page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TbView {
    /// A situation's look, or one of its app rules'.
    Edit(u8, Option<u16>),
    /// Apps to give their own look in this situation.
    Pick(u8),
    /// Windows that don't count.
    Ignore,
}

pub struct Layer {
    pub view: TbView,
    pub t: Anim,
    pub scroll: Anim,
    pub content_h: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drag {
    Sv,
    Hue,
    Alpha,
}

/// Where the colour picker was last painted.
#[derive(Clone, Copy, Default)]
pub struct Layout {
    pub sv: R,
    pub hue: R,
    pub alpha: R,
}

pub struct TbUi {
    pub on: Anim,
    pub stack: Vec<Layer>,
    /// The open editor's switches and effect.
    pub enabled: Anim,
    pub peek: Anim,
    pub line: Anim,
    pub accent: Anim,
    /// The colour block shows (solid / acrylic), and its density row (acrylic).
    pub col_t: Anim,
    pub alpha_t: Anim,
    /// The colour picker in HSV 0..1, for the editor `hl_for` (kept apart:
    /// greys have no hue, black no saturation).
    pub hue: f32,
    pub sat: f32,
    pub val: f32,
    hl_for: Option<(u8, Option<u16>)>,
    pub drag: Option<Drag>,
    pub draft: Option<TaskbarCfg>,
    pub layout: Layout,
    /// The look shown on the taskbars while an editor is open.
    previewing: Option<(usize, Option<usize>)>,
    pub out: Vec<UiAction>,
}

/// Colours to pick from: black, white, graphite and a few bright ones.
const SWATCHES: [u32; 10] = [0x000000, 0xFFFFFF, 0x2C2C2E, 0x0A84FF, 0x5E5CE6, 0xBF5AF2, 0xFF375F, 0xFF453A, 0xFF9F0A, 0x30D158];

fn sw(on: bool) -> Anim {
    Anim::new(if on { 1.0 } else { 0.0 }, 0.34, 0.8)
}

fn hue_rgb(h: f32) -> [f32; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    match h as i32 {
        0 => [1.0, x, 0.0],
        1 => [x, 1.0, 0.0],
        2 => [0.0, 1.0, x],
        3 => [0.0, x, 1.0],
        4 => [x, 0.0, 1.0],
        _ => [1.0, 0.0, x],
    }
}

/// Hue, saturation, brightness → RGB bytes.
fn hsv_to_rgb(h: f32, sat: f32, v: f32) -> [u8; 3] {
    let c = hue_rgb(h);
    let (sat, v) = (sat.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    c.map(|x| ((v * (1.0 - sat + sat * x)).clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The other way; `None` hue for greys.
fn rgb_to_hsv(rgb: [u8; 3]) -> (Option<f32>, f32, f32) {
    let [r, g, b] = rgb.map(|x| x as f32 / 255.0);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let d = mx - mn;
    let sat = if mx > 0.0 { d / mx } else { 0.0 };
    if d < 0.004 {
        return (None, sat, mx);
    }
    let h = if mx == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if mx == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } / 6.0;
    (Some(h), sat, mx)
}

/// The colour block is there for these effects; density only for acrylic.
fn has_color(accent: &str) -> bool {
    matches!(accent, "opaque" | "acrylic")
}

/// 0..1 along `r` with room for the knob at both ends.
fn frac(r: R, x: f32, pad: f32) -> f32 {
    ((x - r.x - pad) / (r.w - pad * 2.0)).clamp(0.0, 1.0)
}

const BAR_PAD: f32 = 12.0;

impl TbUi {
    pub fn new(state: &UiState) -> Self {
        Self {
            on: sw(state.taskbar.on),
            stack: Vec::new(),
            enabled: sw(false),
            peek: sw(false),
            line: sw(false),
            accent: Anim::new(2.0, 0.38, 0.78),
            col_t: sw(false),
            alpha_t: sw(false),
            hue: 0.6,
            sat: 1.0,
            val: 1.0,
            hl_for: None,
            drag: None,
            draft: None,
            layout: Layout::default(),
            previewing: None,
            out: Vec::new(),
        }
    }

    pub fn cfg(&self, state: &UiState) -> TaskbarCfg {
        self.draft.clone().unwrap_or_else(|| state.taskbar.clone())
    }

    /// The live layer on top (None: the taskbar page itself).
    pub fn top(&self) -> Option<TbView> {
        self.stack.iter().rev().find(|l| l.t.to > 0.5).map(|l| l.view)
    }

    pub fn top_live(&self) -> bool {
        self.top().is_some()
    }

    fn editing(&self) -> Option<(u8, Option<u16>)> {
        match self.top() {
            Some(TbView::Edit(i, r)) => Some((i, r)),
            _ => None,
        }
    }

    pub fn push(&mut self, view: TbView) {
        let mut t = Anim::new(0.0, 0.36, 0.9);
        t.set(1.0);
        self.stack.push(Layer { view, t, scroll: Anim::new(0.0, 0.3, 1.0), content_h: 0.0 });
    }

    /// Back one layer.
    pub fn pop(&mut self) {
        if let Some(l) = self.stack.iter_mut().rev().find(|l| l.t.to > 0.5) {
            l.t.set(0.0);
        }
        self.drag = None;
        self.draft = None;
    }

    /// Leaving the page / closing the window: no layers, no preview.
    pub fn reset(&mut self) {
        for l in &mut self.stack {
            l.t.set(0.0);
        }
        self.drag = None;
        self.draft = None;
    }

    pub fn scroll_top(&mut self, d: f32, vp_h: f32) {
        if let Some(l) = self.stack.iter_mut().rev().find(|l| l.t.to > 0.5) {
            let max = (l.content_h - vp_h).max(0.0);
            let to = (l.scroll.to - d * 90.0).clamp(0.0, max);
            l.scroll.set(to);
        }
    }

    fn look<'a>(c: &'a TaskbarCfg, at: (u8, Option<u16>)) -> Option<&'a TbLook> {
        c.look_at(at.0 as usize, at.1.map(|r| r as usize))
    }

    /// Follow the real state; returns whether anything moves.
    pub fn step(&mut self, dt: f32, state: &UiState, ix: &Interact<Hit>, page_open: bool) -> bool {
        let c = self.cfg(state);
        if !ix.is_pressed(Hit::Tb(TbHit::On)) {
            self.on.set_bool(c.on);
        }
        let at = self.editing();
        if let Some(l) = at.and_then(|a| Self::look(&c, a)) {
            if !ix.is_pressed(Hit::Tb(TbHit::Enabled)) {
                self.enabled.set_bool(l.on || at.is_some_and(|a| a.0 == 0 || a.1.is_some()));
            }
            if !ix.is_pressed(Hit::Tb(TbHit::Peek)) {
                self.peek.set_bool(l.peek);
            }
            if !ix.is_pressed(Hit::Tb(TbHit::Line)) {
                self.line.set_bool(l.line);
            }
            self.accent.set(tb::accent_index(&l.accent) as f32);
            self.col_t.set_bool(has_color(&l.accent));
            self.alpha_t.set_bool(l.accent == "acrylic");
            if self.hl_for != at {
                // Another editor: its switches jump, the picker follows its colour.
                self.enabled = sw(self.enabled.to > 0.5);
                self.peek = sw(l.peek);
                self.line = sw(l.line);
                self.accent = Anim::new(tb::accent_index(&l.accent) as f32, 0.38, 0.78);
                self.col_t = sw(has_color(&l.accent));
                self.alpha_t = sw(l.accent == "acrylic");
                let [r, g, b, _] = tb::parse_color(&l.color);
                self.follow([r, g, b]);
                self.hl_for = at;
            }
        }
        // Gone layers go.
        self.stack.retain(|l| l.t.to > 0.5 || l.t.v > 0.01);
        let want = if page_open { at.map(|(i, r)| (i as usize, r.map(|r| r as usize))) } else { None };
        if want != self.previewing {
            self.previewing = want;
            self.out.push(UiAction::TaskbarPreview(want));
        }
        let mut moving = false;
        for a in [&mut self.on, &mut self.enabled, &mut self.peek, &mut self.line, &mut self.accent, &mut self.col_t, &mut self.alpha_t] {
            moving |= a.step(dt);
        }
        for l in &mut self.stack {
            moving |= l.t.step(dt);
            moving |= l.scroll.step(dt);
        }
        moving
    }

    /// The picker takes this colour (a grey keeps the hue it had).
    fn follow(&mut self, rgb: [u8; 3]) {
        let (h, sat, v) = rgb_to_hsv(rgb);
        if let Some(h) = h {
            self.hue = h;
        }
        if v > 0.004 {
            self.sat = sat;
        }
        self.val = v;
    }

    /// The picker was grabbed at (x, y).
    pub fn start_drag(&mut self, h: TbHit, x: f32, y: f32, state: &UiState) -> Option<UiAction> {
        let d = match h {
            TbHit::Sv => Drag::Sv,
            TbHit::Hue => Drag::Hue,
            TbHit::Alpha => Drag::Alpha,
            _ => return None,
        };
        let at = self.editing()?;
        let l = Self::look(&state.taskbar, at)?;
        if !has_color(&l.accent) || (d == Drag::Alpha && l.accent != "acrylic") {
            return None;
        }
        self.drag = Some(d);
        self.draft = Some(state.taskbar.clone());
        self.drag_to(x, y)
    }

    pub fn drag_to(&mut self, x: f32, y: f32) -> Option<UiAction> {
        let d = self.drag?;
        let at = self.editing()?;
        let mut c = self.draft.clone()?;
        let l = c.look_at_mut(at.0 as usize, at.1.map(|r| r as usize))?;
        let [mut r, mut g, mut b, mut a] = tb::parse_color(&l.color);
        match d {
            Drag::Sv | Drag::Hue => {
                if d == Drag::Sv {
                    let q = self.layout.sv;
                    self.sat = ((x - q.x) / q.w).clamp(0.0, 1.0);
                    self.val = 1.0 - ((y - q.y) / q.h).clamp(0.0, 1.0);
                } else {
                    self.hue = frac(self.layout.hue, x, BAR_PAD);
                    // Black or grey has no hue to see: moving it brings the colour in.
                    if self.sat < 0.05 || self.val < 0.05 {
                        (self.sat, self.val) = (1.0, 1.0);
                    }
                }
                [r, g, b] = hsv_to_rgb(self.hue, self.sat, self.val);
                if a == 0 {
                    a = 0x80;
                }
            }
            Drag::Alpha => a = (frac(self.layout.alpha, x, BAR_PAD) * 255.0).round() as u8,
        }
        l.color = tb::format_color([r, g, b, a]);
        if Some(&c) == self.draft.as_ref() {
            return None;
        }
        self.draft = Some(c.clone());
        Some(UiAction::SetTaskbar { cfg: c, save: false })
    }

    pub fn end_drag(&mut self) -> Option<UiAction> {
        self.drag.take()?;
        let c = self.draft.take()?;
        Some(UiAction::SetTaskbar { cfg: c, save: true })
    }

    pub fn on_click(&mut self, h: TbHit, state: &UiState, rows: &[Row]) -> Vec<UiAction> {
        let mut c = state.taskbar.clone();
        let set = |c: TaskbarCfg| vec![UiAction::SetTaskbar { cfg: c, save: true }];
        let at = self.editing();
        match h {
            TbHit::On => {
                c.on = !c.on;
                self.on.set_bool(c.on);
                set(c)
            }
            TbHit::CloseTtb => vec![UiAction::TaskbarCloseTtb],
            TbHit::State(i) => {
                self.push(TbView::Edit(i, None));
                vec![]
            }
            TbHit::Ignore => {
                self.push(TbView::Ignore);
                vec![]
            }
            TbHit::Rule(k) => {
                if let Some((i, None)) = at {
                    self.push(TbView::Edit(i, Some(k as u16)));
                }
                vec![]
            }
            TbHit::AddRule => {
                if let Some((i, None)) = at {
                    self.push(TbView::Pick(i));
                }
                vec![]
            }
            TbHit::PickApp(n) => {
                let Some(TbView::Pick(i)) = self.top() else { return vec![] };
                let Some(row) = rows.get(n as usize) else { return vec![] };
                let base = c.look(i as usize).clone();
                let exe = row.app.exe.to_lowercase();
                let rules = &mut c.look_mut(i as usize).rules;
                let k = match rules.iter().position(|r| r.app == exe) {
                    Some(k) => k,
                    None => {
                        rules.push(TbRule { app: exe, look: TbLook { on: true, rules: Vec::new(), ..base }, ..Default::default() });
                        rules.len() - 1
                    }
                };
                self.pop();
                self.push(TbView::Edit(i, Some(k as u16)));
                set(c)
            }
            TbHit::RemoveRule => {
                let Some((i, Some(k))) = at else { return vec![] };
                let rules = &mut c.look_mut(i as usize).rules;
                if (k as usize) < rules.len() {
                    rules.remove(k as usize);
                }
                self.pop();
                set(c)
            }
            TbHit::IgnoreApp(n) => {
                let Some(row) = rows.get(n as usize) else { return vec![] };
                let exe = row.app.exe.to_lowercase();
                if c.ignore_apps.iter().any(|x| x.eq_ignore_ascii_case(&exe)) {
                    c.ignore_apps.retain(|x| !x.eq_ignore_ascii_case(&exe));
                } else {
                    c.ignore_apps.push(exe);
                }
                set(c)
            }
            _ => {
                let Some(at) = at else { return vec![] };
                let Some(l) = c.look_at_mut(at.0 as usize, at.1.map(|r| r as usize)) else { return vec![] };
                match h {
                    TbHit::Enabled if at.0 != 0 && at.1.is_none() => {
                        l.on = !l.on;
                        self.enabled.set_bool(l.on);
                    }
                    TbHit::Accent(k) => {
                        l.accent = ACCENTS[k as usize % ACCENTS.len()].0.into();
                        self.accent.set(k as f32);
                    }
                    TbHit::Swatch(k) => {
                        let rgb = SWATCHES[k as usize % SWATCHES.len()];
                        let (r, g, b) = ((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
                        let mut a = tb::parse_color(&l.color)[3];
                        if a == 0 {
                            a = 0x80;
                        }
                        l.color = tb::format_color([r, g, b, a]);
                        self.follow([r, g, b]);
                    }
                    TbHit::Peek => {
                        l.peek = !l.peek;
                        self.peek.set_bool(l.peek);
                    }
                    TbHit::Line => {
                        l.line = !l.line;
                        self.line.set_bool(l.line);
                    }
                    _ => return vec![],
                }
                set(c)
            }
        }
    }

    /// Titles of the layers for the header, each with its opacity.
    pub fn titles(&self, state: &UiState, rows: &[Row]) -> Vec<(String, f32)> {
        let n = self.stack.len();
        (0..n)
            .map(|k| {
                let l = &self.stack[k];
                let above = self.stack.get(k + 1).map_or(0.0, |a| a.t.c01());
                (view_title(l.view, state, rows), l.t.c01() * (1.0 - above))
            })
            .collect()
    }
}

fn state_glyph(cv: &Canvas, r: R, i: usize) {
    let (tint, f): (gfx::Color, fn(&Canvas, R)) = match i {
        1 => (tint::WINDOW, widgets::glyph_window),
        2 => (tint::MAXIMIZED, widgets::glyph_maximized),
        3 => (tint::WINDOWS, widgets::glyph_windows),
        4 => (tint::SEARCH, widgets::glyph_search),
        5 => (tint::TASKVIEW, widgets::glyph_taskview),
        6 => (tint::SAVER, widgets::glyph_saver),
        _ => (tint::DESKTOP, widgets::glyph_desktop),
    };
    f(cv, row_well(cv, r, tint));
}

fn app_name(exe: &str, rows: &[Row]) -> String {
    rows.iter().find(|r| r.app.exe.eq_ignore_ascii_case(exe)).map(|r| r.app.name.clone()).unwrap_or_else(|| apps::pretty_exe(exe))
}

fn rule_name(r: &TbRule, rows: &[Row]) -> String {
    if !r.app.is_empty() {
        app_name(&r.app, rows)
    } else if !r.class.is_empty() {
        tf!("Класс {}", r.class)
    } else {
        crate::i18n::quoted(&r.title)
    }
}

fn view_title(v: TbView, state: &UiState, rows: &[Row]) -> String {
    match v {
        TbView::Edit(i, Some(k)) => state.taskbar.look(i as usize).rules.get(k as usize).map(|r| rule_name(r, rows)).unwrap_or_default(),
        TbView::Edit(i, None) => tr(STATES[i as usize % STATES.len()]).to_string(),
        TbView::Pick(_) => tr("Добавить приложение").into(),
        TbView::Ignore => tr("Не считать окнами").into(),
    }
}

/// An app's icon (or its first letter) in the row's icon spot.
fn app_icon(cv: &Canvas, rr: R, exe: &str, rows: &[Row]) {
    let ir = R::new(rr.x + widgets::ICON_X, rr.cy() - 14.0, 28.0, 28.0);
    let row = rows.iter().find(|r| r.app.exe.eq_ignore_ascii_case(exe));
    match row.and_then(|r| r.icon.as_ref()) {
        Some(b) => cv.image(b, ir, 1.0),
        None => {
            cv.fill_rrect_accent(ir, 8.0, 0.85);
            let name = row.map(|r| r.app.name.clone()).unwrap_or_else(|| apps::pretty_exe(exe));
            let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            cv.text(&letter, ir, 14.0, Weight::Semibold, theme::WHITE, Align::Center);
        }
    }
}

/// A button on the right of a row; returns its width.
#[allow(clippy::too_many_arguments)]
fn row_button(cv: &Canvas, ix: &mut Interact<Hit>, row: R, label: &str, h: TbHit, right: f32, live: bool, vp: R) -> f32 {
    let bw = cv.measure(label, 13.0, Weight::Semibold) + 28.0;
    let br = R::new(right - bw, row.cy() - 16.0, bw, 32.0);
    let hh = Hit::Tb(h);
    let (bh, bp) = (ix.hover_v(hh), ix.press_v(hh).max(0.0));
    cv.begin_anim(br.inset(-2.0, -2.0), 1.0 - 0.04 * bp, br.cx(), br.cy(), 0.0, 0.0, 1.0);
    cv.fill_rrect_accent(br, 16.0, 1.0);
    cv.fill_rrect(br, 16.0, rgba(1.0, 1.0, 1.0, 0.10 * bh));
    cv.text(label, br, 13.0, Weight::Semibold, theme::WHITE, Align::Center);
    cv.end_anim();
    if live {
        ix.hit(br.intersect(&vp), hh);
    }
    bw
}

/// A switch row: hover, glyph (drawn by `glyph`), texts, switch, pin.
#[allow(clippy::too_many_arguments)]
fn switch_row(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, grp: R, r: R, h: TbHit, v: f32, title: &str, sub: &str, pin: Option<Pin>, vp: R, live: bool, glyph: impl FnOnce(&Canvas, R)) {
    let hh = Hit::Tb(h);
    row_hover(cv, ix, grp, r, hh);
    glyph(cv, r);
    texts(cv, r, title, sub, SWITCH_W + PIN_ROOM, theme::TEXT3);
    draw_switch(cv, r.right() - SWITCH_W - 16.0, r.cy(), v, ix.press_v(hh).max(0.0), false);
    if live {
        ix.hit(r.intersect(&vp), hh);
    }
    if let Some(p) = pin {
        pin_btn(cv, ix, r, hh, p, state, vp, live);
    }
}

/// A row that opens something (chevron).
#[allow(clippy::too_many_arguments)]
fn nav_row(cv: &Canvas, ix: &mut Interact<Hit>, grp: R, r: R, h: TbHit, title: &str, sub: &str, sub_c: gfx::Color, vp: R, live: bool) {
    let hh = Hit::Tb(h);
    row_hover(cv, ix, grp, r, hh);
    if sub.is_empty() {
        let tx = r.x + TEXT_X;
        cv.text(title, R::new(tx, r.y, r.right() - 44.0 - tx, r.h), 15.0, Weight::Regular, theme::TEXT, Align::Left);
    } else {
        texts(cv, r, title, sub, 44.0, sub_c);
    }
    draw_chevron(cv, r.right() - 24.0, r.cy(), theme::TEXT3);
    if live {
        ix.hit(r.intersect(&vp), hh);
    }
}

fn now_label(state: &UiState) -> Option<String> {
    let (i, rule) = state.tb_view.now?;
    let s = tr(STATES.get(i as usize)?).to_lowercase();
    Some(match rule.and_then(|k| state.taskbar.look(i as usize).rules.get(k as usize)) {
        Some(r) => format!("{s} · {}", if r.app.is_empty() { tr("правило").into() } else { apps::pretty_exe(&r.app) }),
        None => s,
    })
}

/// The row on the main page.
pub fn main_row(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, grp: R, r: R, vp: R, live: bool) {
    let h = Hit::Tb(TbHit::Open);
    row_hover(cv, ix, grp, r, h);
    widgets::glyph_taskbar(cv, row_well(cv, r, tint::TASKBAR));
    let c = &state.taskbar;
    let sub = if !c.on {
        tr("Прозрачность, размытие, акрил").to_string()
    } else if state.tb_view.kind == Kind::Xaml {
        tr("Эта Windows не даёт его менять").to_string()
    } else {
        match now_label(state) {
            Some(n) => format!("{} · {n}", tb::summary(c.look(state.tb_view.now.map_or(0, |n| n.0 as usize)))),
            None => tr("Включено").to_string(),
        }
    };
    let warn = c.on && state.tb_view.kind == Kind::Xaml;
    texts(cv, r, tr("Таскбар"), &sub, 40.0, if warn { theme::RED } else { theme::TEXT3 });
    draw_chevron(cv, r.right() - 24.0, r.cy(), theme::TEXT3);
    if live {
        ix.hit(r.intersect(&vp), h);
    }
}

/// The taskbar page; returns where it ends.
#[allow(clippy::too_many_arguments)]
pub fn page(cv: &Canvas, ix: &mut Interact<Hit>, tu: &TbUi, state: &UiState, x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let c = tu.cfg(state);
    let v = &state.tb_view;
    let mut y = y0;
    cv.text(tr("Таскбар"), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
    y += 46.0;
    let intro = tr("Свой таскбар в каждой ситуации.");
    let (_, ih) = cv.g.measure(intro, 13.5, Weight::Regular, w);
    cv.para(intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
    y += ih + 18.0;

    // ---- on, and TranslucentTB to close if it runs (they'd fight)
    let rows = 1 + v.ttb_running as usize;
    let grp = R::new(x, y, w, ROW * rows as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    let r0 = R::new(x, y, w, ROW);
    let (status, warn) = if !c.on {
        (tr("Выключено — как в Windows").to_string(), false)
    } else if v.kind == Kind::Xaml {
        (tr("Эта Windows 11 не даёт его менять").to_string(), true)
    } else {
        (now_label(state).map_or(tr("Включено").to_string(), |n| tf!("Сейчас: {}", n)), false)
    };
    let hh = Hit::Tb(TbHit::On);
    row_hover(cv, ix, grp, r0, hh);
    widgets::glyph_taskbar(cv, row_well(cv, r0, tint::TASKBAR));
    texts(cv, r0, tr("Своё оформление"), &status, SWITCH_W + PIN_ROOM, if warn { theme::RED } else { theme::TEXT3 });
    draw_switch(cv, r0.right() - SWITCH_W - 16.0, r0.cy(), tu.on.v, ix.press_v(hh).max(0.0), false);
    if live {
        ix.hit(r0.intersect(&vp), hh);
    }
    pin_btn(cv, ix, r0, hh, Pin::Taskbar, state, vp, live);
    y += ROW;
    if v.ttb_running {
        let rr = R::new(x, y, w, ROW);
        row_sep(cv, rr);
        widgets::glyph_power(cv, row_well(cv, rr, tint::LOW));
        let bw = row_button(cv, ix, rr, tr("Закрыть"), TbHit::CloseTtb, rr.right() - 16.0, live, vp);
        texts(cv, rr, tr("Запущен TranslucentTB"), tr("Закроется и уйдёт из автозапуска"), bw + 26.0, theme::TEXT3);
        y += ROW;
    }
    y += 26.0;

    // ---- situations
    section(cv, tr("КОГДА"), x, y, w, None);
    y += 26.0;
    let grp = R::new(x, y, w, ROW * STATES.len() as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    let now = if c.on { v.now.map(|n| n.0 as usize) } else { None };
    for (i, name) in STATES.iter().enumerate() {
        let rr = R::new(x, y, w, ROW);
        if i > 0 {
            row_sep(cv, rr);
        }
        state_glyph(cv, rr, i);
        let l = c.look(i);
        let mut sub = if i > 0 && !l.on { tr("Не меняет таскбар").to_string() } else { tb::summary(l) };
        if !l.rules.is_empty() && (i > 0 && l.on) {
            sub.push_str(&format!(" · {} {}", l.rules.len(), plural(l.rules.len(), "правило", "правила", "правил")));
        }
        nav_row(cv, ix, grp, rr, TbHit::State(i as u8), tr(name), &sub, theme::TEXT3, vp, live);
        if now == Some(i) {
            // A dot for "right now", left of the chevron.
            cv.fill_circle(rr.right() - 44.0, rr.cy(), 3.5, theme::ACCENT);
        }
        y += ROW;
    }
    y += 10.0;
    y += note(cv, tr("Ниже в списке — главнее."), x, y, w);
    y += 22.0;

    // ---- windows that don't count
    section(cv, tr("ИСКЛЮЧЕНИЯ"), x, y, w, None);
    y += 26.0;
    let rr = R::new(x, y, w, ROW);
    cv.fill_rrect(rr, 16.0, theme::CELL);
    widgets::glyph_ignore(cv, row_well(cv, rr, tint::IGNORE));
    let n = c.ignore_apps.len() + c.ignore_classes.len() + c.ignore_titles.len();
    let sub = match c.ignore_apps.first() {
        _ if n == 0 => tr("Нет##none").to_string(),
        Some(e) if n == 1 => apps::pretty_exe(e),
        Some(e) => tf!("{} и ещё {}", apps::pretty_exe(e), n - 1),
        None => format!("{n} {}", plural(n, "правило", "правила", "правил")),
    };
    nav_row(cv, ix, rr, rr, TbHit::Ignore, tr("Не считать окнами"), &sub, theme::TEXT3, vp, live);
    y += ROW + 10.0;
    y += note(cv, tr("Их окна не меняют вид таскбара."), x, y, w);
    y + 4.0
}

// ------------------------------------------------------------ pictures --

/// A slice of desktop with the taskbar along its bottom, drawn the way
/// the look would make it. `detail`: icons and the clock.
pub fn mock(cv: &Canvas, r: R, rad: f32, l: &TbLook, win11: bool, detail: bool) {
    cv.push_layer(1.0, Some((r, rad)));
    // Wallpaper: deep blue to violet to warm, two soft lights.
    let bg = cv.lin((r.x, r.y), (r.right(), r.bottom()), &[(0.0, gfx::hex(0x1b3a8c, 1.0)), (0.55, gfx::hex(0x6d3fa3, 1.0)), (1.0, gfx::hex(0xe07a4c, 1.0))]);
    cv.fill_rrect_with(r, 0.0, &bg);
    let glow = |cx: f32, cy: f32, rr: f32, c: u32, a: f32| {
        let b = cv.rad(cx, cy, rr, rr, &[(0.0, gfx::hex(c, a)), (1.0, gfx::hex(c, 0.0))]);
        cv.fill_ellipse_with(cx, cy, rr, rr, &b);
    };
    glow(r.x + r.w * 0.22, r.bottom() - r.h * 0.12, r.w * 0.30, 0xffd166, 0.75);
    glow(r.x + r.w * 0.80, r.y + r.h * 0.25, r.w * 0.28, 0x4cc9f0, 0.55);
    glow(r.x + r.w * 0.62, r.bottom(), r.w * 0.18, 0xff4d8d, 0.7);

    let bh = if detail { 30.0 } else { (r.h * 0.30).round() };
    let bar = R::new(r.x, r.bottom() - bh, r.w, bh);
    let [cr, cg, cb, ca] = tb::parse_color(&l.color);
    let col = |a: f32| rgba(cr as f32 / 255.0, cg as f32 / 255.0, cb as f32 / 255.0, a);
    let a = ca as f32 / 255.0;
    // What's behind the bar, smoothed (blur / acrylic).
    let frost = |cv: &Canvas| {
        let b = cv.lin((bar.x, bar.cy()), (bar.right(), bar.cy()), &[(0.0, gfx::hex(0x8a6a8c, 1.0)), (0.5, gfx::hex(0x9a5a8a, 1.0)), (1.0, gfx::hex(0xd47e5c, 1.0))]);
        cv.fill_rrect_with(bar, 0.0, &b);
        cv.fill_rect(bar, rgba(1.0, 1.0, 1.0, 0.05));
    };
    match l.accent.as_str() {
        "normal" => cv.fill_rect(bar, rgba(0.12, 0.12, 0.13, 0.96)),
        "opaque" => cv.fill_rect(bar, col(1.0)),
        "clear" => {}
        "blur" => frost(cv),
        _ => {
            frost(cv);
            cv.fill_rect(bar, rgba(0.08, 0.08, 0.10, 0.28));
            for k in 0..((bar.w / 7.0) as i32) {
                // A little grain, as acrylic has.
                let fx = bar.x + 3.5 + k as f32 * 7.0;
                let fy = bar.y + 2.0 + ((k * 37) % 11) as f32 / 11.0 * (bar.h - 4.0);
                cv.fill_rect(R::new(fx, fy, 1.0, 1.0), rgba(1.0, 1.0, 1.0, 0.10));
            }
            cv.fill_rect(bar, col(a.max(0.004)));
        }
    }
    if win11 && l.line {
        cv.fill_rect(R::new(bar.x, bar.y, bar.w, 1.0), rgba(1.0, 1.0, 1.0, 0.22));
    }
    // Start, a few apps, the clock.
    let s = (bh * 0.42).clamp(5.0, 13.0);
    let ink = rgba(1.0, 1.0, 1.0, 0.9);
    let mut ix0 = if win11 { bar.cx() - s * 4.0 } else { bar.x + s * 0.9 };
    let g = s * 0.12;
    let q = (s - g) * 0.5;
    for (i, j) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        cv.fill_rect(R::new(ix0 + i * (q + g), bar.cy() - s * 0.5 + j * (q + g), q, q), if win11 { gfx::hex(0x4cc2ff, 1.0) } else { ink });
    }
    ix0 += s * 2.0;
    for (k, c) in [0x5fa8ff_u32, 0xffc94d, 0x9b7bff].iter().enumerate() {
        let tile = R::new(ix0 + k as f32 * s * 1.8, bar.cy() - s * 0.5, s, s);
        cv.fill_rrect(tile, s * 0.22, gfx::hex(*c, 0.95));
        if detail && k == 0 {
            cv.fill_rrect(R::new(tile.x + s * 0.2, bar.bottom() - 2.5, s * 0.6, 2.0), 1.0, rgba(1.0, 1.0, 1.0, 0.7));
        }
    }
    let right = if !win11 && l.peek { bar.right() - 7.0 } else { bar.right() - 4.0 };
    if detail {
        cv.text("12:30", R::new(right - 52.0, bar.y, 46.0, bar.h), 11.0, Weight::Regular, ink, Align::Right);
    }
    if !win11 && l.peek {
        cv.fill_rect(R::new(bar.right() - 5.0, bar.y + bh * 0.18, 1.0, bh * 0.64), rgba(1.0, 1.0, 1.0, 0.45));
    }
    cv.pop_layer();
    cv.stroke_rrect(r.inset(0.5, 0.5), (rad - 0.5).max(0.0), rgba(1.0, 1.0, 1.0, 0.10), 1.0);
}

/// A horizontal bar of the picker: the rainbow (hue) or density.
fn bar_knob(cv: &Canvas, r: R, t: f32, fill: gfx::Color, hover: f32, press: f32) {
    let k = r.x + BAR_PAD + (r.w - BAR_PAD * 2.0) * t.clamp(0.0, 1.0);
    let rad = r.h * 0.5 + 1.0 + 1.5 * hover - 1.0 * press;
    cv.fill_circle(k, r.cy() + 1.0, rad + 1.0, rgba(0.0, 0.0, 0.0, 0.25));
    cv.fill_circle(k, r.cy(), rad, theme::WHITE);
    cv.fill_circle(k, r.cy(), rad - 3.0, fill);
}

fn hue_bar(cv: &Canvas, r: R) {
    let stops: Vec<(f32, gfx::Color)> = (0..=6)
        .map(|k| {
            let c = hue_rgb(k as f32 / 6.0);
            (k as f32 / 6.0, rgba(c[0], c[1], c[2], 1.0))
        })
        .collect();
    let b = cv.lin((r.x + BAR_PAD, r.cy()), (r.right() - BAR_PAD, r.cy()), &stops);
    cv.fill_rrect_with(r, r.h * 0.5, &b);
}

/// Checks under the colour going from none to full.
fn alpha_bar(cv: &Canvas, r: R, c: gfx::Color) {
    cv.push_layer(1.0, Some((r, r.h * 0.5)));
    cv.fill_rect(r, rgba(0.62, 0.62, 0.64, 1.0));
    let q = r.h / 4.0;
    for row in 0..4 {
        let mut k = row % 2;
        while r.x + k as f32 * q < r.right() {
            cv.fill_rect(R::new(r.x + k as f32 * q, r.y + row as f32 * q, q, q), rgba(0.38, 0.38, 0.40, 1.0));
            k += 2;
        }
    }
    let b = cv.lin((r.x + BAR_PAD, r.cy()), (r.right() - BAR_PAD, r.cy()), &[(0.0, gfx::Color { a: 0.0, ..c }), (1.0, c)]);
    cv.fill_rrect_with(r, 0.0, &b);
    cv.pop_layer();
}

/// Saturation left→right, brightness top→bottom, in the picked hue.
/// The three fills go square inside one rounded layer: rounded each, their
/// soft edges stacked and let the hue show through at the dark corners.
fn sv_square(cv: &Canvas, r: R, hue: f32) {
    let rad = 12.0;
    let h = hue_rgb(hue);
    cv.push_layer(1.0, Some((r, rad)));
    cv.fill_rect(r, rgba(h[0], h[1], h[2], 1.0));
    let white = cv.lin((r.x, r.cy()), (r.right(), r.cy()), &[(0.0, rgba(1.0, 1.0, 1.0, 1.0)), (1.0, rgba(1.0, 1.0, 1.0, 0.0))]);
    cv.fill_rrect_with(r, 0.0, &white);
    let black = cv.lin((r.cx(), r.y), (r.cx(), r.bottom()), &[(0.0, rgba(0.0, 0.0, 0.0, 0.0)), (1.0, rgba(0.0, 0.0, 0.0, 1.0))]);
    cv.fill_rrect_with(r, 0.0, &black);
    cv.pop_layer();
    cv.stroke_rrect(r.inset(0.5, 0.5), rad - 0.5, rgba(1.0, 1.0, 1.0, 0.10), 1.0);
}

// --------------------------------------------------------------- layers --

/// One layer's content from `y0`; returns where it ends and the sliders.
#[allow(clippy::too_many_arguments)]
pub fn layer(cv: &Canvas, ix: &mut Interact<Hit>, tu: &TbUi, view: TbView, state: &UiState, rows: &[Row], x: f32, y0: f32, w: f32, vp: R, live: bool) -> (f32, Layout) {
    match view {
        TbView::Edit(i, rule) => editor(cv, ix, tu, i, rule, state, rows, x, y0, w, vp, live),
        TbView::Pick(i) => (pick_apps(cv, ix, state, rows, i, x, y0, w, vp, live), Layout::default()),
        TbView::Ignore => (ignore_page(cv, ix, tu, state, rows, x, y0, w, vp, live), Layout::default()),
    }
}

#[allow(clippy::too_many_arguments)]
fn editor(cv: &Canvas, ix: &mut Interact<Hit>, tu: &TbUi, i: u8, rule: Option<u16>, state: &UiState, rows: &[Row], x: f32, y0: f32, w: f32, vp: R, live: bool) -> (f32, Layout) {
    let c = tu.cfg(state);
    let mut lay = Layout::default();
    let Some(l) = TbUi::look(&c, (i, rule)).cloned() else { return (y0, lay) };
    let v = &state.tb_view;
    let iu = i as usize;
    let mut y = y0;
    let title = view_title(TbView::Edit(i, rule), state, rows);
    cv.text(&title, R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
    y += 46.0;
    let intro = match (iu, rule) {
        (_, Some(_)) => tr("Когда это окно впереди."),
        (0, _) => tr("Окон нет или все свёрнуты."),
        (1, _) => tr("На экране есть окно, но не развёрнутое."),
        (2, _) => tr("Окно развёрнуто во весь экран."),
        (3, _) => tr("Пока открыто меню «Пуск»."),
        (4, _) => tr("Пока открыт поиск Windows."),
        (5, _) => tr("Пока открыто представление задач."),
        _ => tr("Пока включена экономия заряда."),
    };
    let (_, ih) = cv.g.measure(intro, 13.5, Weight::Regular, w);
    cv.para(intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
    y += ih + 16.0;

    // The picture, as the taskbar would look.
    let pic = R::new(x, y, w, 112.0);
    mock(cv, pic, 16.0, &l, v.win11, true);
    y += pic.h + 18.0;

    // ---- on (every situation but the desktop; rules are always on)
    let own = iu != 0 && rule.is_none();
    let edit_live = live && (!own || l.on);
    if own {
        let rr = R::new(x, y, w, ROW);
        cv.fill_rrect(rr, 16.0, theme::CELL);
        let sub = if l.on { tr("Таскбар меняется в этой ситуации") } else { tr("Выключено — пропускается") };
        switch_row(cv, ix, state, rr, rr, TbHit::Enabled, tu.enabled.v, tr("Свой вид"), sub, Some(Pin::TbState(i)), vp, live, |cv, r| state_glyph(cv, r, iu));
        y += ROW + 22.0;
    }
    cv.push_layer(if !own || l.on { 1.0 } else { 0.45 }, None);

    // ---- effect: five little pictures
    section(cv, tr("ЭФФЕКТ"), x, y, w, None);
    y += 26.0;
    let gap = 8.0;
    let tw = (w - gap * 4.0) / 5.0;
    let th = 54.0;
    let sel = tu.accent.v;
    for (k, (name, label)) in ACCENTS.iter().enumerate() {
        let cell = R::new(x + (tw + gap) * k as f32, y, tw, th);
        let h = Hit::Tb(TbHit::Accent(k as u8));
        let (hv, ps) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        let near = 1.0 - (sel - k as f32).abs().min(1.0);
        cv.push_transform(gfx::scale_around(1.0 + 0.03 * hv - 0.05 * ps, cell.cx(), cell.cy(), 0.0, 0.0));
        let mut t = TbLook { accent: (*name).into(), ..l.clone() };
        if t.accent != "normal" && tb::parse_color(&t.color)[3] == 0 && t.accent == "opaque" {
            t.color = "#202020FF".into();
        }
        mock(cv, cell, 12.0, &t, v.win11, false);
        cv.pop_transform();
        let col = gfx::mix(theme::TEXT2, theme::TEXT, (near + hv * 0.4).min(1.0));
        cv.text(tr(label), R::new(cell.x - 4.0, cell.bottom() + 5.0, cell.w + 8.0, 18.0), 12.0, if near > 0.5 { Weight::Semibold } else { Weight::Regular }, col, Align::Center);
        if edit_live {
            ix.hit(R::new(cell.x, cell.y, cell.w, th + 24.0).intersect(&vp), h);
        }
    }
    let ring = R::new(x + (tw + gap) * sel, y, tw, th).inset(-3.0, -3.0);
    cv.stroke_rrect(ring, 15.0, theme::ACCENT, 2.0);
    y += th + 24.0 + 18.0;
    if !v.win11 && l.accent == "blur" {
        // Nothing to say on 10; on 11 blur falls back to acrylic.
    }
    if v.win11 && l.accent == "blur" {
        y += note(cv, tr("На Windows 11 размытие рисуется акрилом."), x, y - 8.0, w) - 4.0;
    }

    // ---- colour: only for solid and acrylic (it slides open / shut)
    let show = tu.col_t.c01();
    if show > 0.002 {
        const SQ: f32 = 150.0;
        let [cr, cg, cb, ca] = tb::parse_color(&l.color);
        let acrylic = l.accent == "acrylic";
        let at = tu.alpha_t.c01();
        let card_h = 56.0 + SQ + 14.0 + 24.0 + 18.0 + ROW * at;
        let full = 26.0 + card_h + 22.0;
        let clip = R::new(x - 6.0, y, w + 12.0, full * show);
        cv.push_layer(show, Some((clip, 0.0)));
        let col_live = edit_live && tu.col_t.to > 0.5;
        let hv = clip.intersect(&vp);
        section(cv, tr("ЦВЕТ"), x, y, w, Some(&format!("#{cr:02X}{cg:02X}{cb:02X}")));
        let mut cy0 = y + 26.0;
        let grp = R::new(x, cy0, w, card_h);
        cv.fill_rrect(grp, 16.0, theme::CELL);
        // swatches
        let cur = ((cr as u32) << 16) | ((cg as u32) << 8) | cb as u32;
        let n = SWATCHES.len() as f32;
        let step = (w - 32.0) / n;
        for (k, rgb) in SWATCHES.iter().enumerate() {
            let cx = x + 16.0 + step * (k as f32 + 0.5);
            let cy = cy0 + 28.0;
            let h = Hit::Tb(TbHit::Swatch(k as u8));
            let rad = 11.0 + 1.5 * ix.hover_v(h);
            if *rgb == cur {
                cv.stroke_ellipse(cx, cy, rad + 4.0, rad + 4.0, theme::ACCENT, 2.0);
            }
            cv.fill_circle(cx, cy, rad, gfx::hex(*rgb, 1.0));
            cv.stroke_ellipse(cx, cy, rad, rad, rgba(1.0, 1.0, 1.0, 0.18), 1.0);
            if col_live {
                ix.hit(R::new(cx - step * 0.5, cy - 18.0, step, 36.0).intersect(&hv), h);
            }
        }
        cy0 += 56.0;
        // the square
        let sq = R::new(x + 16.0, cy0, w - 32.0, SQ);
        sv_square(cv, sq, tu.hue);
        let cur_c = rgba(cr as f32 / 255.0, cg as f32 / 255.0, cb as f32 / 255.0, 1.0);
        let svh = Hit::Tb(TbHit::Sv);
        let (kx, ky) = (sq.x + sq.w * tu.sat.clamp(0.0, 1.0), sq.y + sq.h * (1.0 - tu.val.clamp(0.0, 1.0)));
        let kr = 9.0 + 1.5 * ix.hover_v(svh) - 1.0 * ix.press_v(svh).max(0.0);
        cv.fill_circle(kx, ky + 1.0, kr + 1.5, rgba(0.0, 0.0, 0.0, 0.25));
        cv.fill_circle(kx, ky, kr, theme::WHITE);
        cv.fill_circle(kx, ky, kr - 3.0, cur_c);
        if col_live {
            ix.hit(sq.inset(-8.0, -8.0).intersect(&hv), svh);
        }
        lay.sv = sq;
        cy0 += SQ + 14.0;
        // the hue
        let hb = R::new(x + 16.0, cy0, w - 32.0, 24.0);
        hue_bar(cv, hb);
        let hh = Hit::Tb(TbHit::Hue);
        let hc = hue_rgb(tu.hue);
        bar_knob(cv, hb, tu.hue, rgba(hc[0], hc[1], hc[2], 1.0), ix.hover_v(hh), ix.press_v(hh).max(0.0));
        if col_live {
            ix.hit(hb.inset(-4.0, -8.0).intersect(&hv), hh);
        }
        lay.hue = hb;
        cy0 += 24.0 + 18.0;
        // density (acrylic)
        if at > 0.002 {
            let rr = R::new(x, cy0, w, ROW);
            cv.push_layer(at, Some((R::new(x, cy0, w, ROW * at), 0.0)));
            cv.fill_rect(R::new(rr.x + 16.0, rr.y, rr.w - 16.0, 0.75), theme::SEP);
            cv.text(tr("Плотность"), R::new(rr.x + 16.0, rr.y, 96.0, rr.h), 14.0, Weight::Regular, theme::TEXT2, Align::Left);
            let ab = R::new(rr.x + 108.0, rr.cy() - 12.0, rr.w - 108.0 - 16.0 - 52.0, 24.0);
            let av = ca as f32 / 255.0;
            alpha_bar(cv, ab, cur_c);
            let ah = Hit::Tb(TbHit::Alpha);
            bar_knob(cv, ab, av, rgba(cur_c.r, cur_c.g, cur_c.b, av.max(0.0)), ix.hover_v(ah), ix.press_v(ah).max(0.0));
            cv.text(&format!("{}%", (av * 100.0).round() as i32), R::new(rr.right() - 16.0 - 48.0, rr.y, 48.0, rr.h), 13.0, Weight::Semibold, theme::TEXT2, Align::Right);
            cv.pop_layer();
            if col_live && acrylic && tu.alpha_t.to > 0.5 {
                ix.hit(ab.inset(-4.0, -8.0).intersect(&hv), ah);
            }
            lay.alpha = ab;
        }
        cv.pop_layer();
        y += full * show;
    }

    // ---- details: the sliver (10) or the line (11)
    section(cv, tr("ДЕТАЛИ"), x, y, w, None);
    y += 26.0;
    let rr = R::new(x, y, w, ROW);
    cv.fill_rrect(rr, 16.0, theme::CELL);
    let pin = |p: Pin| if rule.is_none() { Some(p) } else { None };
    if v.win11 {
        switch_row(cv, ix, state, rr, rr, TbHit::Line, tu.line.v, tr("Линия сверху"), tr("Тонкая граница таскбара"), pin(Pin::TbLine(i)), vp, edit_live, |cv, r| widgets::glyph_line(cv, row_well(cv, r, tint::LINE)));
    } else {
        switch_row(cv, ix, state, rr, rr, TbHit::Peek, tu.peek.v, tr("Кнопка «Свернуть всё»"), tr("Полоска в правом углу"), pin(Pin::TbPeek(i)), vp, edit_live, |cv, r| widgets::glyph_peek(cv, row_well(cv, r, tint::PEEK)));
    }
    y += ROW + 26.0;
    cv.pop_layer(); // dim while off

    // ---- apps with their own look (visible / maximized)
    if rule.is_none() && (iu == 1 || iu == 2) {
        section(cv, tr("ПРИЛОЖЕНИЯ"), x, y, w, None);
        y += 26.0;
        let n = l.rules.len();
        let grp = R::new(x, y, w, ROW * (n + 1) as f32);
        cv.fill_rrect(grp, 16.0, theme::CELL);
        for (k, r) in l.rules.iter().enumerate() {
            let rr = R::new(x, y, w, ROW);
            if k > 0 {
                row_sep(cv, rr);
            }
            if r.app.is_empty() {
                widgets::glyph_window(cv, row_well(cv, rr, tint::WINDOW));
            } else {
                app_icon(cv, rr, &r.app, rows);
            }
            nav_row(cv, ix, grp, rr, TbHit::Rule(k as u8), &rule_name(r, rows), &tb::summary(&r.look), theme::TEXT3, vp, live);
            y += ROW;
        }
        let rr = R::new(x, y, w, ROW);
        if n > 0 {
            row_sep(cv, rr);
        }
        widgets::glyph_plus(cv, row_well(cv, rr, tint::APPS));
        nav_row(cv, ix, grp, rr, TbHit::AddRule, tr("Добавить приложение"), "", theme::TEXT3, vp, live);
        y += ROW + 10.0;
        y += note(cv, tr("Когда их окно впереди, таскбар — по-своему."), x, y, w);
        y += 22.0;
    }

    // ---- danger zone, last
    if rule.is_some() {
        let rr = R::new(x, y, w, 48.0);
        let h = Hit::Tb(TbHit::RemoveRule);
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        cv.fill_rrect(rr, 16.0, theme::CELL);
        if hv + pv > 0.001 {
            cv.fill_rrect(rr, 16.0, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
        }
        cv.text(tr("Убрать приложение"), rr, 15.0, Weight::Regular, theme::RED, Align::Center);
        if live {
            ix.hit(rr.intersect(&vp), h);
        }
        y += 48.0 + 20.0;
    }
    (y, lay)
}

#[allow(clippy::too_many_arguments)]
fn pick_apps(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, rows: &[Row], i: u8, x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let mut y = y0;
    cv.text(tr("Приложение"), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
    y += 46.0;
    let intro = tf!("Свой таскбар, когда его окно впереди ({}).", tr(STATES[i as usize]).to_lowercase());
    let (_, ih) = cv.g.measure(&intro, 13.5, Weight::Regular, w);
    cv.para(&intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
    y += ih + 18.0;
    let have: Vec<String> = state.taskbar.look(i as usize).rules.iter().map(|r| r.app.clone()).collect();
    let list: Vec<(usize, &Row)> = rows.iter().enumerate().filter(|(_, r)| !have.iter().any(|h| h.eq_ignore_ascii_case(&r.app.exe))).collect();
    let grp = R::new(x, y, w, ROW * list.len().max(1) as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    if list.is_empty() {
        cv.text(tr("Ищу приложения…"), grp, 14.0, Weight::Regular, theme::TEXT2, Align::Center);
    }
    for (k, (n, r)) in list.iter().enumerate() {
        let rr = R::new(x, y, w, ROW);
        if rr.bottom() >= vp.y && rr.y <= vp.bottom() {
            if k > 0 {
                row_sep(cv, rr);
            }
            app_icon(cv, rr, &r.app.exe, rows);
            let sub = if r.running { r.app.exe.clone() } else { tf!("{} · не запущено", r.app.exe) };
            nav_row(cv, ix, grp, rr, TbHit::PickApp(*n as u16), &r.app.name, &sub, theme::TEXT3, vp, live);
        }
        y += ROW;
    }
    y + 24.0
}

#[allow(clippy::too_many_arguments)]
fn ignore_page(cv: &Canvas, ix: &mut Interact<Hit>, tu: &TbUi, state: &UiState, rows: &[Row], x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let c = tu.cfg(state);
    let mut y = y0;
    cv.text(tr("Не считать окнами"), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
    y += 46.0;
    let intro = tr("Окна этих приложений таскбар не замечает.");
    let (_, ih) = cv.g.measure(intro, 13.5, Weight::Regular, w);
    cv.para(intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
    y += ih + 18.0;
    let grp = R::new(x, y, w, ROW * rows.len().max(1) as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    if rows.is_empty() {
        cv.text(tr("Ищу приложения…"), grp, 14.0, Weight::Regular, theme::TEXT2, Align::Center);
    }
    for (n, r) in rows.iter().enumerate() {
        let rr = R::new(x, y, w, ROW);
        if rr.bottom() >= vp.y && rr.y <= vp.bottom() {
            if n > 0 {
                row_sep(cv, rr);
            }
            let h = Hit::Tb(TbHit::IgnoreApp(n as u16));
            row_hover(cv, ix, grp, rr, h);
            app_icon(cv, rr, &r.app.exe, rows);
            let on = c.ignore_apps.iter().any(|x| x.eq_ignore_ascii_case(&r.app.exe));
            let sub = if r.running { r.app.exe.clone() } else { tf!("{} · не запущено", r.app.exe) };
            texts(cv, rr, &r.app.name, &sub, SWITCH_W + 26.0, theme::TEXT3);
            draw_switch(cv, rr.right() - SWITCH_W - 16.0, rr.cy(), if on { 1.0 } else { 0.0 }, ix.press_v(h).max(0.0), false);
            if live {
                ix.hit(rr.intersect(&vp), h);
            }
        }
        y += ROW;
    }
    y += 10.0;
    let extra = c.ignore_classes.len() + c.ignore_titles.len();
    if extra > 0 {
        y += note(cv, &tf!("И ещё {} по классу или заголовку — в config.json.", extra), x, y, w);
    } else {
        y += note(cv, tr("Классы и заголовки окон — в config.json."), x, y, w);
    }
    y + 20.0
}
