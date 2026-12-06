//! Switches the user pinned to the tray popup: which ones exist, how a row
//! of the popup looks, and the editable preview of the popup that the
//! settings window shows (reorder by dragging, ⊖ to remove).

use std::cell::RefCell;
use std::collections::HashMap;

use super::gfx::{self, draw_switch, rgba, theme, Align, Canvas, Color, Weight, R};
use super::anim::ramp;
use super::interact::Interact;
use super::widgets::{self, tint};
use super::{UiAction, UiState};

/// An interned string (an app's exe, a monitor's id), so `Pin` stays `Copy`
/// for hit testing. UI thread only.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Sym(u32);

thread_local! {
    static SYMS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// exe / monitor id → name shown in the tray (remembered when seen).
    static NAMES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    /// exe → its icon (premultiplied BGRA), extracted once.
    static ICONS: RefCell<HashMap<String, Option<(Vec<u8>, u32, u32)>>> = RefCell::new(HashMap::new());
}

impl Sym {
    pub fn new(s: &str) -> Sym {
        SYMS.with(|v| {
            let mut v = v.borrow_mut();
            match v.iter().position(|x| x == s) {
                Some(i) => Sym(i as u32),
                None => {
                    v.push(s.to_string());
                    Sym(v.len() as u32 - 1)
                }
            }
        })
    }

    pub fn get(self) -> String {
        SYMS.with(|v| v.borrow().get(self.0 as usize).cloned().unwrap_or_default())
    }
}

/// Remember how an app (exe) or a monitor (id) is called, for the tray.
pub fn remember_name(key: &str, name: &str) {
    NAMES.with(|m| {
        m.borrow_mut().insert(key.to_string(), name.to_string());
    });
}

/// A switch that can live in the tray popup.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Pin {
    AltTab,
    Perf,
    Autostart,
    Audio,
    Cursor,
    /// Hold the cursor at the edge between monitors.
    Edge,
    /// Open the ruler alignment (a button, not a switch).
    Align,
    /// Hide this app (lower-case exe).
    App(Sym),
    /// Veil on this monitor (`MonitorRow::id`).
    Mon(Sym),
}

impl Pin {
    /// The switches that always exist.
    pub const STATIC: [Pin; 7] = [Pin::AltTab, Pin::Perf, Pin::Audio, Pin::Cursor, Pin::Edge, Pin::Align, Pin::Autostart];

    /// Opens something instead of switching (no switch, a chevron).
    pub fn is_button(self) -> bool {
        self == Pin::Align
    }

    pub fn app(exe: &str) -> Pin {
        Pin::App(Sym::new(&exe.to_lowercase()))
    }

    pub fn mon(id: &str) -> Pin {
        Pin::Mon(Sym::new(id))
    }

    /// Name in the config (`tray_pins`).
    pub fn id(self) -> String {
        match self {
            Pin::AltTab => "alttab".into(),
            Pin::Perf => "performance".into(),
            Pin::Autostart => "autostart".into(),
            Pin::Audio => "teams_audio".into(),
            Pin::Cursor => "cursor".into(),
            Pin::Edge => "cursor_edge".into(),
            Pin::Align => "align".into(),
            Pin::App(s) => format!("app:{}", s.get()),
            Pin::Mon(s) => format!("monitor:{}", s.get()),
        }
    }

    pub fn from_id(id: &str) -> Option<Pin> {
        if let Some(exe) = id.strip_prefix("app:") {
            return (!exe.trim().is_empty()).then(|| Pin::app(exe.trim()));
        }
        if let Some(m) = id.strip_prefix("monitor:") {
            return (!m.is_empty()).then(|| Pin::mon(m));
        }
        Pin::STATIC.into_iter().find(|p| p.id() == id)
    }

