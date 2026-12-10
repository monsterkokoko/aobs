//! The tray popup: a small iOS Control-Center style card that springs out of
//! the tray icon. Big "hide on screen share" tile, settings, the switches
//! the user pinned (see `ui::pins`), quit.
//!
//! A click on a number standing in the tray on its own (`stat_tray`)
//! opens a smaller card from it: that number, «Очистить память» under the
//! memory's, and «Убрать из трея».

use crate::ui::anim::{lerp, Anim};
use crate::ui::gfx::{self, rgba, theme, Align, Canvas, Gfx, Weight, R};
use crate::ui::interact::Interact;
use crate::ui::pins::{self, Fixed, Pin, POP_ROW};
use crate::ui::widgets::{self, plural};
use crate::ui::window::{self, Ev, Spec, UiWindow};
use crate::ui::{TickResult, UiAction, UiState};
use crate::win::{self, Hwnd};

const M: f32 = 26.0; // shadow margin
const CW: f32 = pins::POP_W;
/// Card height above the group (header + big tile) and below it.
const TOP: f32 = 156.0;
const BOTTOM: f32 = 12.0;
const RAD: f32 = 24.0;

/// Card height with `n` pinned switches (settings, pins, quit).
fn card_h(n: usize) -> f32 {
    TOP + POP_ROW * (n + 2) as f32 + BOTTOM
}

/// The card of one tray number: its row, the memory's cleaning, «remove».
fn stat_h(pin: Pin) -> f32 {
    12.0 + POP_ROW * stat_rows(pin).len() as f32 + 12.0
}