    fn monitor<'a>(self, state: &'a UiState) -> Option<(usize, &'a super::MonitorRow)> {
        let Pin::Mon(s) = self else { return None };
        let id = s.get();
        state.monitors.iter().enumerate().find(|(_, m)| m.id.eq_ignore_ascii_case(&id))
    }

    pub fn label(self, state: &UiState) -> String {
        match self {
            Pin::AltTab => "Alt+Tab без превью".into(),
            Pin::Perf => "Режим производительности".into(),
            Pin::Autostart => "Запуск с Windows".into(),
            Pin::Audio => "Звук из всех источников".into(),
            Pin::Cursor => "Ровный переход курсора".into(),
            Pin::Edge => "Упор между экранами".into(),
            Pin::Align => "Выровнять по линейкам".into(),
            Pin::App(s) => {
                let exe = s.get();
                if let Some(n) = NAMES.with(|m| m.borrow().get(&exe).cloned()) {
                    return n;
                }
                let n = state
                    .paths
                    .get(&exe)
                    .and_then(|p| crate::apps::display_name(p))
                    .unwrap_or_else(|| crate::apps::pretty_exe(&exe));
                remember_name(&exe, &n);
                n
            }
            Pin::Mon(s) => {
                let name = match self.monitor(state) {
                    Some((_, m)) => {
                        remember_name(&m.id, &m.name);
                        m.name.clone()
                    }
                    None => NAMES.with(|m| m.borrow().get(&s.get()).cloned()).unwrap_or_else(|| "Монитор".into()),
                };
                format!("Завеса · {name}")
            }
        }
    }

    /// The row's 28 px icon at `r`: a coloured well with a glyph, or the
    /// app's own icon.
    pub fn draw_icon(self, cv: &Canvas, r: R, state: &UiState) {
        match self {
            Pin::App(s) => {
                let exe = s.get();
                let path = state.paths.get(&exe).cloned();
                // Keyed with the path: once it becomes known, the icon is looked up again.
                let ck = format!("{exe}|{}", path.as_deref().unwrap_or(""));
                let key = (ck.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619)), 64, 211);
                let bmp = cv.g.bitmap(key, || {
                    ICONS.with(|m| {
                        m.borrow_mut()
                            .entry(ck.clone())
                            .or_insert_with(|| {
                                // No remembered path: the running copy's.
                                let path = path.or_else(|| crate::apps::running().into_iter().find(|a| a.exe == exe).and_then(|a| a.path));
                                path.as_deref().and_then(|p| crate::apps::icon_pbgra(p, 64))
                            })
                            .clone()
                    })
                });
                match bmp {
                    Some(b) => cv.image(&b, r, 1.0),
                    None => {
                        cv.fill_rrect_accent(r, 8.0, 0.85);
                        let letter: String = self.label(state).chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                        cv.text(&letter, r, 14.0, Weight::Semibold, theme::WHITE, Align::Center);
                    }
                }
            }
            Pin::Mon(_) => {
                widgets::icon_well(cv, r.x, r.cy(), tint::MONITORS);
                match self.monitor(state) {
                    Some((i, _)) => widgets::glyph_monitor_n(cv, r, i + 1),
                    None => widgets::glyph_monitor_n(cv, r, 0),
                }
            }
            _ => {
                let c = match self {
                    Pin::AltTab => tint::ALTTAB,
                    Pin::Perf => tint::PERF,
                    Pin::Autostart => tint::STARTUP,
                    Pin::Audio => tint::SOUND,
                    Pin::Edge => tint::EDGE,
                    Pin::Align => tint::RULER,
                    _ => tint::CURSOR,
                };
                widgets::icon_well(cv, r.x, r.cy(), c);
                match self {
                    Pin::AltTab => widgets::glyph_alttab(cv, r),
                    Pin::Perf => widgets::glyph_bolt(cv, r),
                    Pin::Autostart => widgets::glyph_launch(cv, r),
                    Pin::Audio => widgets::glyph_speaker(cv, r),
                    Pin::Edge => widgets::glyph_edge(cv, r),
                    Pin::Align => widgets::glyph_ruler(cv, r),
                    _ => widgets::glyph_cursor(cv, r),
                }
            }
        }
    }

    pub fn value(self, state: &UiState) -> bool {
        match self {
            Pin::AltTab => state.alttab_no_grid,
            Pin::Perf => state.performance,
            Pin::Autostart => state.autostart,
            Pin::Audio => state.teams_audio,
            Pin::Cursor => state.cursor_physical,
            Pin::Edge => state.cursor_edge,
            Pin::Align => false,
            Pin::App(s) => state.targets.contains(&s.get()),
            Pin::Mon(_) => self.monitor(state).is_none_or(|(_, m)| m.veiled),
        }
    }

    /// Can be switched right now (else the row is dimmed).
    pub fn available(self, state: &UiState) -> bool {
        match self {
            Pin::Audio => state.cable == Some(true),
            Pin::Cursor | Pin::Edge | Pin::Align => state.monitors.len() >= 2,
            Pin::Mon(_) => self.monitor(state).is_some(),
            _ => true,
        }
    }

    /// Why it can't be switched (manager page subtitle).
    pub fn why_not(self) -> &'static str {
        match self {
            Pin::Audio => "Нужен драйвер VB-CABLE",
            Pin::Cursor | Pin::Edge | Pin::Align => "Нужно два монитора и больше",
            Pin::Mon(_) => "Не подключён",
            _ => "",
        }
    }

    pub fn action(self, on: bool, state: &UiState) -> UiAction {
        match self {
            Pin::AltTab => UiAction::SetAltTabNoGrid(on),
            Pin::Perf => UiAction::SetPerformance(on),
            Pin::Autostart => UiAction::SetAutostart(on),
            Pin::Audio => UiAction::SetTeamsAudio(on),
            Pin::Cursor => UiAction::SetCursorPhysical(on),
            Pin::Edge => UiAction::SetCursorEdge(on),
            Pin::Align => UiAction::StartAlign,
            Pin::App(s) => {
                let exe = s.get();
                UiAction::SetTarget { path: state.paths.get(&exe).cloned(), exe, on }
            }
            Pin::Mon(s) => UiAction::SetMonitorVeil { id: s.get(), on },
        }
    }
}

/// Config names → pins (unknown and repeated ones dropped).
pub fn parse(ids: &[String]) -> Vec<Pin> {
    let mut v: Vec<Pin> = Vec::new();
    for p in ids.iter().filter_map(|s| Pin::from_id(s.trim())) {
        if !v.contains(&p) {
            v.push(p);
        }
    }
    v
}

pub fn save_action(pins: &[Pin]) -> UiAction {
    UiAction::SetPins(pins.iter().map(|p| p.id()).collect())
}

// ------------------------------------------------------------ the popup --

/// Popup card width and its group's row height.
pub const POP_W: f32 = 340.0;
pub const POP_ROW: f32 = 47.0;

/// One switch row of the popup group (a button row: a chevron instead of
/// the switch). `on`, `press` 0..1.
pub fn tray_row(cv: &Canvas, row: R, pin: Pin, on: f32, press: f32, state: &UiState) {
    let avail = pin.available(state);
    if !avail {
        cv.push_layer(0.45, None);
    }
    let icon = R::new(row.x + 12.0, row.cy() - 14.0, 28.0, 28.0);
    pin.draw_icon(cv, icon, state);
    let lx = icon.right() + 12.0;
    let tw = row.right() - gfx::SWITCH_W - 24.0 - lx;
    cv.text(&pin.label(state), R::new(lx, row.y, tw, row.h), 14.5, Weight::Regular, theme::TEXT, Align::Left);
    if pin.is_button() {
        gfx::draw_chevron(cv, row.right() - 22.0, row.cy(), theme::TEXT3);
    } else {
        draw_switch(cv, row.right() - gfx::SWITCH_W - 12.0, row.cy(), on, press, false);
    }
    if !avail {
        cv.pop_layer();
    }
}