/// The rows of a tray number's card under the number itself.
fn stat_rows(pin: Pin) -> Vec<Hit> {
    let mut v = vec![Hit::Card];
    if pin == Pin::stat(crate::sysstats::Stat::Ram) {
        v.push(Hit::Pin(Pin::PurgeRam));
    }
    v.push(Hit::Remove);
    v
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Hit {
    Card,
    Tile,
    Settings,
    /// A pinned switch.
    Pin(Pin),
    Quit,
    /// Take the tray number this card is about out of the tray.
    Remove,
}

pub struct Popup {
    win: UiWindow,
    ix: Interact<Hit>,
    show: Anim,
    on: Anim,
    /// The pinned switches as the popup opened, each with its spring.
    pins: Vec<(Pin, Anim)>,
    ch: f32,
    closing: bool,
    /// Card grows out of its bottom edge (tray below) or top edge.
    from_bottom: bool,
    dirty: bool,
    /// The numbers last painted (charges, sensors): repaint when they change.
    info: String,
    /// The card of one tray number (`pins` holds just it).
    stat: Option<Pin>,
}

impl Popup {
    pub fn open(g: &Gfx, icon: win::Rect, state: &UiState) -> Option<Self> {
        Self::open_with(g, icon, state, None)
    }

    /// The card of a number standing in the tray on its own.
    pub fn open_stat(g: &Gfx, icon: win::Rect, pin: Pin, state: &UiState) -> Option<Self> {
        Self::open_with(g, icon, state, Some(pin))
    }

    fn open_with(g: &Gfx, icon: win::Rect, state: &UiState, stat: Option<Pin>) -> Option<Self> {
        let (icx, icy) = (icon.x + icon.w / 2, icon.y + icon.h / 2);
        let mon = window::monitor_at(icx, icy);
        let s = mon.scale;
        let wk = mon.work;
        let card_h = match stat {
            Some(p) => stat_h(p),
            None => card_h(state.pins.len()),
        };
        let (cw, ch) = ((CW * s) as i32, (card_h * s) as i32);
        let gap = (10.0 * s) as i32;

        // Where is the taskbar relative to the work area?
        let (cx, cy, from_bottom);
        if icy >= wk.y + wk.h {
            // bottom taskbar
            cx = icx - cw / 2;
            cy = wk.y + wk.h - gap - ch;
            from_bottom = true;
        } else if icy < wk.y {
            cx = icx - cw / 2;
            cy = wk.y + gap;
            from_bottom = false;
        } else if icx < wk.x {
            cx = wk.x + gap;
            cy = icy - ch / 2;
            from_bottom = true;
        } else if icx >= wk.x + wk.w {
            cx = wk.x + wk.w - gap - cw;
            cy = icy - ch / 2;
            from_bottom = true;
        } else {
            // Overflow flyout or unknown: open above the cursor.
            cx = icx - cw / 2;
            cy = icon.y - gap - ch;
            from_bottom = true;
        }
        let cx = cx.clamp(wk.x + gap, wk.x + wk.w - gap - cw);
        let cy = cy.clamp(wk.y + gap, wk.y + wk.h - gap - ch);
        let m = (M * s) as i32;
        let rect = win::Rect { x: cx - m, y: cy - m, w: cw + 2 * m, h: ch + 2 * m };

        let mut win = UiWindow::new(
            g,
            &Spec {
                title: "aobs",
                rect,
                topmost: true,
                no_activate: false,
                app_window: false,
                exclude_from_capture: true,
            },
            s,
        )?;
        let mut p = Self {
            win: {
                win.set_click_through(false);
                win
            },
            ix: Interact::default(),
            show: Anim::new(0.0, 0.30, 0.82),
            on: Anim::new(if state.enabled { 1.0 } else { 0.0 }, 0.34, 0.8),
            pins: match stat {
                Some(p) => vec![(p, Anim::new(0.0, 0.34, 0.8))],
                None => state.pins.iter().map(|&p| (p, Anim::new(if p.value(state) { 1.0 } else { 0.0 }, 0.34, 0.8))).collect(),
            },
            ch: card_h,
            closing: false,
            from_bottom,
            dirty: true,
            info: String::new(),
            stat,
        };
        p.show.set(1.0);
        // First frame before showing, so it never flashes empty.
        p.paint(g, state);
        p.win.show(true);
        Some(p)
    }

    /// Debug: the fully open popup, drawn offscreen into a PNG.
    pub fn debug_snapshot(&mut self, g: &Gfx, state: &UiState, path: std::path::PathBuf) {
        self.show.v = 1.0;
        self.win.snapshot = Some(path);
        self.paint(g, state);
    }

    pub fn hwnd(&self) -> Hwnd {
        self.win.hwnd
    }

    pub fn is_closing(&self) -> bool {
        self.closing
    }

    pub fn close(&mut self) {
        if !self.closing {
            self.closing = true;
            self.show = Anim::new(self.show.v, 0.16, 1.0);
            self.show.set(0.0);
            self.win.set_click_through(true);
        }
    }

    fn card(&self) -> R {
        R::new(M, M, CW, self.ch)
    }

    pub fn tick(&mut self, g: &Gfx, dt: f32, state: &UiState) -> TickResult {
        let mut r = TickResult::default();
        for ev in self.win.events() {
            if self.closing {
                continue;
            }
            match ev {
                Ev::Move(x, y) => self.ix.on_move(x, y),
                Ev::Leave => self.ix.on_leave(),
                Ev::Down(x, y) => {
                    if self.ix.on_down(x, y).is_none() {
                        self.close();
                    }
                }
                Ev::Up(x, y) => match self.ix.on_up(x, y) {
                    Some(Hit::Tile) => {
                        r.actions.push(UiAction::SetEnabled(!state.enabled));
                        // Optimistic: animate right away.
                        self.on.set_bool(!state.enabled);
                    }
                    Some(Hit::Settings) => {
                        r.open_settings = true;
                        self.close();
                    }
                    // Profiles: switch and stay, the row shows the new one.
                    Some(Hit::Pin(Pin::Profile)) => r.actions.push(UiAction::NextProfile),
                    // Cleaning: stay, the row shows how much it freed.
                    Some(Hit::Pin(Pin::PurgeRam)) => {
                        r.actions.push(UiAction::PurgeRam);
                        self.dirty = true;
                    }
                    Some(Hit::Pin(p)) if p.is_info() => {}
                    Some(Hit::Pin(p)) if p.available(state) && p.is_button() => {
                        r.actions.extend(p.action(true, state));
                        self.close();
                    }
                    Some(Hit::Pin(p)) if p.available(state) => {
                        let on = !p.value(state);
                        r.actions.extend(p.action(on, state));
                        if let Some((_, a)) = self.pins.iter_mut().find(|(q, _)| *q == p) {
                            a.set_bool(on);
                        }
                    }
                    Some(Hit::Pin(_)) => {
                        // Can't be switched yet (no driver, one monitor):
                        // settings say why.
                        r.open_settings = true;
                        self.close();
                    }
                    Some(Hit::Quit) => {
                        r.actions.push(UiAction::Quit);
                        self.close();
                    }
                    Some(Hit::Remove) => {
                        if let Some(p) = self.stat {
                            let ids = state.tray_icons.iter().filter(|&&q| q != p).map(|q| q.id()).collect();
                            r.actions.push(UiAction::SetTrayIcons(ids));
                        }
                        self.close();
                    }
                    _ => {}
                },
                Ev::Key(0x1B) => self.close(),
                Ev::Deactivated | Ev::Close => self.close(),
                _ => {}
            }
        }

        // Margins around the card let clicks through to the desktop.
        if !self.closing {
            self.win.refresh_rect();
            let inside = self.card().contains(self.win.cursor_local());
            self.win.set_click_through(!inside);
            let hand = match self.ix.hover {
                Some(Hit::Pin(p)) => !p.is_info(),
                h => matches!(h, Some(Hit::Tile | Hit::Settings | Hit::Quit | Hit::Remove)),
            };
            self.win.set_hand_cursor(hand);
        }

        if !self.ix.is_pressed(Hit::Tile) && self.on.to != if state.enabled { 1.0 } else { 0.0 } {
            // Follow the real state (also when toggled elsewhere).
            self.on.set_bool(state.enabled);
        }
        for (p, a) in &mut self.pins {
            if !self.ix.is_pressed(Hit::Pin(*p)) {
                a.set_bool(p.value(state));
            }
        }
        // Numbers (sensors, charges) change on their own.
        let info: String = self
            .pins
            .iter()
            .filter(|(p, _)| p.is_info())
            .map(|(p, _)| match p.sensor() {
                Some(s) => {
                    crate::sysstats::touch();
                    state.stats.text(s).unwrap_or_default()
                }
                None => format!("{:?}", p.charge(state)),
            })
            .chain(crate::memclean::badge())
            .collect();
        if info != self.info {
            self.info = info;
            self.dirty = true;
        }
        let mut moving = self.show.step(dt);
        moving |= self.on.step(dt);
        for (_, a) in &mut self.pins {
            moving |= a.step(dt);
        }
        moving |= self.ix.step(dt);
        if moving || self.dirty {
            self.paint(g, state);
            self.dirty = false;
        }
        r.animating = moving;
        r.done = self.closing && self.show.v <= 0.02;
        if r.done {
            self.win.hide();
        }
        r
    }

    fn paint(&mut self, g: &Gfx, state: &UiState) {
        if let Some(p) = self.stat {
            return self.paint_stat(g, state, p);
        }
        let card = self.card();
        let show = self.show.v;
        let alpha = show.clamp(0.0, 1.0);
        let scale = lerp(0.94, 1.0, show);
        let oy = if self.from_bottom { card.bottom() } else { card.y };
        let dy = (1.0 - show) * if self.from_bottom { 8.0 } else { -8.0 };
        let on = self.on.v;
        let pin_rows: Vec<(Pin, f32)> = self.pins.iter().map(|(p, a)| (*p, a.v)).collect();
        let ix = &mut self.ix;
        let tile_sub = if state.enabled && !state.protecting {
            crate::i18n::tr("Включится во время звонка").to_string()
        } else if state.enabled {
            if state.hidden > 0 {
                tf!("Под завесой {} {}", state.hidden, plural(state.hidden, "окно", "окна", "окон"))
            } else {
                crate::i18n::tr("Включено").to_string()
            }
        } else {
            crate::i18n::tr("Выключено — всё видно").to_string()
        };
        self.win.draw(g, |cv: &Canvas| {
            let bounds = R::new(card.x - 24.0, card.y - 24.0, card.w + 48.0, card.h + 56.0); // + shadow
            cv.begin_anim(bounds, scale, card.cx(), oy, 0.0, dy, alpha);

            cv.shadow(card, RAD, 22.0, 8.0, 0.55);
            cv.fill_rrect(card, RAD, theme::BG_POP);
            cv.stroke_rrect(card.inset(0.5, 0.5), RAD - 0.5, theme::HAIRLINE, 1.0);
            ix.hit(card, Hit::Card);

            // Header: logo + title + status.
            let logo = R::new(card.x + 16.0, card.y + 16.0, 40.0, 40.0);
            cv.logo(logo, 12.0);
            let tx = logo.right() + 12.0;
            cv.text("aobs", R::new(tx, card.y + 17.0, 200.0, 22.0), 17.0, Weight::Semibold, theme::TEXT, Align::Left);
            let status = match (state.enabled, state.protecting, state.auto) {
                (false, _, _) => "Защита выключена",
                (true, true, true) => "Идёт звонок — скрываю",
                (true, true, false) => "Скрываю на демонстрации",
                (true, false, _) => "Сплю — жду звонка или стрима",
            };
            let status = crate::i18n::tr(status);
            // Live dot.
            let dot_c = if state.protecting {
                theme::ACCENT
            } else if state.enabled {
                gfx::with_a(theme::ACCENT, 0.4)
            } else {
                theme::TEXT3
            };
            cv.fill_circle(tx + 4.0, card.y + 46.0, 3.5, dot_c);
            cv.text(status, R::new(tx + 13.0, card.y + 37.0, CW - 90.0, 18.0), 12.5, Weight::Regular, theme::TEXT2, Align::Left);

            // Master tile.
            let tile = R::new(card.x + 12.0, card.y + 72.0, CW - 24.0, 72.0);
            widgets::master_tile(cv, tile, on, ix.hover_v(Hit::Tile), ix.press_v(Hit::Tile), &tile_sub);
            ix.hit(tile, Hit::Tile);

            // Group: settings, the pinned switches, quit.
            let mut rows: Vec<Hit> = vec![Hit::Settings];
            rows.extend(pin_rows.iter().map(|(p, _)| Hit::Pin(*p)));
            rows.push(Hit::Quit);
            let grp = R::new(card.x + 12.0, card.y + TOP, CW - 24.0, POP_ROW * rows.len() as f32);
            cv.fill_rrect(grp, 16.0, theme::CELL);
            for (i, h) in rows.iter().copied().enumerate() {
                let row = R::new(grp.x, grp.y + POP_ROW * i as f32, grp.w, POP_ROW);
                // A charge only shows: no hover, no press.
                let info = matches!(h, Hit::Pin(p) if p.is_info());
                let (hv, pv) = if info { (0.0, 0.0) } else { (ix.hover_v(h), ix.press_v(h).max(0.0)) };
                if hv + pv > 0.001 {
                    let rr = if i == 0 { R::new(row.x, row.y, row.w, row.h + 0.5) } else { R::new(row.x, row.y - 0.5, row.w, row.h + 0.5) };
                    cv.push_layer(1.0, Some((grp, 16.0)));
                    cv.fill_rect(rr, rgba(1.0, 1.0, 1.0, 0.05 * hv + 0.06 * pv));
                    cv.pop_layer();
                }
                if i > 0 {
                    pins::group_sep(cv, grp, row.y);
                }
                match h {
                    Hit::Settings => pins::fixed_row(cv, row, Fixed::Settings),
                    Hit::Pin(p) => {
                        let v = pin_rows.iter().find(|(q, _)| *q == p).map_or(0.0, |(_, v)| *v);
                        pins::tray_row(cv, row, p, v, pv, state);
                    }
                    _ => pins::fixed_row(cv, row, Fixed::Quit),
                }
                if !info {
                    ix.hit(row, h);
                }
            }

            cv.end_anim();
        });
        self.ix.end_frame();
    }

    /// The card of one tray number: its row (name, number, meter) and
    /// «Убрать из трея» under it.
    fn paint_stat(&mut self, g: &Gfx, state: &UiState, pin: Pin) {
        let card = self.card();
        let show = self.show.v;
        let alpha = show.clamp(0.0, 1.0);
        let scale = lerp(0.94, 1.0, show);
        let oy = if self.from_bottom { card.bottom() } else { card.y };
        let dy = (1.0 - show) * if self.from_bottom { 8.0 } else { -8.0 };
        let ix = &mut self.ix;
        self.win.draw(g, |cv: &Canvas| {
            let bounds = R::new(card.x - 24.0, card.y - 24.0, card.w + 48.0, card.h + 56.0);
            cv.begin_anim(bounds, scale, card.cx(), oy, 0.0, dy, alpha);
            cv.shadow(card, RAD, 22.0, 8.0, 0.55);
            cv.fill_rrect(card, RAD, theme::BG_POP);
            cv.stroke_rrect(card.inset(0.5, 0.5), RAD - 0.5, theme::HAIRLINE, 1.0);
            ix.hit(card, Hit::Card);

            let rows = stat_rows(pin);
            let grp = R::new(card.x + 12.0, card.y + 12.0, CW - 24.0, POP_ROW * rows.len() as f32);
            cv.fill_rrect(grp, 16.0, theme::CELL);
            let row = R::new(grp.x, grp.y, grp.w, POP_ROW);
            pins::tray_row(cv, row, pin, 0.0, 0.0, state);

            for (i, h) in rows.iter().copied().enumerate().skip(1) {
                let row = R::new(grp.x, grp.y + POP_ROW * i as f32, grp.w, POP_ROW);
                let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
                if hv + pv > 0.001 {
                    cv.push_layer(1.0, Some((grp, 16.0)));
                    cv.fill_rect(R::new(row.x, row.y - 0.5, row.w, row.h + 0.5), rgba(1.0, 1.0, 1.0, 0.05 * hv + 0.06 * pv));
                    cv.pop_layer();
                }
                pins::group_sep(cv, grp, row.y);
                match h {
                    Hit::Pin(p) => pins::tray_row(cv, row, p, 0.0, pv, state),
                    _ => pins::fixed_row(cv, row, Fixed::RemoveFromTray),
                }
                ix.hit(row, h);
            }

            cv.end_anim();
        });
        self.ix.end_frame();
    }
}