/// The fixed rows of the popup group around the pins.
#[derive(Clone, Copy, PartialEq)]
pub enum Fixed {
    Settings,
    Quit,
}

/// A fixed row of the popup group.
pub fn fixed_row(cv: &Canvas, row: R, f: Fixed) {
    let icon = R::new(row.x + 12.0, row.cy() - 14.0, 28.0, 28.0);
    let lx = icon.right() + 12.0;
    match f {
        Fixed::Settings => {
            widgets::icon_well(cv, icon.x, row.cy(), theme::ACCENT);
            widgets::glyph_gear(cv, icon);
            cv.text("Настройки", R::new(lx, row.y, 160.0, row.h), 14.5, Weight::Regular, theme::TEXT, Align::Left);
            gfx::draw_chevron(cv, row.right() - 22.0, row.cy(), theme::TEXT3);
        }
        Fixed::Quit => {
            widgets::icon_well(cv, icon.x, row.cy(), gfx::with_a(theme::RED, 0.85));
            widgets::glyph_power(cv, icon);
            cv.text("Выйти из aobs", R::new(lx, row.y, 200.0, row.h), 14.5, Weight::Regular, theme::RED, Align::Left);
        }
    }
}

/// Separator above a row of the popup group.
pub fn group_sep(cv: &Canvas, grp: R, y: f32) {
    cv.fill_rect(R::new(grp.x + 52.0, y, grp.w - 52.0, 0.75), theme::SEP);
}

// ------------------------------------------------------ the editor ----

/// What the editable preview reports for hit testing.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum EditHit {
    /// A pinned row (drag it to reorder).
    Row(Pin),
    /// Its ⊖ badge.
    Remove(Pin),
}

/// Layout the editor needs back for dragging: where the pin rows start
/// and their height (window coordinates).
#[derive(Clone, Copy, Default, Debug)]
pub struct EditLayout {
    pub top: f32,
    pub row: f32,
}

/// The pin rows of the editor: the draft in order, unpinned rows still
/// collapsing, each one's animated slot and presence 0..1, and the rows they
/// take up together (fractional while one opens or closes).
pub struct EditRows<'a> {
    pub pins: &'a [Pin],
    pub leaving: &'a [Pin],
    pub pos: &'a dyn Fn(Pin) -> f32,
    pub vis: &'a dyn Fn(Pin) -> f32,
    pub count: f32,
}

/// The editable preview of the popup group at `(x, y)`, `POP_W` wide.
/// `drag` = the dragged pin and its top y; `fresh` = the pin being added
/// (tinted); `vals` = each switch's animated value.
/// Returns the height used and the layout of the pin rows.
#[allow(clippy::too_many_arguments)]
pub fn editor<H: Copy + Eq + std::hash::Hash>(
    cv: &Canvas,
    ix: &mut Interact<H>,
    map: impl Fn(EditHit) -> H,
    live: bool,
    x: f32,
    y: f32,
    rh: f32,
    rows: &EditRows,
    drag: Option<(Pin, f32)>,
    fresh: Option<Pin>,
    vals: &dyn Fn(Pin) -> f32,
    state: &UiState,
) -> (f32, EditLayout) {
    // Card like the popup's, with only the group (the header and the big
    // tile above it don't change). It grows and shrinks with the pins.
    let pins = rows.pins;
    let n = pins.len();
    let count = rows.count.max(0.0);
    let grp_h = rh * (count + 2.0);
    let card = R::new(x, y, POP_W, grp_h + 24.0);
    cv.shadow(card, 22.0, 18.0, 6.0, 0.45);
    cv.fill_rrect(card, 22.0, theme::BG_POP);
    cv.stroke_rrect(card.inset(0.5, 0.5), 21.5, theme::HAIRLINE, 1.0);
    let grp = R::new(card.x + 12.0, card.y + 12.0, POP_W - 24.0, grp_h);
    cv.fill_rrect(grp, 16.0, theme::CELL);

    // Fixed rows, dimmed: Quit rides below the pins.
    let top = grp.y + rh;
    let bottom = top + rh * count;
    cv.push_layer(0.4, None);
    fixed_row(cv, R::new(grp.x, grp.y, grp.w, rh), Fixed::Settings);
    fixed_row(cv, R::new(grp.x, bottom, grp.w, rh), Fixed::Quit);
    cv.pop_layer();
    group_sep(cv, grp, top);
    if bottom > top + 0.5 {
        group_sep(cv, grp, bottom);
    }
    // Between the pins, at whole slots inside their area.
    let mut s = 1.0;
    while top + rh * s < bottom - 0.5 {
        group_sep(cv, grp, top + rh * s);
        s += 1.0;
    }
    // Nothing pinned: an empty slot between Settings and Quit.
    let empty = (1.0 - count).clamp(0.0, 1.0);
    if empty > 0.01 {
        cv.fill_rect(R::new(grp.x, top - 0.5, grp.w, 1.5), gfx::with_a(theme::ACCENT, 0.5 * empty));
    }

    // Pin rows are clipped to their area, so one opens from its slot and a
    // collapsing one is covered by the rows closing in. Leaving ones first
    // (under), the dragged one last (over, unclipped).
    // (A little room on top for the first row's ⊖ in short rows.)
    let area = R::new(grp.x - 2.0, top - 8.0, grp.w + 4.0, bottom - top + 8.0);
    let mut order: Vec<(Pin, bool)> = rows.leaving.iter().map(|p| (*p, false)).collect();
    order.extend(pins.iter().filter(|p| drag.is_none_or(|(d, _)| d != **p)).map(|p| (*p, true)));
    cv.push_layer(1.0, Some((area, 0.0)));
    for &(p, here) in &order {
        let ry = top + rh * (rows.pos)(p);
        let row = R::new(grp.x, ry, grp.w, rh);
        let k = (rows.vis)(p);
        let hv = if here { ix.hover_v(map(EditHit::Row(p))) } else { 0.0 };
        cv.push_layer(1.0, Some((grp, 16.0)));
        if fresh == Some(p) {
            cv.fill_rect(row, gfx::with_a(theme::ACCENT, 0.16 * k));
        }
        if hv > 0.001 {
            cv.fill_rect(row, rgba(1.0, 1.0, 1.0, 0.04 * hv));
        }
        cv.pop_layer();
        // Opening: fades in and settles from a touch smaller; leaving: the
        // same backwards, sliding a little to the left like iOS deletion.
        let fade = ramp(k, if here { 0.15 } else { 0.35 }, 1.0);
        let dx = if here { 0.0 } else { -(1.0 - k) * 28.0 };
        cv.push_layer(fade, None);
        cv.push_transform(gfx::scale_around(0.94 + 0.06 * k, row.cx(), row.cy(), dx, 0.0));
        pin_row(cv, ix, &map, live && here, row, p, vals(p), state);
        cv.pop_transform();
        cv.pop_layer();
    }
    cv.pop_layer();
    if let Some((d, dy)) = drag {
        // Lifted: a solid cell with a shadow.
        let row = R::new(grp.x, dy.clamp(top, top + rh * (n as f32 - 1.0).max(0.0)), grp.w, rh);
        let lift = R::new(row.x - 3.0, row.y, row.w + 6.0, row.h);
        cv.shadow(lift, 12.0, 14.0, 6.0, 0.55);
        cv.fill_rrect(lift, 12.0, gfx::hex(0x2c2c2e, 1.0));
        pin_row(cv, ix, &map, live, row, d, vals(d), state);
    }
    (card.h, EditLayout { top, row: rh })
}

/// A pinned row of the editor with its ⊖ badge.
#[allow(clippy::too_many_arguments)]
fn pin_row<H: Copy + Eq + std::hash::Hash>(cv: &Canvas, ix: &mut Interact<H>, map: &impl Fn(EditHit) -> H, live: bool, row: R, p: Pin, on: f32, state: &UiState) {
    tray_row(cv, row, p, on, 0.0, state);
    // ⊖ badge on the icon's corner.
    let (bx, by) = (row.x + 12.0 + 1.0, row.cy() - 14.0 + 1.0);
    let bh = ix.hover_v(map(EditHit::Remove(p)));
    cv.fill_circle(bx, by, 9.5, theme::BG_POP);
    cv.fill_circle(bx, by, 8.0, gfx::mix(theme::RED, gfx::hex(0xff6961, 1.0), bh));
    cv.line(bx - 3.8, by, bx + 3.8, by, theme::WHITE, 1.8);
    if live {
        ix.hit(row, map(EditHit::Row(p)));
        ix.hit(R::new(bx - 11.0, by - 11.0, 22.0, 22.0), map(EditHit::Remove(p)));
    }
}

/// Pushpin glyph, tilted, centred at (cx, cy), about 16 px.
pub fn glyph_pin(cv: &Canvas, cx: f32, cy: f32, k: f32, c: Color) {
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_POINT_2F};
    let (s, co) = (std::f32::consts::FRAC_PI_4.sin(), std::f32::consts::FRAC_PI_4.cos());
    let p = |x: f32, y: f32| {
        let (x, y) = (x * k, (y + 1.0) * k);
        D2D_POINT_2F { x: cx + x * co - y * s, y: cy + x * s + y * co }
    };
    // Upright outline: cap, body, collar; the needle below.
    let pts = [
        (-3.8, -8.0),
        (3.8, -8.0),
        (3.8, -6.4),
        (2.4, -6.4),
        (2.4, -2.2),
        (5.6, 0.6),
        (5.6, 1.8),
        (-5.6, 1.8),
        (-5.6, 0.6),
        (-2.4, -2.2),
        (-2.4, -6.4),
        (-3.8, -6.4),
    ];
    if let Some(geom) = cv.path(|sink| unsafe {
        sink.BeginFigure(p(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_FILLED);
        for &(x, y) in &pts[1..] {
            sink.AddLine(p(x, y));
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    }) {
        cv.fill_path(&geom, c);
    }
    let (a, b) = (p(0.0, 1.8), p(0.0, 8.0));
    cv.line(a.x, a.y, b.x, b.y, c, 1.5 * k);
}

/// The little "pin to tray" button next to a settings switch: right edge
/// at `right`, centred on `cy`. Unpinned it shows only while its row is
/// hovered (`row_hover` 0..1); pinned it always glows. Returns its hit rect.
pub fn pin_button(cv: &Canvas, right: f32, cy: f32, pinned: bool, hover: f32, press: f32, row_hover: f32) -> R {
    let r = R::new(right - 28.0, cy - 14.0, 28.0, 28.0);
    if !pinned && row_hover < 0.005 {
        return r;
    }
    let s = 1.0 - 0.1 * press.max(0.0);
    if !pinned {
        cv.push_layer(row_hover.clamp(0.0, 1.0), None);
    }
    cv.push_transform(gfx::scale_around(s, r.cx(), r.cy(), 0.0, 0.0));
    if pinned {
        cv.fill_circle(r.cx(), r.cy(), 14.0, gfx::with_a(theme::ACCENT, 0.16 + 0.08 * hover));
        glyph_pin(cv, r.cx(), r.cy(), 0.85, theme::ACCENT);
    } else {
        if hover > 0.001 {
            cv.fill_circle(r.cx(), r.cy(), 14.0, rgba(1.0, 1.0, 1.0, 0.08 * hover));
        }
        glyph_pin(cv, r.cx(), r.cy(), 0.85, gfx::mix(gfx::with_a(theme::TEXT3, 0.8), theme::TEXT2, hover));
    }
    cv.pop_transform();
    if !pinned {
        cv.pop_layer();
    }
    r
}
