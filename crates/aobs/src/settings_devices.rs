//! The "Девайсы" page of the settings, laid out like a device manager:
//! the window widens, the devices are listed on the left (each with its
//! drawing), and the chosen one fills the right: its picture on top, then
//! tabs — light, keys, knob for a keyboard; buttons and sensitivity for a
//! mouse. Profiles hold every device's settings at once; any key or mouse
//! button can switch them. A picker slides in over the right side for
//! every "value ›" row.

use super::*;
use crate::config::{DevicesCfg, Profile, Remap};
use crate::devices::{self as devs, aula, Device, Kind};
use crate::mediakeys::{self, Press, Turn};
use crate::ui::devart;
use crate::ui::widgets::PROFILES;
use crate::i18n::tr;

/// The card's width on this page (less on a small screen).
pub const WIDE: f32 = 1010.0;
/// The device list on the left.
const SIDE_W: f32 = 248.0;
const GAP: f32 = 24.0;
/// At most this many profiles.
const MAX_PROFILES: usize = crate::config::MAX_PROFILES;
const TILE_H: f32 = 80.0;
const TILE_GAP: f32 = 10.0;
const COLS: usize = 4;
/// Picker rows.
const OROW: f32 = 52.0;
/// The drawing on top of a device.
const HERO_H: f32 = 300.0;
/// Sidebar item.
const NAV_H: f32 = 66.0;
/// The profiles entry of the sidebar.
const NAV_PROFILES: &str = "#profiles";
/// Stand-ins when no keyboard / mouse of a known make is plugged in: the
/// knob, keys and mouse buttons work with any.
const ANY_KB: &str = "#kb";
const ANY_MOUSE: &str = "#mouse";
/// At most this many DPI levels.
const MAX_STAGES: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DevHit {
    /// Main page row: opens the page.
    Open,
    /// Save the profile to a file / add one from a file.
    Export,
    Import,
    /// Start aobs as admin from now on (keys reach Steam and its games).
    Admin,
    /// "Сохранять в мышь" (the chosen mouse's own memory).
    Onboard,
    /// Sidebar item (index into `nav`).
    Nav(u8),
    /// Tab of the chosen device.
    Tab(u8),
    /// A profile tile / pill / "+".
    Profile(u8),
    AddProfile,
    Icon,
    Apps,
    Delete,
    Auto,
    /// The "Переключение в челке" switch.
    BindIsland,
    /// The "Звук переключения" switch.
    BindSound,
    /// What a program's key does while its window is in front (a click:
    /// the next choice).
    BindFocused(u32),
    /// The small button on a bind: copy it into other profiles.
    BindCopy(u32),
    Indicate,
    Turn,
    /// How many knob steps switch a track.
    Ticks,
    Press,
    /// A key / mouse button (drawing, callout or row): what it does.
    Bind(u32),
    /// Read a key that isn't on the drawing, then what it sends.
    RemapAdd,
    /// Record a gesture on the headset's buttons.
    HeadsetRec,
    RemapDel(u8),
    /// Keyboard light: effect tile, brightness / speed dot.
    Mode(u8),
    Bright(u8),
    Speed(u8),
    /// Mouse DPI: pick a level, change it, add / drop one; shift DPI.
    Stage(u8),
    StageDown,
    StageUp,
    StageAdd,
    StageDel,
    ShiftDown,
    ShiftUp,
    /// Report rate (Hz).
    Rate(u16),
    /// A picker row.
    Pick(u8),
    /// A key / a media key in the picker's palette: what the key sends.
    PadKey(u16),
    PadTap(u16),
    /// The profile menu (right click on a profile): outside it, its card,
    /// the name field, a look, "bind a key", a bound key's ✕, delete.
    MenuOff,
    MenuCard,
    MenuName,
    MenuIcon(u8),
    MenuBind,
    MenuUnbind(u32),
    MenuDelete,
    /// Read a key that steps through the profiles.
    NextBind,
    /// ✕ on a key that switches profiles.
    Unbind(u32),
    /// The bell by the charge: its card (outside it, the card, the
    /// field, − / +, save, turn off).
    Bell,
    AlertOff,
    AlertCard,
    AlertField,
    AlertDown,
    AlertUp,
    AlertSave,
    AlertStop,
}

/// The bell's card: at what charge a notice drops.
pub struct AlertCard {
    /// The device it's for.
    pub dev: String,
    /// The percent being typed.
    pub text: String,
    /// Typing replaces it (as opened).
    pub fresh: bool,
}

/// `Capture::ProfileKey` for the key that steps through the profiles.
pub const NEXT_KEY: u8 = u8::MAX;

/// Option ids of the knob's own presses in its bind list: "press:<Press id>".
const PRESS_PRE: &str = "press:";

/// What the picker chooses.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    Icon,
    Apps,
    Indicate,
    Turn,
    Ticks,
    /// What a key / mouse button does.
    Bind(u32),
    /// Which program it starts: the apps the settings know, or any file.
    Run(u32),
    /// The other profiles where the key does the same.
    Copy(u32),
    /// What a program's key does while its window is in front.
    Focused(u32),
}

/// Reading keys: the key to replace then what it sends (`From`, `To`), or
/// the combination a key / button `Combo` will send.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Capture {
    Off,
    From,
    To(u32),
    Combo(u32),
    /// A gesture on the headset (see `headset`).
    Headset,
    /// The key or mouse button that will switch to this profile.
    ProfileKey(u8),
    /// Typing a site's address (`true`) or a text for key `from`.
    Text(u32, bool),
    /// Recording a macro for key `from`.
    Macro(u32),
}

/// The menu over a profile: rename it, pick its look, give it a key.
pub struct Menu {
    pub idx: usize,
    /// Where it was opened (window coordinates).
    pub at: (f32, f32),
    /// The name being typed (saved when the menu closes).
    pub name: String,
    /// The name as it was (Esc puts it back).
    pub was: String,
    /// The whole name is selected: typing replaces it.
    pub fresh: bool,
    /// "Delete" was pressed once: the next press deletes.
    pub confirm: bool,
    /// Closed without saving (deleted, Esc).
    pub dropped: bool,
}

/// A sidebar entry.
struct Nav {
    id: String,
    name: String,
    kind: Kind,
    dev: Option<usize>,
}

fn nav_list(state: &UiState) -> Vec<Nav> {
    let mut v: Vec<Nav> = state
        .devices
        .iter()
        .enumerate()
        .map(|(i, d)| Nav { id: d.id.clone(), name: short_name(&d.name).to_string(), kind: d.kind, dev: Some(i) })
        .collect();
    if !state.devices.iter().any(|d| d.kind == Kind::Keyboard) {
        v.push(Nav { id: ANY_KB.into(), name: tr("Клавиатура").into(), kind: Kind::Keyboard, dev: None });
    }
    if !state.devices.iter().any(|d| d.kind == Kind::Mouse) {
        v.push(Nav { id: ANY_MOUSE.into(), name: tr("Мышь").into(), kind: Kind::Mouse, dev: None });
    }
    v.push(Nav { id: NAV_PROFILES.into(), name: tr("Профили").into(), kind: Kind::Other, dev: None });
    v
}

/// Tabs of a device.
fn tabs(kind: Kind, dev: Option<&Device>) -> &'static [&'static str] {
    match kind {
        Kind::Keyboard if dev.is_some_and(|d| d.light) => &["Подсветка", "Клавиши", "Крутилка"],
        Kind::Keyboard => &["Клавиши", "Крутилка"],
        Kind::Mouse if dev.is_some_and(|d| d.dpi.is_some() || !d.rates.is_empty()) => &["Кнопки", "Чувствительность"],
        Kind::Mouse => &["Кнопки"],
        Kind::Headset if dev.is_some_and(|d| d.id == "plain:0acb") => &["Кнопки"],
        _ => &[],
    }
}

pub struct DevUi {
    pub pick: Option<Pick>,
    pub pick_t: Anim,
    pub pick_scroll: Anim,
    pub pick_h: f32,
    pub capture: Capture,
    /// Selection ring, sliding between the profile tiles.
    pub sel: Anim,
    pub auto_sw: Anim,
    pub binds_sw: Anim,
    pub sound_sw: Anim,
    /// The chosen sidebar entry (device id, or `NAV_PROFILES`).
    pub nav: String,
    /// Highlight sliding between sidebar entries.
    pub nav_a: Anim,
    /// Chosen tab per kind (keyboard, mouse).
    pub tab: [u8; 2],
    pub tab_a: Anim,
    /// Seconds, for the backlight's motion on the drawings.
    pub t: f32,
    pub menu: Option<Menu>,
    pub menu_t: Anim,
    /// A key just bound from the menu: its character isn't for the name.
    eat_char: bool,
    /// A way of showing the profile just picked: show it once
    /// (`UiAction::PreviewIndicate`).
    pub preview: Option<String>,
    /// Typed for "open a site" / "type text" (`Capture::Text`).
    pub text: String,
    /// A macro being recorded: steps, and when the last one came.
    rec: Vec<(u16, bool, u32)>,
    rec_at: Option<std::time::Instant>,
    /// Pick a program for this key (the settings open the file dialog).
    pub ask_file: Option<u32>,
    /// "Сохранять в мышь" switch of the chosen mouse.
    pub onboard_sw: Anim,
    /// The key just pressed for a profile is taken already: (its code,
    /// by what). The same key again replaces it.
    pub clash: Option<(u32, String)>,
    pub alert: Option<AlertCard>,
    pub alert_t: Anim,
    /// Where the bell was drawn last (its card opens under it).
    pub bell_at: std::cell::Cell<(f32, f32)>,
}

fn kind_slot(k: Kind) -> usize {
    if k == Kind::Mouse {
        1
    } else {
        0
    }
}

impl DevUi {
    pub fn new(state: &UiState) -> Self {
        let mut d = Self {
            pick: None,
            pick_t: Anim::new(0.0, 0.36, 0.9),
            pick_scroll: Anim::new(0.0, 0.3, 1.0),
            pick_h: 0.0,
            capture: Capture::Off,
            sel: Anim::new(state.profile_now as f32, 0.34, 0.82),
            auto_sw: Anim::new(if state.dev_cfg.auto_apps { 1.0 } else { 0.0 }, 0.34, 0.8),
            binds_sw: Anim::new(if state.dev_cfg.indicate_binds { 1.0 } else { 0.0 }, 0.34, 0.8),
            sound_sw: Anim::new(if state.dev_cfg.bind_sound { 1.0 } else { 0.0 }, 0.34, 0.8),
            nav: String::new(),
            nav_a: Anim::new(0.0, 0.34, 0.86),
            tab: [0, 0],
            tab_a: Anim::new(0.0, 0.32, 0.86),
            t: 0.0,
            menu: None,
            menu_t: Anim::new(0.0, 0.3, 0.82),
            eat_char: false,
            preview: None,
            text: String::new(),
            rec: Vec::new(),
            rec_at: None,
            ask_file: None,
            onboard_sw: Anim::new(0.0, 0.34, 0.8),
            clash: None,
            alert: None,
            alert_t: Anim::new(0.0, 0.3, 0.82),
            bell_at: std::cell::Cell::new((0.0, 0.0)),
        };
        d.reset_nav(state);
        d
    }

    /// Choose the first device with something to set up.
    pub fn reset_nav(&mut self, state: &UiState) {
        let list = nav_list(state);
        let i = list
            .iter()
            .position(|n| n.dev.and_then(|i| state.devices.get(i)).is_some_and(|d| d.online && !d.plain))
            .unwrap_or(0);
        self.nav = list[i].id.clone();
        self.nav_a = Anim::new(i as f32, 0.34, 0.86);
        let k = kind_slot(list[i].kind);
        self.tab_a = Anim::new(self.tab[k] as f32, 0.32, 0.86);
    }

    /// Choose a sidebar entry by its id ("#profiles" for profiles).
    pub fn choose(&mut self, state: &UiState, id: &str) {
        let list = nav_list(state);
        if let Some(i) = list.iter().position(|n| n.id == id || (id == "mouse" && n.kind == Kind::Mouse) || (id == "kb" && n.kind == Kind::Keyboard) || (id == "headset" && n.kind == Kind::Headset)) {
            self.nav = list[i].id.clone();
            self.nav_a = Anim::new(i as f32, 0.34, 0.86);
        }
    }

    pub fn set_tab(&mut self, kind: Kind, t: u8) {
        let k = kind_slot(kind);
        self.tab[k] = t;
        self.tab_a = Anim::new(t as f32, 0.32, 0.86);
    }

    fn nav_index(&self, list: &[Nav]) -> usize {
        list.iter().position(|n| n.id == self.nav).unwrap_or(0)
    }

    pub fn menu_live(&self) -> bool {
        self.menu.is_some() && self.menu_t.to > 0.5
    }

    /// Open the menu of profile `i` at `at` (closing one already open).
    pub fn open_menu(&mut self, i: usize, at: (f32, f32), state: &UiState) -> Option<UiAction> {
        let a = self.close_menu(state);
        let p = state.dev_cfg.profiles.get(i)?;
        self.menu = Some(Menu { idx: i, at, name: p.name.clone(), was: p.name.clone(), fresh: true, confirm: false, dropped: false });
        self.menu_t = Anim::new(0.0, 0.3, 0.82);
        self.menu_t.set(1.0);
        a
    }

    /// Close the menu, saving the typed name.
    pub fn close_menu(&mut self, state: &UiState) -> Option<UiAction> {
        if !self.menu_live() {
            return None;
        }
        self.menu_t.set(0.0);
        if matches!(self.capture, Capture::ProfileKey(_)) {
            self.set_capture(Capture::Off);
        }
        let mut cfg = state.dev_cfg.clone();
        cfg.fix();
        self.menu_commit(&mut cfg);
        (cfg != state.dev_cfg).then_some(UiAction::SetDevices(cfg))
    }

    /// The typed name into `cfg` (keys that switch to it follow).
    fn menu_commit(&self, cfg: &mut DevicesCfg) {
        if let Some(m) = self.menu.as_ref().filter(|m| !m.dropped) {
            rename(cfg, m.idx, &m.name);
        }
    }

    /// A key while the menu is open (not while reading a key for it).
    pub fn menu_key(&mut self, vk: u32, state: &UiState, out: &mut Vec<UiAction>) {
        self.eat_char = false;
        let ctrl = held_mods() & 1 != 0;
        let Some(m) = self.menu.as_mut() else { return };
        match vk {
            0x08 if ctrl || m.fresh => {
                m.name.clear();
                m.fresh = false;
            }
            0x08 => {
                m.name.pop();
            }
            0x2E if m.fresh => {
                m.name.clear();
                m.fresh = false;
            }
            0x41 if ctrl => m.fresh = !m.name.is_empty(),
            0x0D => out.extend(self.close_menu(state)),
            0x1B => {
                m.name = m.was.clone();
                out.extend(self.close_menu(state));
            }
            _ => {}
        }
    }

    /// A typed character goes into the name.
    pub fn menu_char(&mut self, c: char) {
        if std::mem::take(&mut self.eat_char) {
            return;
        }
        let Some(m) = self.menu.as_mut() else { return };
        if m.fresh {
            m.name.clear();
            m.fresh = false;
        }
        if m.name.chars().count() < NAME_MAX {
            m.name.push(c);
        }
    }

    pub fn alert_live(&self) -> bool {
        self.alert.is_some() && self.alert_t.to > 0.5
    }

    /// Open the bell's card for the chosen device: its level, or the usual one.
    pub fn open_alert(&mut self, state: &UiState) {
        let list = nav_list(state);
        let Some(dev) = list[self.nav_index(&list)].dev.and_then(|i| state.devices.get(i)) else { return };
        let v = state.dev_cfg.battery_alert.get(&dev.id).copied().unwrap_or(crate::config::BATTERY_ALERT);
        self.alert = Some(AlertCard { dev: dev.id.clone(), text: v.to_string(), fresh: true });
        self.alert_t = Anim::new(0.0, 0.3, 0.82);
        self.alert_t.set(1.0);
    }

    pub fn close_alert(&mut self) {
        self.alert_t.set(0.0);
    }

    /// The typed level (1..=99), or None while it isn't one.
    fn alert_value(&self) -> Option<u8> {
        self.alert.as_ref()?.text.parse::<u8>().ok().filter(|v| (1..=99).contains(v))
    }

    /// Step the level by 5 (to the next multiple of 5).
    fn alert_step(&mut self, up: bool) {
        let v = self.alert_value().unwrap_or(crate::config::BATTERY_ALERT) as i32;
        let n = if up { (v / 5 + 1) * 5 } else { (v - 1) / 5 * 5 };
        if let Some(a) = self.alert.as_mut() {
            a.text = n.clamp(5, 95).to_string();
            a.fresh = false;
        }
    }

    /// Save (`Some(level)`) or turn off (`None`) the notice, and close.
    fn alert_commit(&mut self, level: Option<u8>, state: &UiState) -> Option<UiAction> {
        let id = self.alert.as_ref()?.dev.clone();
        self.close_alert();
        let mut cfg = state.dev_cfg.clone();
        match level {
            Some(v) => cfg.battery_alert.insert(id, v),
            None => cfg.battery_alert.remove(&id),
        };
        (cfg != state.dev_cfg).then_some(UiAction::SetDevices(cfg))
    }

    /// A key while the card is open: Enter saves, Esc closes, ↑ ↓ step.
    pub fn alert_key(&mut self, vk: u32, state: &UiState, out: &mut Vec<UiAction>) {
        let Some(a) = self.alert.as_mut() else { return };
        match vk {
            0x08 if a.fresh => {
                a.text.clear();
                a.fresh = false;
            }
            0x08 => {
                a.text.pop();
            }
            0x26 => self.alert_step(true),
            0x28 => self.alert_step(false),
            0x0D => {
                if let Some(v) = self.alert_value() {
                    out.extend(self.alert_commit(Some(v), state));
                }
            }
            0x1B => self.close_alert(),
            _ => {}
        }
    }

    /// A digit typed into the level.
    pub fn alert_char(&mut self, c: char) {
        let Some(a) = self.alert.as_mut() else { return };
        if !c.is_ascii_digit() {
            return;
        }
        if a.fresh {
            a.text.clear();
            a.fresh = false;
        }
        if a.text.len() < 2 {
            a.text.push(c);
        }
    }

    pub fn pick_live(&self) -> bool {
        self.pick.is_some() && self.pick_t.to > 0.5
    }

    pub fn open_pick(&mut self, p: Pick) {
        self.pick = Some(p);
        self.pick_t.set(1.0);
        self.pick_scroll = Anim::new(0.0, 0.3, 1.0);
        self.set_capture(Capture::Off);
    }

    /// Back: from the program list to the key's menu, else out.
    pub fn back_pick(&mut self) {
        match self.pick {
            Some(Pick::Run(from)) => self.open_pick(Pick::Bind(from)),
            _ => self.close_pick(),
        }
    }

    pub fn close_pick(&mut self) {
        self.pick_t.set(0.0);
        if matches!(self.capture, Capture::Combo(_) | Capture::Text(..) | Capture::Macro(_)) {
            self.set_capture(Capture::Off);
        }
    }

    pub fn set_capture(&mut self, c: Capture) {
        // A profile's key may be a gesture on the headset too.
        let rec = |c: Capture| matches!(c, Capture::Headset | Capture::ProfileKey(_));
        if rec(c) != rec(self.capture) {
            crate::headset::set_recording(rec(c));
        }
        if matches!(c, Capture::Macro(_)) && c != self.capture {
            self.rec.clear();
            self.rec_at = None;
        }
        self.capture = c;
        self.clash = None;
        use std::sync::atomic::Ordering::Relaxed;
        mediakeys::CAPTURE.store(c != Capture::Off, Relaxed);
        let combo = matches!(c, Capture::From | Capture::To(_) | Capture::Combo(_) | Capture::ProfileKey(_));
        mediakeys::KEY_CAPTURE.store(combo, Relaxed);
        mediakeys::KNOB_TAPPED.store(false, Relaxed);
        mediakeys::KNOB_CAPTURE.store(matches!(c, Capture::ProfileKey(_)), Relaxed);
    }

    /// The knob pressed or a headset gesture made while reading a
    /// profile's key: that's the key.
    pub fn take_knob(&mut self, state: &UiState) -> Option<UiAction> {
        let Capture::ProfileKey(i) = self.capture else { return None };
        let code = if mediakeys::KNOB_TAPPED.swap(false, std::sync::atomic::Ordering::Relaxed) {
            mediakeys::KNOB_PRESS
        } else {
            crate::headset::take_recorded()?
        };
        let mut out = Vec::new();
        if !self.bind_profile_key(i, code, state, &mut out) && self.capture == Capture::ProfileKey(i) {
            // Warned: the same gesture again replaces it.
            crate::headset::set_recording(true);
        }
        out.pop()
    }

    /// `code` switches to profile `i` (`NEXT_KEY`: to the next one) in every
    /// profile. Taken already: warn first, bind on the same key again.
    /// True: bound.
    fn bind_profile_key(&mut self, i: u8, code: u32, state: &UiState, out: &mut Vec<UiAction>) -> bool {
        let mut cfg = state.dev_cfg.clone();
        cfg.fix();
        self.menu_commit(&mut cfg);
        let act = if i == NEXT_KEY { Some("profile:next".to_string()) } else { cfg.profiles.get(i as usize).map(|p| format!("profile:{}", p.name)) };
        let Some(act) = act else {
            self.set_capture(Capture::Off);
            return false;
        };
        if let Some(what) = clash_of(&cfg, code, &act) {
            if self.clash.as_ref().map(|c| c.0) != Some(code) {
                self.clash = Some((code, what));
                return false;
            }
        }
        set_bind(&mut cfg, 0, code, Some(Remap { from: code, to: 0, mods: 0, act, ..Default::default() }));
        out.push(UiAction::SetDevices(cfg));
        self.set_capture(Capture::Off);
        true
    }

    /// A gesture just recorded on the headset: bind it (play / pause until
    /// another action is picked) and open the picker for it.
    pub fn take_headset(&mut self, state: &UiState) -> Option<UiAction> {
        if self.capture != Capture::Headset {
            return None;
        }
        let code = crate::headset::take_recorded()?;
        self.set_capture(Capture::Off);
        let mut cfg = state.dev_cfg.clone();
        cfg.fix();
        let pi = state.profile_now.min(cfg.profiles.len() - 1);
        if bind_of(&cfg.profiles[pi], code).is_none() {
            set_bind(&mut cfg, pi, code, Some(Remap { from: code, act: "tap:179".into(), ..Default::default() }));
        }
        self.open_pick(Pick::Bind(code));
        (cfg != state.dev_cfg).then_some(UiAction::SetDevices(cfg))
    }

    pub fn scroll_pick(&mut self, d: f32, vp_h: f32) {
        let max = (self.pick_h - vp_h).max(0.0);
        self.pick_scroll.set((self.pick_scroll.to - d * 90.0).clamp(0.0, max));
    }

    /// Follow the real state; true while something moves. `shown`: the
    /// page is on screen (the backlight drawings play).
    pub fn step(&mut self, dt: f32, state: &UiState, ix: &Interact<Hit>, shown: bool) -> bool {
        self.sel.set(state.profile_now as f32);
        if !ix.is_pressed(Hit::Dev(DevHit::Auto)) {
            self.auto_sw.set_bool(state.dev_cfg.auto_apps);
        }
        if !ix.is_pressed(Hit::Dev(DevHit::BindIsland)) {
            self.binds_sw.set_bool(state.dev_cfg.indicate_binds);
        }
        if !ix.is_pressed(Hit::Dev(DevHit::BindSound)) {
            self.sound_sw.set_bool(state.dev_cfg.bind_sound);
        }
        if self.pick.is_some() && self.pick_t.to < 0.5 && self.pick_t.v < 0.02 {
            self.pick = None;
        }
        if self.menu.is_some() && self.menu_t.to < 0.5 && self.menu_t.v < 0.02 {
            self.menu = None;
        }
        if self.menu.as_ref().is_some_and(|m| m.idx >= state.dev_cfg.profiles.len()) {
            self.menu = None;
        }
        // The card goes with its device page.
        if self.alert.as_ref().is_some_and(|a| a.dev != self.nav) {
            self.alert_t.set(0.0);
        }
        if self.alert.is_some() && self.alert_t.to < 0.5 && self.alert_t.v < 0.02 {
            self.alert = None;
        }
        let list = nav_list(state);
        if !list.iter().any(|n| n.id == self.nav) {
            // Unplugged: go to what's there.
            self.reset_nav(state);
        }
        let i = self.nav_index(&list);
        self.nav_a.set(i as f32);
        let k = kind_slot(list[i].kind);
        self.tab_a.set(self.tab[k] as f32);
        let mut m = self.sel.step(dt);
        m |= self.auto_sw.step(dt);
        m |= self.binds_sw.step(dt);
        m |= self.sound_sw.step(dt);
        if !ix.is_pressed(Hit::Dev(DevHit::Onboard)) {
            self.onboard_sw.set_bool(state.dev_cfg.onboard.contains(&self.nav));
        }
        m |= self.onboard_sw.step(dt);
        m |= self.pick_t.step(dt);
        m |= self.menu_t.step(dt);
        m |= self.alert_t.step(dt);
        m |= self.pick_scroll.step(dt);
        m |= self.nav_a.step(dt);
        m |= self.tab_a.step(dt);
        // Recording: show the presses as they come; a knob press may come.
        m |= self.capture == Capture::Headset || matches!(self.capture, Capture::ProfileKey(_));
        if shown && !crate::config::perf() {
            let p = state.dev_cfg.profiles.get(state.profile_now);
            let lit = state.devices.iter().any(|d| d.light && d.online);
            if lit && p.is_some_and(|p| devart::light_moves(p.light[0])) {
                self.t += dt;
                m = true;
            }
        }
        m
    }

    /// A click on the page or the picker. Returns the new settings, if any.
    pub fn on_click(&mut self, h: DevHit, state: &UiState, rows: &[Row]) -> Option<UiAction> {
        let mut cfg = state.dev_cfg.clone();
        cfg.fix();
        let pi = state.profile_now.min(cfg.profiles.len() - 1);
        let list = nav_list(state);
        let cur = &list[self.nav_index(&list)];
        let dev = cur.dev.and_then(|i| state.devices.get(i));
        match h {
            DevHit::Open => return None,
            DevHit::Export => return Some(UiAction::ExportProfile),
            DevHit::Onboard => {
                let id = dev?.id.clone();
                let on = !cfg.onboard.contains(&id);
                cfg.onboard.retain(|d| *d != id);
                if on {
                    cfg.onboard.push(id);
                }
                self.onboard_sw.set_bool(on);
            }
            DevHit::Import => return Some(UiAction::ImportProfile),
            DevHit::Admin => return Some(UiAction::SetRunAsAdmin(!state.run_as_admin)),
            DevHit::Nav(i) => {
                if let Some(n) = list.get(i as usize) {
                    self.nav = n.id.clone();
                    self.close_pick();
                    self.set_capture(Capture::Off);
                }
                return None;
            }
            DevHit::Tab(t) => {
                self.tab[kind_slot(cur.kind)] = t;
                self.set_capture(Capture::Off);
                return None;
            }
            DevHit::Profile(i) => {
                if i as usize == state.profile_now {
                    return None;
                }
                cfg.active = i as usize;
            }
            DevHit::AddProfile => {
                if cfg.profiles.len() >= MAX_PROFILES {
                    return None;
                }
                // A copy of the current one with the next unused look.
                let mut p = cfg.profiles[pi].clone();
                let icon = PROFILES.iter().find(|l| !cfg.profiles.iter().any(|q| q.icon == l.0)).unwrap_or(&PROFILES[1]);
                p.icon = icon.0.into();
                p.name = unique_name(&cfg, tr(icon.1), usize::MAX);
                p.apps.clear();
                cfg.profiles.push(p);
                cfg.active = cfg.profiles.len() - 1;
            }
            DevHit::Delete => {
                if !delete_profile(&mut cfg, pi) {
                    return None;
                }
            }
            DevHit::NextBind => {
                self.set_capture(if self.capture == Capture::ProfileKey(NEXT_KEY) { Capture::Off } else { Capture::ProfileKey(NEXT_KEY) });
                return None;
            }
            DevHit::Bell => {
                self.open_alert(state);
                return None;
            }
            DevHit::AlertOff => {
                self.close_alert();
                return None;
            }
            DevHit::AlertCard => return None,
            DevHit::AlertField => {
                if let Some(a) = self.alert.as_mut() {
                    a.fresh = !a.fresh;
                }
                return None;
            }
            DevHit::AlertDown | DevHit::AlertUp => {
                self.alert_step(h == DevHit::AlertUp);
                return None;
            }
            DevHit::AlertSave => {
                let v = self.alert_value().unwrap_or(crate::config::BATTERY_ALERT);
                return self.alert_commit(Some(v), state);
            }
            DevHit::AlertStop => return self.alert_commit(None, state),
            DevHit::MenuOff => return self.close_menu(state),
            DevHit::MenuCard => return None,
            DevHit::MenuName => {
                if let Some(m) = self.menu.as_mut() {
                    m.fresh = false;
                }
                return None;
            }
            DevHit::MenuIcon(k) => {
                let look = PROFILES.get(k as usize)?;
                let m = self.menu.as_mut()?;
                let i = m.idx;
                let cur_icon = cfg.profiles.get(i)?.icon.clone();
                let old = PROFILES.iter().find(|l| l.0 == cur_icon);
                // A name that only said what the old look was follows the new one.
                let t = m.name.trim();
                let auto = t.is_empty() || old.is_some_and(|l| [l.1, tr(l.1)].iter().any(|n| t == *n || t.strip_prefix(n).is_some_and(|r| r.trim().parse::<u32>().is_ok())));
                if auto {
                    m.name = tr(look.1).into();
                    m.fresh = true;
                }
                cfg.profiles[i].icon = look.0.into();
                self.menu_commit(&mut cfg);
            }
            DevHit::MenuBind => {
                let i = self.menu.as_ref()?.idx as u8;
                self.set_capture(if self.capture == Capture::ProfileKey(i) { Capture::Off } else { Capture::ProfileKey(i) });
                return None;
            }
            DevHit::MenuUnbind(vk) => {
                self.menu_commit(&mut cfg);
                set_bind(&mut cfg, 0, vk, None);
            }
            DevHit::Unbind(code) => set_bind(&mut cfg, 0, code, None),
            DevHit::MenuDelete => {
                let m = self.menu.as_mut()?;
                if !m.confirm {
                    m.confirm = true;
                    return None;
                }
                let i = m.idx;
                m.dropped = true;
                if !delete_profile(&mut cfg, i) {
                    return None;
                }
                self.menu_t.set(0.0);
                self.set_capture(Capture::Off);
            }
            DevHit::Auto => {
                cfg.auto_apps = !cfg.auto_apps;
                self.auto_sw.set_bool(cfg.auto_apps);
            }
            DevHit::BindIsland => {
                cfg.indicate_binds = !cfg.indicate_binds;
                self.binds_sw.set_bool(cfg.indicate_binds);
            }
            DevHit::BindCopy(from) => self.open_pick(Pick::Copy(from)),
            DevHit::BindFocused(from) => self.open_pick(Pick::Focused(from)),
            DevHit::BindSound => {
                cfg.bind_sound = !cfg.bind_sound;
                self.sound_sw.set_bool(cfg.bind_sound);
            }
            DevHit::Icon => self.open_pick(Pick::Icon),
            DevHit::Apps => self.open_pick(Pick::Apps),
            DevHit::Indicate => self.open_pick(Pick::Indicate),
            DevHit::Turn => self.open_pick(Pick::Turn),
            DevHit::Ticks => self.open_pick(Pick::Ticks),
            DevHit::Press => self.open_pick(Pick::Bind(mediakeys::KNOB_PRESS)),
            DevHit::Bind(vk) => self.open_pick(Pick::Bind(vk)),
            DevHit::RemapAdd => {
                self.set_capture(if self.capture == Capture::Off { Capture::From } else { Capture::Off });
                return None;
            }
            DevHit::HeadsetRec => {
                self.set_capture(if self.capture == Capture::Headset { Capture::Off } else { Capture::Headset });
                return None;
            }
            DevHit::RemapDel(i) => {
                let from = cfg.profiles[pi].remaps.get(i as usize)?.from;
                set_bind(&mut cfg, pi, from, None);
            }
            // The one shown again: Fn+\ on the board may have changed it.
            DevHit::Mode(m) if cfg.profiles[pi].light[0] == m => return Some(UiAction::Relight),
            DevHit::Mode(m) => cfg.profiles[pi].light[0] = m,
            DevHit::Bright(b) => cfg.profiles[pi].light[1] = b.min(4),
            DevHit::Speed(s) => cfg.profiles[pi].light[2] = s.min(4),
            DevHit::Stage(_) | DevHit::StageDown | DevHit::StageUp | DevHit::StageAdd | DevHit::StageDel | DevHit::ShiftDown | DevHit::ShiftUp => {
                let dev = dev?;
                let dpi = dev.dpi?;
                let p = &mut cfg.profiles[pi];
                let mut stages = devs::dpi_stages(p, dev);
                let now = p.dpi.get(&dev.id).copied().unwrap_or(dpi.now);
                let at = stages.iter().position(|&s| s == now);
                match h {
                    DevHit::Stage(i) => {
                        p.dpi.insert(dev.id.clone(), *stages.get(i as usize)?);
                    }
                    DevHit::StageDown | DevHit::StageUp => {
                        let up = h == DevHit::StageUp;
                        let mut next = dpi_step(now, dpi.min, dpi.max, up);
                        // Never onto another level.
                        while stages.contains(&next) && next != now {
                            let n2 = dpi_step(next, dpi.min, dpi.max, up);
                            if n2 == next {
                                return None;
                            }
                            next = n2;
                        }
                        if next == now {
                            return None;
                        }
                        match at {
                            Some(i) => stages[i] = next,
                            None => stages.push(next),
                        }
                        stages.sort_unstable();
                        p.dpi_stages.insert(dev.id.clone(), stages);
                        p.dpi.insert(dev.id.clone(), next);
                    }
                    DevHit::StageAdd => {
                        if stages.len() >= MAX_STAGES {
                            return None;
                        }
                        let top = *stages.last()?;
                        let mut next = dpi_step(top, dpi.min, dpi.max, true);
                        if next == top {
                            next = dpi_step(*stages.first()?, dpi.min, dpi.max, false);
                        }
                        if stages.contains(&next) {
                            return None;
                        }
                        stages.push(next);
                        stages.sort_unstable();
                        p.dpi_stages.insert(dev.id.clone(), stages);
                        p.dpi.insert(dev.id.clone(), next);
                    }
                    DevHit::StageDel => {
                        let i = at?;
                        if stages.len() < 2 {
                            return None;
                        }
                        stages.remove(i);
                        let to = stages[i.min(stages.len() - 1)];
                        p.dpi_stages.insert(dev.id.clone(), stages);
                        p.dpi.insert(dev.id.clone(), to);
                    }
                    _ => {
                        let now = p.dpi_shift.get(&dev.id).copied().unwrap_or(devs::DPI_SHIFT);
                        let next = dpi_step(now, dpi.min, dpi.max, h == DevHit::ShiftUp);
                        p.dpi_shift.insert(dev.id.clone(), next);
                    }
                }
            }
            DevHit::Rate(hz) => {
                let dev = dev?;
                cfg.profiles[pi].rate.insert(dev.id.clone(), hz);
            }
            DevHit::PadKey(_) | DevHit::PadTap(_) => {
                let Some(Pick::Bind(from)) = self.pick else { return None };
                let r = match h {
                    DevHit::PadKey(vk) if vk as u32 == from => None,
                    DevHit::PadKey(vk) => Some(Remap { from, to: vk as u32, mods: 0, act: String::new(), ..Default::default() }),
                    DevHit::PadTap(vk) => Some(Remap { from, to: 0, mods: 0, act: format!("tap:{vk}"), ..Default::default() }),
                    _ => None,
                };
                set_bind(&mut cfg, pi, from, r);
                self.close_pick();
            }
            DevHit::Pick(i) => {
                let pick = self.pick?;
                let opts = options(pick, state, rows, None);
                let o = opts.get(i as usize)?;
                let mut close = true;
                match pick {
                    Pick::Icon => {
                        let look = PROFILES.iter().find(|l| l.0 == o.id)?;
                        let old = cfg.profiles[pi].name.clone();
                        let name = unique_name(&state.dev_cfg, tr(look.1), pi);
                        cfg.profiles[pi].icon = look.0.into();
                        cfg.profiles[pi].name = name.clone();
                        // Keys that switch to it follow the new name.
                        let (from, to) = (format!("profile:{old}"), format!("profile:{name}"));
                        for p in &mut cfg.profiles {
                            for r in &mut p.remaps {
                                if r.act == from {
                                    r.act = to.clone();
                                }
                            }
                        }
                    }
                    Pick::Focused(from) => {
                        let r = cfg.profiles[pi].remaps.iter_mut().find(|r| r.from == from && r.act.starts_with("run:"))?;
                        r.focused = o.id.clone();
                    }
                    Pick::Copy(from) => {
                        close = false;
                        let j: usize = o.id.parse().ok()?;
                        let rm = bind_of(&cfg.profiles[pi], from).cloned()?;
                        set_bind(&mut cfg, j, from, (!o.on).then_some(rm));
                    }
                    Pick::Apps => {
                        close = false;
                        let exe = o.id.clone();
                        let p = &mut cfg.profiles[pi];
                        if p.apps.contains(&exe) {
                            p.apps.retain(|a| *a != exe);
                        } else {
                            p.apps.push(exe.clone());
                            // One profile per app.
                            for (j, q) in cfg.profiles.iter_mut().enumerate() {
                                if j != pi {
                                    q.apps.retain(|a| *a != exe);
                                }
                            }
                            cfg.auto_apps = true;
                        }
                    }
                    Pick::Indicate => {
                        close = false;
                        if o.id == "screen" {
                            cfg.indicate_screen = !cfg.indicate_screen;
                        } else {
                            cfg.indicate = o.id.clone();
                        }
                        // Show it right away, as it will look.
                        if o.id != "none" && !(o.id == "screen" && !cfg.indicate_screen) {
                            self.preview = Some(o.id.clone());
                        }
                    }
                    Pick::Turn => cfg.profiles[pi].knob_turn = o.id.clone(),
                    Pick::Ticks => cfg.profiles[pi].knob_ticks = o.id.parse().ok()?,
                    Pick::Run(from) => match o.id.strip_prefix("app:").and_then(|i| i.parse::<usize>().ok()) {
                        Some(i) => {
                            let path = rows.get(i).and_then(|r| r.app.path.clone())?;
                            set_run(&mut cfg, pi, from, path);
                        }
                        None => {
                            self.ask_file = Some(from);
                            return None;
                        }
                    },
                    Pick::Bind(from) => match o.id.as_str() {
                        "default" => set_bind(&mut cfg, pi, from, None),
                        // The knob's own presses: a bind gives way to the one chosen.
                        id if from == mediakeys::KNOB_PRESS && id.starts_with(PRESS_PRE) => {
                            set_bind(&mut cfg, pi, from, None);
                            cfg.profiles[pi].knob_press = id[PRESS_PRE.len()..].to_string();
                        }
                        "run" => {
                            self.open_pick(Pick::Run(from));
                            return None;
                        }
                        "url" | "text" => {
                            let url = o.id == "url";
                            // A click on it again: done.
                            if self.capture == Capture::Text(from, url) {
                                return self.text_commit(state);
                            }
                            let pre = if url { "url:" } else { "text:" };
                            self.text = bind_of(&cfg.profiles[pi], from).and_then(|r| r.act.strip_prefix(pre)).unwrap_or("").to_string();
                            self.set_capture(Capture::Text(from, url));
                            return None;
                        }
                        "macro:rec" => {
                            if self.capture == Capture::Macro(from) {
                                return self.macro_commit(state);
                            }
                            self.set_capture(Capture::Macro(from));
                            return None;
                        }
                        "repeat" => {
                            close = false;
                            let name = bind_of(&cfg.profiles[pi], from).and_then(|r| r.act.strip_prefix("macro:")).map(String::from);
                            if let Some(m) = cfg.macros.iter_mut().find(|m| Some(&m.name) == name.as_ref()) {
                                m.repeat = next_repeat(&m.repeat).into();
                            }
                        }
                        "combo" => {
                            self.set_capture(if self.capture == Capture::Combo(from) { Capture::Off } else { Capture::Combo(from) });
                            return None;
                        }
                        id => {
                            let r = if let Some(k) = id.strip_prefix("keys:") {
                                let mut it = k.split(':').map(|x| x.parse::<u32>().unwrap_or(0));
                                let (to, mods) = (it.next().unwrap_or(0), it.next().unwrap_or(0) as u8);
                                Remap { from, to, mods, act: String::new(), ..Default::default() }
                            } else {
                                Remap { from, to: 0, mods: 0, act: id.to_string(), ..Default::default() }
                            };
                            set_bind(&mut cfg, pi, from, Some(r));
                        }
                    },
                }
                if close {
                    self.close_pick();
                }
            }
        }
        (cfg != state.dev_cfg).then_some(UiAction::SetDevices(cfg))
    }

    /// A key while reading one; `mods`: held with it, if known (else read
    /// now). True: the key was taken.
    pub fn on_key(&mut self, vk: u32, mods: Option<u8>, state: &UiState, out: &mut Vec<UiAction>) -> bool {
        let held_mods = || mods.unwrap_or_else(held_mods);
        match self.capture {
            Capture::Off => false,
            _ if vk == 0x1B => {
                self.set_capture(Capture::Off);
                true
            }
            Capture::Text(..) => {
                self.text_key(vk, state, out);
                true
            }
            Capture::Macro(_) => {
                self.rec_key(vk, false);
                true
            }
            // The headset's own volume keys come here too: let them be.
            Capture::Headset => false,
            _ if mediakeys::is_modifier(vk) => true, // wait for the key itself
            Capture::From => {
                self.set_capture(Capture::To(vk));
                true
            }
            // The knob's turn and the headset's buttons: the headset makes a
            // gesture of them (`take_knob`).
            Capture::ProfileKey(_) if vk == 0xAE || vk == 0xAF => false,
            Capture::ProfileKey(i) => {
                // The hook takes the knob itself; without it the knob comes as Mute.
                let hooked = mediakeys::HOOKED.load(std::sync::atomic::Ordering::Relaxed);
                let code = if vk == 0xAD && !hooked { mediakeys::KNOB_PRESS } else { mediakeys::combo_code(vk, held_mods()) };
                if self.bind_profile_key(i, code, state, out) {
                    // Its WM_CHAR follows (not if the hook took it): not a
                    // letter of the name.
                    self.eat_char = mods.is_none();
                }
                true
            }
            Capture::To(from) | Capture::Combo(from) => {
                let combo = matches!(self.capture, Capture::Combo(_));
                let mods = held_mods();
                let mut cfg = state.dev_cfg.clone();
                cfg.fix();
                let pi = state.profile_now.min(cfg.profiles.len() - 1);
                let same = vk == from && mods == 0;
                set_bind(&mut cfg, pi, from, (!same).then(|| Remap { from, to: vk, mods, act: String::new(), ..Default::default() }));
                out.push(UiAction::SetDevices(cfg));
                self.set_capture(Capture::Off);
                if combo {
                    self.close_pick();
                }
                true
            }
        }
    }

    /// A key while typing an address or a text.
    fn text_key(&mut self, vk: u32, state: &UiState, out: &mut Vec<UiAction>) {
        let ctrl = held_mods() & 1 != 0;
        match vk {
            0x0D => out.extend(self.text_commit(state)),
            0x08 if ctrl => self.text.clear(),
            0x08 => {
                self.text.pop();
            }
            0x56 if ctrl => {
                if let Some(t) = clipboard_text() {
                    let url = matches!(self.capture, Capture::Text(_, true));
                    let t = if url { t.trim().to_string() } else { t.replace("\r\n", "\n") };
                    self.text.push_str(&t);
                    trim_to(&mut self.text, TEXT_MAX);
                }
            }
            _ => {}
        }
    }

    /// A typed character (`Capture::Text`).
    pub fn text_char(&mut self, c: char) {
        if matches!(self.capture, Capture::Text(..)) && self.text.chars().count() < TEXT_MAX {
            self.text.push(c);
        }
    }

    /// The typed address / text onto the key.
    fn text_commit(&mut self, state: &UiState) -> Option<UiAction> {
        let Capture::Text(from, url) = self.capture else { return None };
        self.set_capture(Capture::Off);
        let t = if url { self.text.trim().to_string() } else { self.text.clone() };
        if t.trim().is_empty() {
            return None;
        }
        let mut cfg = state.dev_cfg.clone();
        cfg.fix();
        let pi = state.profile_now.min(cfg.profiles.len() - 1);
        let act = format!("{}:{t}", if url { "url" } else { "text" });
        set_bind(&mut cfg, pi, from, Some(Remap { from, to: 0, mods: 0, act, ..Default::default() }));
        self.close_pick();
        (cfg != state.dev_cfg).then_some(UiAction::SetDevices(cfg))
    }

    /// A key went down / up while recording a macro.
    pub fn rec_key(&mut self, vk: u32, up: bool) {
        if !matches!(self.capture, Capture::Macro(_)) || vk == 0 || vk > 0xFE || self.rec.len() >= REC_MAX {
            return;
        }
        let vk = vk as u16;
        // Auto-repeat, or a release of a key pressed before recording.
        if rec_down(&self.rec, vk) != up {
            return;
        }
        let now = std::time::Instant::now();
        let ms = self.rec_at.map_or(0, |t| now.duration_since(t).as_millis().min(10_000) as u32);
        self.rec_at = Some(now);
        self.rec.push((vk, up, ms));
    }

    /// The recorded macro onto the key (the picker stays: how it repeats).
    fn macro_commit(&mut self, state: &UiState) -> Option<UiAction> {
        let Capture::Macro(from) = self.capture else { return None };
        let mut steps = std::mem::take(&mut self.rec);
        self.set_capture(Capture::Off);
        // Keys still down at the end are let go.
        let held: Vec<u16> = steps.iter().map(|s| s.0).filter(|&k| rec_down(&steps, k)).collect::<Vec<_>>();
        let mut seen = Vec::new();
        for k in held.into_iter().rev() {
            if !seen.contains(&k) {
                seen.push(k);
                steps.push((k, true, 20));
            }
        }
        if steps.is_empty() {
            return None;
        }
        let mut cfg = state.dev_cfg.clone();
        cfg.fix();
        let pi = state.profile_now.min(cfg.profiles.len() - 1);
        let name = (1..).map(|i| tf!("Макрос {}", i)).find(|n| !cfg.macros.iter().any(|m| m.name == *n)).unwrap_or_default();
        cfg.macros.push(crate::config::Macro { name: name.clone(), steps, repeat: "once".into() });
        set_bind(&mut cfg, pi, from, Some(Remap { from, to: 0, mods: 0, act: format!("macro:{name}"), ..Default::default() }));
        (cfg != state.dev_cfg).then_some(UiAction::SetDevices(cfg))
    }

    /// The program picked in the file dialog onto the key.
    pub fn file_chosen(&mut self, from: u32, path: String, state: &UiState) -> Option<UiAction> {
        let mut cfg = state.dev_cfg.clone();
        cfg.fix();
        let pi = state.profile_now.min(cfg.profiles.len() - 1);
        set_run(&mut cfg, pi, from, path);
        self.close_pick();
        (cfg != state.dev_cfg).then_some(UiAction::SetDevices(cfg))
    }

    /// The picker's header title.
    pub fn pick_title(&self) -> String {
        match self.pick {
            Some(Pick::Icon) => tr("Значок").into(),
            Some(Pick::Apps) => tr("Приложения").into(),
            Some(Pick::Indicate) => tr("Показ").into(),
            Some(Pick::Turn) => tr("Поворот крутилки").into(),
            Some(Pick::Ticks) => tr("Чувствительность").into(),
            Some(Pick::Bind(mediakeys::KNOB_PRESS)) => tr("Нажатие").into(),
            Some(Pick::Bind(vk)) => mediakeys::key_name(vk, 0),
            Some(Pick::Run(_)) => tr("Программа").into(),
            Some(Pick::Copy(_)) => tr("В другие профили").into(),
            Some(Pick::Focused(_)) => tr("Если окно уже впереди").into(),
            None => String::new(),
        }
    }
}

/// Set what key / button `from` does in profile `pi` (`None`: as usual).
/// Profile switches live in every profile at once, so the same key
/// switches back and forth. A switch's bind goes to the other profiles
/// too, where the key is free (or still holds this one's old bind); taken
/// off, it goes only here.
/// Key `from` starts `path`; a program it started before passes on what the
/// key does while the window is in front.
fn set_run(cfg: &mut DevicesCfg, pi: usize, from: u32, path: String) {
    let focused = bind_of(&cfg.profiles[pi], from).filter(|r| r.act.starts_with("run:")).map(|r| r.focused.clone()).unwrap_or_default();
    set_bind(cfg, pi, from, Some(Remap { from, act: format!("run:{path}"), focused, ..Default::default() }));
}

fn set_bind(cfg: &mut DevicesCfg, pi: usize, from: u32, r: Option<Remap>) {
    let old = bind_of(&cfg.profiles[pi], from).cloned();
    let r_pin = r.clone().filter(|r| r.act.starts_with(mediakeys::PIN_PRE));
    let global = |r: &Remap| r.act.starts_with("profile:");
    let was_global = cfg.profiles[pi].remaps.iter().any(|x| x.from == from && global(x));
    let now_global = r.as_ref().is_some_and(global);
    if was_global || now_global {
        for p in &mut cfg.profiles {
            p.remaps.retain(|x| !(x.from == from && (global(x) || now_global)));
        }
    }
    cfg.profiles[pi].remaps.retain(|x| x.from != from);
    if let Some(r) = r {
        if now_global {
            for p in &mut cfg.profiles {
                p.remaps.push(r.clone());
            }
        } else {
            cfg.profiles[pi].remaps.push(r);
        }
    }
    if let Some(r) = r_pin {
        for (j, q) in cfg.profiles.iter_mut().enumerate() {
            let theirs = q.remaps.iter().find(|x| x.from == from);
            if j != pi && (theirs.is_none() || theirs == old.as_ref()) {
                q.remaps.retain(|x| x.from != from);
                q.remaps.push(r.clone());
            }
        }
    }
}

/// Longest address / text a key types.
const TEXT_MAX: usize = 2000;
/// Most steps in a macro.
const REC_MAX: usize = 400;

/// Is `vk` held down after these steps?
fn rec_down(steps: &[(u16, bool, u32)], vk: u16) -> bool {
    steps.iter().rev().find(|s| s.0 == vk).is_some_and(|s| !s.1)
}

fn trim_to(s: &mut String, max: usize) {
    if let Some((i, _)) = s.char_indices().nth(max) {
        s.truncate(i);
    }
}

/// How a macro repeats, and the next way round.
const REPEATS: [(&str, &str); 3] = [("once", "Один раз"), ("hold", "Пока держишь"), ("toggle", "Нажал — идёт, нажал — стоп")];

fn next_repeat(r: &str) -> &'static str {
    let i = REPEATS.iter().position(|x| x.0 == r).unwrap_or(0);
    REPEATS[(i + 1) % REPEATS.len()].0
}

/// A program's key pressed while its window is in front (`Remap::focused`).
const FOCUSED: [(&str, &str); 4] = [("", "Ничего не делать"), ("min", "Свернуть"), ("close", "Закрыть"), ("move", "Перенести на другой монитор")];


/// Text on the clipboard, if any.
fn clipboard_text() -> Option<String> {
    use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        OpenClipboard(HWND::default()).ok()?;
        let out = (|| {
            let h: HANDLE = GetClipboardData(CF_UNICODETEXT).ok()?;
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(g);
            Some(s)
        })();
        let _ = CloseClipboard();
        out
    }
}

/// A file's name without its folder and extension.
fn file_stem(p: &str) -> String {
    std::path::Path::new(p).file_stem().map_or_else(|| p.to_string(), |s| s.to_string_lossy().into_owned())
}

/// At most `n` characters, with "…" if cut.
fn clip(s: &str, n: usize) -> String {
    let one_line = s.replace('\n', " ");
    if one_line.chars().count() <= n {
        one_line
    } else {
        one_line.chars().take(n).collect::<String>() + "…"
    }
}

/// Ctrl / Shift / Alt / Win held now (bits as in `Remap::mods`).
fn held_mods() -> u8 {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
    let down = |vk: i32| unsafe { GetKeyState(vk) } < 0;
    let mut m = 0;
    if down(0x11) {
        m |= 1;
    }
    if down(0x10) {
        m |= 2;
    }
    if down(0x12) {
        m |= 4;
    }
    if down(0x5B) || down(0x5C) {
        m |= 8;
    }
    m
}

/// `base`, or "base 2", "base 3"… not taken by another profile than `skip`.
fn unique_name(cfg: &DevicesCfg, base: &str, skip: usize) -> String {
    let taken = |n: &str| cfg.profiles.iter().enumerate().any(|(i, p)| i != skip && p.name == n);
    if !taken(base) {
        return base.into();
    }
    (2..).map(|k| format!("{base} {k}")).find(|n| !taken(n)).unwrap_or_else(|| base.into())
}

/// Longest profile name.
const NAME_MAX: usize = 24;

/// Rename profile `i` to `name` (trimmed; empty keeps the old one, a taken
/// one gets a number). Keys that switch to it follow the new name.
fn rename(cfg: &mut DevicesCfg, i: usize, name: &str) {
    let t = name.trim();
    let Some(old) = cfg.profiles.get(i).map(|p| p.name.clone()) else { return };
    if t.is_empty() || t == old {
        return;
    }
    let new = unique_name(cfg, t, i);
    let (from, to) = (format!("profile:{old}"), format!("profile:{new}"));
    for p in &mut cfg.profiles {
        for r in &mut p.remaps {
            if r.act == from {
                r.act = to.clone();
            }
        }
    }
    cfg.profiles[i].name = new;
}

/// Delete profile `i` (never the last one); keys that switched to it do
/// nothing now. False: nothing deleted.
fn delete_profile(cfg: &mut DevicesCfg, i: usize) -> bool {
    if cfg.profiles.len() < 2 || i >= cfg.profiles.len() {
        return false;
    }
    let gone = cfg.profiles.remove(i).name;
    let act = format!("profile:{gone}");
    for p in &mut cfg.profiles {
        p.remaps.retain(|r| r.act != act);
    }
    if cfg.active > i || (cfg.active == i && i > 0) {
        cfg.active -= 1;
    }
    true
}

/// The keys / mouse buttons that switch to profile `i`.
fn profile_keys(cfg: &DevicesCfg, i: usize) -> Vec<u32> {
    let Some(p) = cfg.profiles.get(i) else { return Vec::new() };
    let act = format!("profile:{}", p.name);
    let mut v: Vec<u32> = cfg.profiles.iter().flat_map(|q| q.remaps.iter()).filter(|r| r.act == act).map(|r| r.from).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// DPI ladder: the usual stops within what the sensor can do.
fn dpi_step(now: u16, min: u16, max: u16, up: bool) -> u16 {
    const STOPS: [u16; 22] = [100, 200, 400, 600, 800, 1000, 1200, 1600, 2000, 2400, 3200, 4000, 4800, 6400, 8000, 10000, 12000, 16000, 20000, 25600, 32000, 44000];
    let mut v: Vec<u16> = STOPS.iter().copied().filter(|&s| s >= min && s <= max).collect();
    v.push(max);
    v.sort_unstable();
    v.dedup();
    if up {
        v.into_iter().find(|&s| s > now).unwrap_or(now)
    } else {
        v.into_iter().rev().find(|&s| s < now).unwrap_or(now)
    }
}

// ------------------------------------------------------------- bindings --

/// Ready-made combinations offered for a key or a button.
const PRESETS: [(&str, u32, u8); 9] = [
    ("Копировать", 0x43, 1),
    ("Вставить", 0x56, 1),
    ("Вырезать", 0x58, 1),
    ("Отменить", 0x5A, 1),
    ("Вернуть", 0x59, 1),
    ("Скриншот области", 0x53, 8 | 2),
    ("Свернуть всё", 0x44, 8),
    ("Назад в браузере", 0x25, 4),
    ("Вперёд в браузере", 0x27, 4),
];

const MEDIA: [(&str, u32); 6] = [
    ("Пауза / play", 0xB3),
    ("Следующий трек", 0xB0),
    ("Предыдущий трек", 0xB1),
    ("Без звука", 0xAD),
    ("Громче", 0xAF),
    ("Тише", 0xAE),
];

const DPI_ACTS: [(&str, &str, &str); 4] = [
    ("dpi:cycle", "DPI по кругу", "Следующий уровень, после последнего — первый"),
    ("dpi:up", "DPI выше", "Следующий уровень"),
    ("dpi:down", "DPI ниже", "Предыдущий уровень"),
    ("dpi:shift", "Сдвиг DPI", "Медленнее, пока держишь — для точного прицела"),
];

const LIGHT_ACTS: [(&str, &str, &str); 4] = [
    ("light:next", "Следующий эффект", "По кругу, как в списке эффектов"),
    ("light:prev", "Предыдущий эффект", "По кругу, в обратную сторону"),
    ("light:up", "Подсветка ярче", "На одну ступень"),
    ("light:down", "Подсветка тусклее", "На одну ступень"),
];

/// What a bind does, in words.
fn bind_label(r: &Remap) -> String {
    match r.act.as_str() {
        "" => PRESETS
            .iter()
            .find(|p| p.1 == r.to && p.2 == r.mods)
            .map_or_else(|| mediakeys::key_name(r.to, r.mods), |p| tr(p.0).to_string()),
        "off" => tr("Отключена").into(),
        "profile:next" => tr("Следующий профиль").into(),
        a => {
            if let Some(vk) = a.strip_prefix("tap:") {
                let vk: u32 = vk.parse().unwrap_or(0);
                MEDIA.iter().find(|m| m.1 == vk).map_or_else(|| mediakeys::key_name(vk, 0), |m| tr(m.0).to_string())
            } else if let Some(n) = a.strip_prefix("profile:") {
                tf!("Профиль «{}»", n)
            } else if let Some(p) = a.strip_prefix("run:") {
                tf!("Запуск {}", file_stem(p))
            } else if let Some(u) = a.strip_prefix("url:") {
                clip(u.trim_start_matches("https://").trim_start_matches("http://"), 28)
            } else if let Some(t) = a.strip_prefix("text:") {
                crate::i18n::quoted(&clip(t, 24))
            } else if let Some(m) = a.strip_prefix("macro:") {
                m.to_string()
            } else if let Some(id) = a.strip_prefix(mediakeys::PIN_PRE) {
                Pin::from_id(id).map_or_else(|| "—".into(), |p| p.label(&UiState::default()))
            } else {
                DPI_ACTS.iter().chain(LIGHT_ACTS.iter()).find(|d| d.0 == a).map_or("—", |d| tr(d.1)).to_string()
            }
        }
    }
}

/// What a bind shows next to its words: the program it starts, the switch
/// it flips.
enum BindIcon {
    App(String),
    Pin(Pin),
}

/// `bind_label` cut around its icon: words before it, the icon, words after
/// ("Запуск ", Telegram's icon, "Telegram").
fn bind_parts(r: &Remap) -> (String, Option<BindIcon>, String) {
    if let Some(p) = r.act.strip_prefix("run:") {
        let whole = tf!("Запуск {}", "\u{1}");
        let (a, b) = whole.split_once('\u{1}').unwrap_or((&whole, ""));
        return (a.trim_end().into(), Some(BindIcon::App(p.into())), format!("{}{}", file_stem(p), b));
    }
    if let Some(q) = r.act.strip_prefix(mediakeys::PIN_PRE).and_then(Pin::from_id) {
        return (String::new(), Some(BindIcon::Pin(q)), q.label(&UiState::default()));
    }
    (bind_label(r), None, String::new())
}

const MINI: f32 = 18.0;
const MINI_GAP: f32 = 6.0;

/// The 18 px icon centred at (cx, cy).
fn mini_icon(cv: &Canvas, icon: &BindIcon, cx: f32, cy: f32, state: &UiState) {
    match icon {
        BindIcon::App(path) => {
            thread_local! {
                /// Files without an icon: not asked again every frame.
                static NO_ICON: std::cell::RefCell<std::collections::HashSet<u32>> = Default::default();
            }
            let hash = path.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
            let bmp = if NO_ICON.with(|s| s.borrow().contains(&hash)) {
                None
            } else {
                let b = cv.g.bitmap((hash, 48, 212), || {
                    // A shortcut has the icon of what it starts.
                    let target = path.to_ascii_lowercase().ends_with(".lnk").then(|| crate::actions::shortcut_target(path)).flatten();
                    crate::apps::icon_pbgra(target.as_deref().unwrap_or(path), 48)
                });
                if b.is_none() {
                    NO_ICON.with(|s| s.borrow_mut().insert(hash));
                }
                b
            };
            let r = R::new(cx - MINI * 0.5, cy - MINI * 0.5, MINI, MINI);
            match bmp {
                Some(b) => cv.image(&b, r, 1.0),
                None => scaled(cv, cx, cy, |r| {
                    widgets::icon_well(cv, r.x, r.cy(), tint::ACTIONS);
                    widgets::glyph_run(cv, r);
                }),
            }
        }
        BindIcon::Pin(q) => scaled(cv, cx, cy, |r| q.draw_icon(cv, r, state)),
    }
}

/// A 28 px row icon drawn at 18 px, centred at (cx, cy).
fn scaled(cv: &Canvas, cx: f32, cy: f32, draw: impl FnOnce(R)) {
    cv.push_transform(gfx::scale_around(MINI / 28.0, cx, cy, 0.0, 0.0));
    draw(R::new(cx - 14.0, cy - 14.0, 28.0, 28.0));
    cv.pop_transform();
}

/// Width of `lead` + the bind's words and icon at `size`.
fn bind_text_w(cv: &Canvas, lead: &str, r: &Remap, size: f32) -> f32 {
    let (a, icon, b) = bind_parts(r);
    let a = format!("{lead}{a}").trim_end().to_string();
    let m = |s: &str| if s.is_empty() { 0.0 } else { cv.measure(s, size, Weight::Regular) };
    let iw = if icon.is_some() { MINI + MINI_GAP + if a.is_empty() { 0.0 } else { MINI_GAP } } else { 0.0 };
    m(&a) + iw + m(&b)
}

/// `lead` + the bind's words with its icon, from `x`, no wider than `maxw`.
#[allow(clippy::too_many_arguments)]
fn bind_text(cv: &Canvas, lead: &str, r: &Remap, x: f32, y: f32, h: f32, maxw: f32, size: f32, c: gfx::Color, state: &UiState) {
    let (a, icon, b) = bind_parts(r);
    let a = format!("{lead}{a}");
    // The icon keeps its own gap: no spaces before it.
    let a = if icon.is_some() { a.trim_end().to_string() } else { a };
    let mut x0 = x;
    if !a.is_empty() {
        let w = cv.measure(&a, size, Weight::Regular).min(maxw);
        cv.text(&a, R::new(x0, y, w + 2.0, h), size, Weight::Regular, c, Align::Left);
        x0 += w + if icon.is_some() { MINI_GAP } else { 0.0 };
    }
    if let Some(i) = &icon {
        mini_icon(cv, i, x0 + MINI * 0.5, y + h * 0.5, state);
        x0 += MINI + MINI_GAP;
    }
    if !b.is_empty() {
        cv.text(&b, R::new(x0, y, (x + maxw - x0).max(10.0), h), size, Weight::Regular, c, Align::Left);
    }
}

/// The setting a bind has of its own, as a line under it at `x`, `cy`:
/// what a program's key does while its window is in front, whether a
/// switch's key shows in the notch. False: the bind has none.
#[allow(clippy::too_many_arguments)]
fn bind_extra(cv: &Canvas, ix: &mut Interact<Hit>, d: &DevUi, rm: &Remap, x: f32, cy: f32, vp: R, live: bool) -> bool {
    const SZ: f32 = 12.0;
    let line = R::new(x, cy - 9.0, 400.0, 18.0);
    if rm.act.starts_with("run:") {
        let h = Hit::Dev(DevHit::BindFocused(rm.from));
        let lead = tr("Если окно уже впереди:");
        let lw = cv.measure(lead, SZ, Weight::Regular);
        cv.text(lead, R::new(x, line.y, lw + 2.0, line.h), SZ, Weight::Regular, theme::TEXT3, Align::Left);
        let now = FOCUSED.iter().find(|f| f.0 == rm.focused).map_or(FOCUSED[0].1, |f| f.1);
        let now = tr(now);
        let vx = x + lw + 5.0;
        let vw = cv.measure(now, SZ, Weight::Regular);
        let hv = ix.hover_v(h);
        cv.text(now, R::new(vx, line.y, vw + 2.0, line.h), SZ, Weight::Regular, gfx::mix(theme::ACCENT, theme::WHITE, 0.25 * hv), Align::Left);
        // A click opens the list of choices.
        let (ax, c) = (vx + vw + 7.0, gfx::with_a(theme::ACCENT, 0.8));
        cv.polyline(&[(ax - 3.5, cy - 1.5), (ax, cy + 2.0), (ax + 3.5, cy - 1.5)], c, 1.5);
        if live {
            ix.hit(R::new(vx - 6.0, cy - 13.0, vw + 24.0, 26.0).intersect(&vp), h);
        }
        return true;
    }
    if rm.act.starts_with(mediakeys::PIN_PRE) {
        let h = Hit::Dev(DevHit::BindIsland);
        let lead = tr("Показывать в челке");
        let lw = cv.measure(lead, SZ, Weight::Regular);
        cv.text(lead, R::new(x, line.y, lw + 2.0, line.h), SZ, Weight::Regular, theme::TEXT3, Align::Left);
        // A small switch right after the words.
        const S: f32 = 0.62;
        let sx = x + lw + 8.0;
        cv.push_transform(gfx::scale_around(S, sx, cy, 0.0, 0.0));
        draw_switch(cv, sx, cy, d.binds_sw.v, ix.press_v(h).max(0.0), false);
        cv.pop_transform();
        if live {
            ix.hit(R::new(x - 4.0, cy - 13.0, lw + 12.0 + SWITCH_W * S + 6.0, 26.0).intersect(&vp), h);
        }
        return true;
    }
    false
}

/// The small "copy into other profiles" button centred at (cx, cy): two
/// sheets, one over the other.
#[allow(clippy::too_many_arguments)]
fn copy_btn(cv: &Canvas, ix: &mut Interact<Hit>, cx: f32, cy: f32, from: u32, vp: R, live: bool) {
    let h = Hit::Dev(DevHit::BindCopy(from));
    let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
    cv.fill_circle(cx, cy, 13.0, rgba(1.0, 1.0, 1.0, 0.06 * hv + 0.06 * pv));
    let c = gfx::mix(theme::TEXT3, theme::TEXT, hv);
    cv.stroke_rrect(R::new(cx - 5.5, cy - 5.5, 8.5, 9.5), 2.0, c, 1.4);
    cv.fill_rrect(R::new(cx - 2.6, cy - 3.0, 9.6, 10.6), 2.6, theme::CELL);
    cv.stroke_rrect(R::new(cx - 2.0, cy - 2.4, 8.5, 9.5), 2.0, c, 1.4);
    if live {
        ix.hit(R::new(cx - 16.0, cy - 16.0, 32.0, 32.0).intersect(&vp), h);
    }
}

/// A bind in a list: "Page Down → [icon] Запуск Telegram", and its own
/// setting under it. The row's hit is the caller's.
#[allow(clippy::too_many_arguments)]
fn bind_list_text(cv: &Canvas, ix: &mut Interact<Hit>, d: &DevUi, r: R, name: &str, rm: &Remap, right_w: f32, state: &UiState, vp: R, live: bool) {
    let tx = r.x + TEXT_X;
    let tw = (r.right() - right_w - tx).max(20.0);
    let lead = format!("{name}  →  ");
    let two = rm.act.starts_with("run:") || rm.act.starts_with(mediakeys::PIN_PRE);
    let ty = if two { r.y + 6.0 } else { r.y };
    let th = if two { 22.0 } else { r.h };
    bind_text(cv, &lead, rm, tx, ty, th, tw, 15.0, theme::TEXT, state);
    if two {
        bind_extra(cv, ix, d, rm, tx, r.y + 36.0, vp, live);
    }
}

fn bind_of<'a>(p: &'a Profile, vk: u32) -> Option<&'a Remap> {
    p.remaps.iter().find(|r| r.from == vk)
}

/// The value shown for a key / button: what it does now.
fn bind_value(p: &Profile, vk: u32) -> String {
    bind_of(p, vk).map_or_else(|| tr("Как обычно").to_string(), bind_label)
}

// --------------------------------------------------------------- picker --

/// A picker row.
struct Opt {
    id: String,
    label: String,
    sub: Option<String>,
    icon: OptIcon,
    on: bool,
    /// Rows under the same heading form a group.
    group: &'static str,
}

enum OptIcon {
    Profile(String),
    Glyph(fn(&Canvas, R), gfx::Color),
    /// Index into the settings' app rows (their icon).
    App(Option<usize>),
    /// A switch's own icon, as in the tray.
    Pin(Pin),
}

/// `combo`: a combination is being read for this key now.
fn options(pick: Pick, state: &UiState, rows: &[Row], d: Option<&DevUi>) -> Vec<Opt> {
    let combo = d.is_some_and(|d| matches!((d.capture, pick), (Capture::Combo(a), Pick::Bind(b)) if a == b));
    let cfg = &state.dev_cfg;
    let Some(p) = cfg.profiles.get(state.profile_now).or(cfg.profiles.first()) else { return Vec::new() };
    let plain = |id: &str, label: &str, sub: Option<&str>, icon: OptIcon, on: bool| Opt {
        id: id.into(),
        label: label.into(),
        sub: sub.map(Into::into),
        icon,
        on,
        group: "",
    };
    match pick {
        Pick::Icon => PROFILES.iter().map(|l| plain(l.0, tr(l.1), None, OptIcon::Profile(l.0.into()), p.icon == l.0)).collect(),
        Pick::Indicate => {
            let kb = state.devices.iter().any(|d| d.light);
            let need = (!kb).then(|| tr("Нужна AULA F75").to_string());
            let g = |group: &'static str, id: &str, label: &str, sub: Option<String>, icon: OptIcon, on: bool| Opt { id: id.into(), label: label.into(), sub, icon, on, group };
            let k = cfg.indicate.as_str();
            vec![
                g("НА ЭКРАНЕ", "screen", tr("Челка сверху"), Some(tr("Выезжает с профилем и прячется").into()), OptIcon::Glyph(widgets::glyph_island, tint::ISLAND), cfg.indicate_screen),
                g("НА КЛАВИАТУРЕ", "blink", tr("Дыхание"), need.clone().or(Some(tr("Столько вдохов, какой номер профиля").into())), OptIcon::Glyph(widgets::glyph_blink, tint::BLINK), k == "blink"),
                g("НА КЛАВИАТУРЕ", "wave", tr("Волна"), need.or(Some(tr("Столько волн, какой номер профиля").into())), OptIcon::Glyph(widgets::glyph_wave, tint::WAVE), k == "wave"),
                g("НА КЛАВИАТУРЕ", "none", tr("Без подсветки"), None, OptIcon::Glyph(widgets::glyph_blink, gfx::with_a(tint::DEVICES, 0.7)), k != "blink" && k != "wave"),
            ]
        }
        Pick::Turn => Turn::ALL
            .iter()
            .map(|t| {
                let sub = match t.0 {
                    Turn::Volume => "Как обычно",
                    Turn::Tracks => "Следующий / предыдущий",
                    Turn::Scroll => "Как колесо мыши",
                    Turn::Zoom => "Ctrl + колесо",
                    Turn::Tabs => "Следующая / предыдущая",
                    Turn::Undo => "Ctrl+Z / Ctrl+Y",
                    Turn::Light => "Подсветка клавиатуры",
                    Turn::LightMode => "Следующий / предыдущий",
                };
                plain(t.1, tr(t.2), Some(tr(sub)), OptIcon::Glyph(widgets::glyph_knob, tint::KNOB), Turn::from_id(&p.knob_turn) == t.0)
            })
            .collect(),
        Pick::Ticks => (1..=mediakeys::MAX_TICKS)
            .map(|n| {
                let sub = match n {
                    1 => Some("Каждый щелчок"),
                    2 => Some("По умолчанию"),
                    _ => None,
                };
                plain(&n.to_string(), ticks_label(n), sub.map(tr), OptIcon::Glyph(widgets::glyph_knob, tint::KNOB), p.knob_ticks.clamp(1, mediakeys::MAX_TICKS) == n)
            })
            .collect(),
        Pick::Bind(vk) => {
            let cur = bind_of(p, vk);
            let is = |f: &dyn Fn(&Remap) -> bool| cur.is_some_and(f);
            let mut v = Vec::new();
            let mut push = |group: &'static str, id: String, label: &str, sub: Option<String>, icon: OptIcon, on: bool| {
                v.push(Opt { id, label: label.into(), sub, icon, on, group });
            };
            let knob = vk == mediakeys::KNOB_PRESS;
            if knob {
                // The knob's own presses first, then anything a key can do.
                let now = Press::from_id(&p.knob_press);
                for t in Press::ALL {
                    let sub = match t.0 {
                        Press::Mute => Some(tr("Как обычно")),
                        Press::Profile => Some(tr("В этом профиле")),
                        _ => None,
                    };
                    push("", format!("{PRESS_PRE}{}", t.1), tr(t.2), sub.map(String::from), OptIcon::Glyph(widgets::glyph_knob, tint::KNOB), cur.is_none() && now == t.0);
                }
            } else {
                let default = if crate::headset::is_gesture(vk) { "Убрать жест" } else { "Как обычно" };
                push("", "default".into(), tr(default), None, OptIcon::Glyph(widgets::glyph_remap, gfx::with_a(tint::DEVICES, 0.8)), cur.is_none());
            }
            let combo_on = is(&|r| r.act.is_empty() && !PRESETS.iter().any(|p| p.1 == r.to && p.2 == r.mods));
            let combo_sub = match (combo, cur) {
                (true, _) => Some(tr("Нажми сочетание · Esc — отмена").to_string()),
                (false, Some(r)) if combo_on => Some(mediakeys::key_name(r.to, r.mods)),
                _ => Some(tr("Любая клавиша или с Ctrl, Shift, Alt, Win").to_string()),
            };
            push("СВОЁ", "combo".into(), tr("Сочетание клавиш…"), combo_sub, OptIcon::Glyph(widgets::glyph_keyboard, tint::KEYS), combo_on);
            for (label, to, mods) in PRESETS {
                let on = is(&|r| r.act.is_empty() && r.to == to && r.mods == mods);
                push("ЧАСТОЕ", format!("keys:{to}:{mods}"), tr(label), Some(mediakeys::key_name(to, mods)), OptIcon::Glyph(widgets::glyph_remap, tint::KEYS), on);
            }
            for (label, k) in MEDIA {
                let id = format!("tap:{k}");
                let on = is(&|r| r.act == id);
                push("МУЗЫКА И ЗВУК", id, tr(label), None, OptIcon::Glyph(widgets::glyph_speaker, tint::SOUND), on);
            }
            push(
                "ПРОФИЛИ",
                "profile:next".into(),
                tr("Следующий профиль"),
                Some(tr("Во всех профилях").into()),
                OptIcon::Glyph(widgets::glyph_blink, tint::BLINK),
                is(&|r| r.act == "profile:next"),
            );
            for q in &cfg.profiles {
                let id = format!("profile:{}", q.name);
                let on = is(&|r| r.act == id);
                push("ПРОФИЛИ", id, &tf!("Профиль «{}»", q.name), Some(tr("Во всех профилях").into()), OptIcon::Profile(q.icon.clone()), on);
            }
            if state.devices.iter().any(|d| d.dpi.is_some()) {
                // A gesture or the knob's press is over at once: nothing to hold.
                for (id, label, sub) in DPI_ACTS.iter().copied().filter(|a| !((knob || crate::headset::is_gesture(vk)) && a.0 == "dpi:shift")) {
                    let on = is(&|r| r.act == id);
                    push("МЫШЬ", id.into(), tr(label), Some(tr(sub).into()), OptIcon::Glyph(widgets::glyph_dpi, tint::DPI), on);
                }
            }
            if state.devices.iter().any(|d| d.light) {
                for (id, label, sub) in LIGHT_ACTS {
                    let on = is(&|r| r.act == id);
                    push("ПОДСВЕТКА", id.into(), tr(label), Some(tr(sub).into()), OptIcon::Glyph(widgets::glyph_light, tint::LIGHT), on);
                }
            }
            // The app's own switches: a press flips one.
            for q in pins::bindable(state) {
                let id = format!("{}{}", mediakeys::PIN_PRE, q.id());
                let on = is(&|r| r.act == id);
                let sub = (!q.available(state)).then(|| q.why_not().to_string()).filter(|s| !s.is_empty());
                push("ПЕРЕКЛЮЧАТЕЛИ", id, &q.label(state), sub, OptIcon::Pin(q), on);
            }
            // Programs, sites, text, macros.
            let typing = d.and_then(|d| match d.capture {
                Capture::Text(f, url) if f == vk => Some((url, d.text.as_str())),
                _ => None,
            });
            let act_of = |pre: &str| cur.and_then(|r| r.act.strip_prefix(pre).map(String::from));
            let run = act_of("run:");
            push(
                "ДЕЙСТВИЯ",
                "run".into(),
                tr("Запустить программу…"),
                Some(run.as_deref().map_or_else(|| tr("Программа, файл или папка").to_string(), file_stem)),
                OptIcon::Glyph(widgets::glyph_run, tint::ACTIONS),
                run.is_some(),
            );
            for (url, id, label, hint) in [(true, "url", "Открыть сайт…", "Адрес сайта"), (false, "text", "Напечатать текст…", "Слова, почта, подпись")] {
                let now = act_of(if url { "url:" } else { "text:" });
                let sub = match typing {
                    Some((u, t)) if u == url => tf!("{}▏ · Enter — готово", clip(t, 40)),
                    _ => now.as_deref().map_or_else(|| tr(hint).to_string(), |t| clip(t, 40)),
                };
                let glyph = if url { widgets::glyph_link as fn(&Canvas, R) } else { widgets::glyph_text };
                push("ДЕЙСТВИЯ", id.into(), tr(label), Some(sub), OptIcon::Glyph(glyph, tint::ACTIONS), now.is_some());
            }
            let recording = d.is_some_and(|d| d.capture == Capture::Macro(vk));
            let (rec_label, rec_sub) = match d.filter(|_| recording) {
                Some(d) if d.rec.is_empty() => (tr("Идёт запись — нажми, чтобы сохранить"), tr("Нажимай клавиши · Esc — отмена").to_string()),
                Some(d) => (
                    tr("Идёт запись — нажми, чтобы сохранить"),
                    tf!("{} · Esc — отмена", crate::actions::macro_summary(&crate::config::Macro { steps: d.rec.clone(), ..Default::default() })),
                ),
                None => (tr("Записать макрос…"), tr("Нажатия клавиш с паузами").to_string()),
            };
            push("МАКРОСЫ", "macro:rec".into(), rec_label, Some(rec_sub), OptIcon::Glyph(widgets::glyph_macro, tint::MACRO), false);
            let bound = act_of("macro:");
            for m in &cfg.macros {
                let id = format!("macro:{}", m.name);
                let on = bound.as_deref() == Some(m.name.as_str());
                push("МАКРОСЫ", id, &m.name, Some(crate::actions::macro_summary(m)), OptIcon::Glyph(widgets::glyph_macro, gfx::with_a(tint::MACRO, 0.7)), on);
            }
            if let Some(m) = bound.as_deref().and_then(|b| cfg.macros.iter().find(|m| m.name == b)) {
                let now = REPEATS.iter().find(|r| r.0 == m.repeat).map_or(REPEATS[0].1, |r| r.1);
                push("МАКРОСЫ", "repeat".into(), tr("Повтор"), Some(tr(now).into()), OptIcon::Glyph(widgets::glyph_launch, tint::MACRO), false);
            }
            // The knob has «Ничего» at the top.
            if !knob {
                push("", "off".into(), tr("Отключить"), Some(tr("Нажатие ничего не делает").into()), OptIcon::Glyph(widgets::glyph_remap, gfx::with_a(theme::RED, 0.85)), is(&|r| r.act == "off"));
            }
            v
        }
        Pick::Focused(vk) => {
            let now = bind_of(p, vk).map_or("", |r| r.focused.as_str());
            let glyphs: [fn(&Canvas, R); 4] = [widgets::glyph_ignore, widgets::glyph_window, widgets::glyph_window_close, |cv, r| widgets::glyph_monitor_n(cv, r, 2)];
            FOCUSED
                .iter()
                .zip(glyphs)
                // Moving needs a second monitor.
                .filter(|(f, _)| f.0 != "move" || state.monitors.len() > 1 || now == "move")
                .map(|(f, g)| {
                    let sub = match f.0 {
                        "min" => Some(tr("Ещё нажатие — вернётся")),
                        "move" if state.monitors.len() < 2 => Some(tr("Нужен второй монитор")),
                        _ => None,
                    };
                    plain(f.0, tr(f.1), sub, OptIcon::Glyph(g, tint::ACTIONS), now == f.0)
                })
                .collect()
        }
        Pick::Copy(vk) => {
            let mine = bind_of(p, vk);
            cfg.profiles
                .iter()
                .enumerate()
                .filter(|(_, q)| !std::ptr::eq(*q, p))
                .map(|(j, q)| {
                    let on = mine.is_some() && bind_of(q, vk) == mine;
                    let sub = (!on).then(|| tf!("Сейчас: {}", bind_value(q, vk)));
                    plain(&j.to_string(), &q.name, sub.as_deref(), OptIcon::Profile(q.icon.clone()), on)
                })
                .collect()
        }
        Pick::Run(vk) => {
            // Any file through Explorer, then the apps the settings know.
            let cur = bind_of(p, vk).and_then(|r| r.act.strip_prefix("run:"));
            let known = |c: &str| rows.iter().any(|r| r.app.path.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(c)));
            let other = cur.filter(|c| !known(c));
            let mut v = vec![Opt {
                id: "file".into(),
                label: tr("Выбрать файл…").into(),
                sub: Some(other.map_or_else(|| tr("Программа, файл или папка").to_string(), file_stem)),
                icon: OptIcon::Glyph(widgets::glyph_run, tint::ACTIONS),
                on: other.is_some(),
                group: "",
            }];
            for (i, r) in rows.iter().enumerate() {
                let Some(path) = r.app.path.as_deref() else { continue };
                let on = cur.is_some_and(|c| c.eq_ignore_ascii_case(path));
                let sub = r.running.then(|| tr("Открыто##app").to_string());
                v.push(Opt { id: format!("app:{i}"), label: r.app.name.clone(), sub, icon: OptIcon::App(Some(i)), on, group: "ПРИЛОЖЕНИЯ" });
            }
            v
        }
        Pick::Apps => {
            // Every app the settings know, then chosen ones that aren't there.
            let mut v: Vec<Opt> = Vec::new();
            let owner = |exe: &str| cfg.profiles.iter().enumerate().find(|(_, q)| q.apps.iter().any(|a| a == exe));
            let mut push = |exe: &str, name: String, row: Option<usize>| {
                let sub = match owner(exe) {
                    Some((j, q)) if j != state.profile_now => Some(tf!("Сейчас в профиле «{}»", q.name)),
                    _ => Some(exe.to_string()),
                };
                v.push(Opt { id: exe.into(), label: name, sub, icon: OptIcon::App(row), on: p.apps.iter().any(|a| a == exe), group: "" });
            };
            // Chosen first, so they're easy to find and switch off.
            for a in &p.apps {
                let row = rows.iter().position(|r| r.app.exe == *a);
                let name = row.map_or_else(|| crate::apps::pretty_exe(a), |i| rows[i].app.name.clone());
                push(a, name, row);
            }
            for (i, r) in rows.iter().enumerate() {
                if !p.apps.contains(&r.app.exe) {
                    push(&r.app.exe, r.app.name.clone(), Some(i));
                }
            }
            v
        }
    }
}

// ------------------------------------------------------------ painting --

fn hover(cv: &Canvas, ix: &Interact<Hit>, grp: R, r: R, h: Hit) {
    let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
    if hv + pv > 0.001 {
        cv.push_layer(1.0, Some((grp, 16.0)));
        cv.fill_rect(r, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
        cv.pop_layer();
    }
}

/// Title (and subtitle) of a row, left of `right_w`.
fn texts(cv: &Canvas, r: R, title: &str, sub: Option<&str>, right_w: f32, sub_c: gfx::Color) {
    let tx = r.x + TEXT_X;
    let tw = (r.right() - right_w - tx).max(20.0);
    match sub {
        Some(s) => {
            cv.text(title, R::new(tx, r.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
            cv.text(s, R::new(tx, r.y + 31.0, tw, 18.0), 12.0, Weight::Regular, sub_c, Align::Left);
        }
        None => cv.text(title, R::new(tx, r.y, tw, r.h), 15.0, Weight::Regular, theme::TEXT, Align::Left),
    }
}

/// A "title … value ›" row.
#[allow(clippy::too_many_arguments)]
/// A key that switches profiles: what it does, ✕ takes it away.
fn switch_row(cv: &Canvas, ix: &mut Interact<Hit>, grp: R, r: R, rm: &Remap, vp: R, live: bool) {
    let h = Hit::Dev(DevHit::Bind(rm.from));
    hover(cv, ix, grp, r, h);
    let value = bind_label(rm);
    let vw = cv.measure(&value, 14.0, Weight::Regular).min(220.0);
    texts(cv, r, &mediakeys::key_name(rm.from, 0), Some(tr("Во всех профилях")), vw + 70.0, theme::TEXT3);
    cv.text(&value, R::new(r.right() - 56.0 - vw, r.y, vw, r.h), 14.0, Weight::Regular, theme::TEXT2, Align::Right);
    if live {
        ix.hit(r.intersect(&vp), h);
    }
    let xh = Hit::Dev(DevHit::Unbind(rm.from));
    let (bx, by) = (r.right() - 30.0, r.cy());
    let hv = ix.hover_v(xh);
    cv.fill_circle(bx, by, 12.0, rgba(1.0, 0.27, 0.23, 0.08 + 0.14 * hv));
    let c = gfx::mix(theme::TEXT2, theme::RED, hv);
    cv.line(bx - 4.0, by - 4.0, bx + 4.0, by + 4.0, c, 1.5);
    cv.line(bx - 4.0, by + 4.0, bx + 4.0, by - 4.0, c, 1.5);
    if live {
        ix.hit(R::new(bx - 16.0, by - 16.0, 32.0, 32.0).intersect(&vp), xh);
    }
}

/// Words of a row that reads a profile's key: `idle` when not reading,
/// the prompt, or the warning about a key taken. True: a warning.
fn capture_words(d: &DevUi, capturing: bool, idle: (&str, &str)) -> (String, String, bool) {
    match (capturing, &d.clash) {
        (true, Some((code, what))) => (tf!("Занято: {}", mediakeys::key_name(*code, 0)), tf!("{} · ещё раз — заменить, Esc — отмена", what), true),
        (true, None) => {
            // A headset gesture being made: its presses so far.
            let live = crate::headset::live();
            let sub = if live.is_empty() { tr("Клавиша, мышь, крутилка, наушники · Esc — отмена").into() } else { format!("{} …", crate::headset::name_of(&live)) };
            (tr("Нажми любую кнопку или сочетание").into(), sub, false)
        }
        _ => (tr(idle.0).into(), tr(idle.1).into(), false),
    }
}

/// What `code` does already, if binding it to `act` would take that away:
/// another bind, the knob's own press, or what Windows does with it.
fn clash_of(cfg: &DevicesCfg, code: u32, act: &str) -> Option<String> {
    for p in &cfg.profiles {
        if let Some(r) = bind_of(p, code).filter(|r| r.act != act) {
            return Some(if r.act.starts_with("profile:") { tf!("Уже: {}", bind_label(r)) } else { tf!("Уже: {} в «{}»", bind_label(r), p.name) });
        }
    }
    if code == mediakeys::KNOB_PRESS {
        let p = cfg.profiles.iter().find(|p| !matches!(Press::from_id(&p.knob_press), Press::Mute) && !(act == "profile:next" && Press::from_id(&p.knob_press) == Press::Profile))?;
        return Some(tf!("Уже: {} в «{}»", tr(Press::from_id(&p.knob_press).label()), p.name));
    }
    usual_use(code).map(|w| tr(w).to_string())
}

/// What Windows and programs do with a key or a combination.
fn usual_use(code: u32) -> Option<&'static str> {
    let (vk, mods) = mediakeys::split_code(code);
    let typing = (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk) || (0x60..=0x6F).contains(&vk) || (0xBA..=0xC0).contains(&vk) || (0xDB..=0xDF).contains(&vk);
    Some(match (mods, vk) {
        (m, _) if m & 8 != 0 => "Сочетание Windows",
        (0 | 2, _) if typing => "Печатает символ",
        (0, 0x02) => "Открывает меню",
        (0, 0x04) => "Открывает ссылки во вкладке",
        (0, 0x08) => "Стирает текст",
        (0, 0x09) => "Переходит между полями",
        (0, 0x0D) => "Подтверждает",
        (0, 0x20) => "Ставит пробел",
        (0, 0x21 | 0x22) => "Листает страницы",
        (0, 0x23 | 0x24) => "Прыгает в начало или конец",
        (0, 0x25..=0x28) => "Двигает курсор",
        (0, 0x2C) => "Делает скриншот",
        (0, 0x2E) => "Удаляет",
        (0, 0x70) => "Открывает справку",
        (0, 0x71) => "Переименовывает",
        (0, 0x74) => "Обновляет страницу",
        (0, 0x7A) => "Разворачивает на весь экран",
        (0, 0xAD..=0xB3) => "Управляет звуком и музыкой",
        (1, 0x43) => "Копирует",
        (1, 0x56) => "Вставляет",
        (1, 0x58) => "Вырезает",
        (1, 0x5A) => "Отменяет",
        (1, 0x59) => "Возвращает",
        (1, 0x41) => "Выделяет всё",
        (1, 0x53) => "Сохраняет",
        (1, 0x46) => "Ищет",
        (1, 0x54) => "Открывает вкладку",
        (1, 0x57) => "Закрывает вкладку",
        (1, 0x09 | 0x21 | 0x22) => "Листает вкладки",
        (4, 0x09) => "Переключает окна",
        (4, 0x73) => "Закрывает окно",
        _ => return None,
    })
}

fn value_row(cv: &Canvas, ix: &mut Interact<Hit>, grp: R, r: R, h: DevHit, title: &str, sub: Option<&str>, value: &str, vp: R, live: bool) {
    hover(cv, ix, grp, r, Hit::Dev(h));
    let vw = cv.measure(value, 14.0, Weight::Regular).min(220.0);
    texts(cv, r, title, sub, vw + 48.0, theme::TEXT3);
    cv.text(value, R::new(r.right() - 36.0 - vw, r.y, vw, r.h), 14.0, Weight::Regular, theme::TEXT2, Align::Right);
    draw_chevron(cv, r.right() - 24.0, r.cy(), theme::TEXT3);
    if live {
        ix.hit(r.intersect(&vp), Hit::Dev(h));
    }
}

fn foot(cv: &Canvas, text: &str, x: f32, y: f32, w: f32) -> f32 {
    let (_, fh) = cv.g.measure(text, 12.0, Weight::Regular, w - 24.0);
    cv.para(text, R::new(x + 12.0, y, w - 24.0, fh + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
    fh + 4.0
}

/// The main page's entry: section and the row that opens the page.
#[allow(clippy::too_many_arguments)]
/// The "Девайсы" row in the main page's group `grp` (opens the page).
pub fn main_row(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, grp: R, r: R, vp: R, live: bool) {
    hover(cv, ix, grp, r, Hit::Dev(DevHit::Open));
    widgets::glyph_keyboard(cv, row_well(cv, r, tint::DEVICES));
    let names: Vec<&str> = state.devices.iter().filter(|d| d.online).map(|d| short_name(&d.name)).collect();
    let prof = state.dev_cfg.profiles.get(state.profile_now).map(|p| p.name.as_str()).unwrap_or("");
    let sub = match names.len() {
        0 => tf!("Профиль «{}»", prof),
        _ => format!("{} · {}", names.join(", "), crate::i18n::quoted(prof)),
    };
    texts(cv, r, tr("Девайсы и профили"), Some(&sub), 40.0, theme::TEXT3);
    draw_chevron(cv, r.right() - 24.0, r.cy(), theme::TEXT3);
    if live {
        ix.hit(r.intersect(&vp), Hit::Dev(DevHit::Open));
    }
}

fn short_name(n: &str) -> &str {
    n.strip_prefix("Logitech ").unwrap_or(n)
}

fn kind_word(k: Kind) -> &'static str {
    tr(match k {
        Kind::Keyboard => "Клавиатура",
        Kind::Mouse => "Мышь",
        Kind::Headset => "Наушники",
        Kind::Other => "Устройство",
    })
}

/// Five dots for a 0..4 level (brightness, speed); returns their hit rects.
fn dots(cv: &Canvas, ix: &Interact<Hit>, right: f32, cy: f32, level: u8, make: fn(u8) -> DevHit, dim: bool) -> [R; 5] {
    let mut out = [R::default(); 5];
    let step = 22.0;
    for i in 0..5u8 {
        let cx = right - (4 - i) as f32 * step - 7.0;
        let r = R::new(cx - 11.0, cy - 14.0, 22.0, 28.0);
        out[i as usize] = r;
        let hv = ix.hover_v(Hit::Dev(make(i)));
        let on = i <= level && !dim;
        let rad = 4.5 + 1.2 * hv;
        if on {
            cv.fill_circle(cx, cy, rad, theme::ACCENT);
        } else {
            cv.fill_circle(cx, cy, rad, rgba(1.0, 1.0, 1.0, 0.14 + 0.08 * hv));
        }
    }
    out
}

/// A small round −/+ button.
fn pm_button(cv: &Canvas, ix: &mut Interact<Hit>, br: R, h: DevHit, plus: bool, vp: R, live: bool) {
    let hh = Hit::Dev(h);
    let (hv, pv) = (ix.hover_v(hh), ix.press_v(hh).max(0.0));
    cv.push_transform(gfx::scale_around(1.0 - 0.08 * pv, br.cx(), br.cy(), 0.0, 0.0));
    cv.fill_circle(br.cx(), br.cy(), 15.0, rgba(1.0, 1.0, 1.0, 0.08 + 0.07 * hv));
    cv.line(br.cx() - 5.0, br.cy(), br.cx() + 5.0, br.cy(), theme::TEXT, 1.8);
    if plus {
        cv.line(br.cx(), br.cy() - 5.0, br.cx(), br.cy() + 5.0, theme::TEXT, 1.8);
    }
    cv.pop_transform();
    if live {
        ix.hit(br.inset(-3.0, -3.0).intersect(&vp), hh);
    }
}

/// "− value +" at the right of a row.
#[allow(clippy::too_many_arguments)]
fn stepper(cv: &Canvas, ix: &mut Interact<Hit>, r: R, value: &str, down: DevHit, up: DevHit, vp: R, live: bool) {
    let (bw, vw) = (30.0, 72.0);
    let plus = R::new(r.right() - 16.0 - bw, r.cy() - bw * 0.5, bw, bw);
    let val = R::new(plus.x - vw, r.y, vw, r.h);
    let minus = R::new(val.x - bw, plus.y, bw, bw);
    pm_button(cv, ix, minus, down, false, vp, live);
    pm_button(cv, ix, plus, up, true, vp, live);
    cv.text(value, val, 15.0, Weight::Semibold, theme::TEXT, Align::Center);
}

/// A pill-shaped choice (tabs, rates, DPI levels). Returns its rect.
#[allow(clippy::too_many_arguments)]
fn chip(cv: &Canvas, ix: &mut Interact<Hit>, r: R, label: &str, on: f32, h: DevHit, vp: R, live: bool) {
    let hh = Hit::Dev(h);
    let (hv, pv) = (ix.hover_v(hh), ix.press_v(hh).max(0.0));
    cv.push_transform(gfx::scale_around(1.0 - 0.04 * pv, r.cx(), r.cy(), 0.0, 0.0));
    cv.fill_rrect(r, r.h * 0.5, rgba(1.0, 1.0, 1.0, 0.06 + 0.04 * hv));
    if on > 0.001 {
        cv.fill_rrect(r, r.h * 0.5, gfx::with_a(theme::ACCENT, 0.25 * on));
        cv.stroke_rrect(r.inset(0.75, 0.75), r.h * 0.5, gfx::with_a(theme::ACCENT, on), 1.5);
    }
    cv.text(label, r, 13.5, if on > 0.5 { Weight::Semibold } else { Weight::Regular }, gfx::mix(theme::TEXT2, theme::TEXT, on.max(hv)), Align::Center);
    cv.pop_transform();
    if live {
        ix.hit(r.intersect(&vp), hh);
    }
}

/// Where the right side (the chosen device, the picker) starts.
pub fn detail_x(card: R) -> f32 {
    card.x + PAD + SIDE_W + GAP
}

/// The page on the card: device list on the left, the chosen device on
/// the right (scrolled by `scroll`). Returns the right side's height.
#[allow(clippy::too_many_arguments)]
pub fn page(cv: &Canvas, ix: &mut Interact<Hit>, d: &DevUi, state: &UiState, card: R, vp: R, scroll: f32, live: bool) -> f32 {
    let list = nav_list(state);
    let ni = d.nav_index(&list);
    let cur = &list[ni];
    let cfg = &state.dev_cfg;
    let n = cfg.profiles.len().max(1);
    let pi = state.profile_now.min(n - 1);
    let default = Profile::default();
    let prof = cfg.profiles.get(pi).unwrap_or(&default);

    // ---- sidebar: what's plugged in
    let sx = card.x + PAD;
    let mut y = vp.y + 4.0;
    cv.text(tr("Девайсы"), R::new(sx, y, SIDE_W, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
    y += 52.0;
    let item = |i: usize| -> R {
        let extra = if list[i].id == NAV_PROFILES { 18.0 } else { 0.0 };
        R::new(sx, y + i as f32 * (NAV_H + 6.0) + extra, SIDE_W, NAV_H)
    };
    // Highlight sliding to the chosen one.
    {
        let s = d.nav_a.v.clamp(0.0, (list.len() - 1) as f32);
        let (a, b) = (item(s.floor() as usize), item(s.ceil() as usize));
        let t = s - s.floor();
        let r = R::new(a.x, lerp(a.y, b.y, t), a.w, a.h);
        cv.fill_rrect(r, 16.0, rgba(1.0, 1.0, 1.0, 0.09));
        cv.stroke_rrect(r.inset(0.75, 0.75), 16.0, gfx::with_a(theme::ACCENT, 0.9), 1.5);
    }
    for (i, nv) in list.iter().enumerate() {
        let r = item(i);
        let h = Hit::Dev(DevHit::Nav(i as u8));
        let on = i == ni;
        if !on {
            hover(cv, ix, r, r, h);
        }
        let dev = nv.dev.and_then(|i| state.devices.get(i));
        let offline = dev.is_some_and(|d| !d.online);
        if offline {
            cv.push_layer(0.45, None);
        }
        let art = R::new(r.x + 8.0, r.y + 7.0, 66.0, r.h - 14.0);
        if nv.id == NAV_PROFILES {
            let well = R::new(art.cx() - 17.0, art.cy() - 17.0, 34.0, 34.0);
            cv.fill_rrect(well, 10.0, widgets::profile_tint(&prof.icon));
            widgets::glyph_profile(cv, well, &prof.icon);
        } else {
            let light = if dev.is_some_and(|d| d.light) { (prof.light[0], prof.light[1], prof.light[2]) } else { (20, 0, 0) };
            devart::any(cv, art, devart::Art::of(nv.kind, dev), d.t, light, false);
        }
        let tx = art.right() + 10.0;
        let tw = r.right() - 10.0 - tx;
        let sub = match (nv.id.as_str(), dev) {
            (NAV_PROFILES, _) => tf!("{} · сейчас «{}»", cfg.profiles.len(), prof.name),
            (_, None) => tr("Подойдёт любая").to_string(),
            (_, Some(d)) if !d.online => tr("Не в сети").to_string(),
            (_, Some(d)) => match d.battery {
                Some(b) if b.charging => tf!("{} · {}% · заряжается##side", kind_word(d.kind), b.pct),
                Some(b) => format!("{} · {}%", kind_word(d.kind), b.pct),
                None => kind_word(d.kind).to_string(),
            },
        };
        cv.text(&nv.name, R::new(tx, r.y + 13.0, tw, 22.0), 15.0, if on { Weight::Semibold } else { Weight::Regular }, theme::TEXT, Align::Left);
        cv.text(&sub, R::new(tx, r.y + 35.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
        if offline {
            cv.pop_layer();
        }
        if live {
            ix.hit(r.intersect(&vp), h);
        }
    }
    {
        // A line between devices and profiles.
        let i = list.len() - 1;
        let r = item(i);
        cv.fill_rect(R::new(r.x + 12.0, r.y - 12.0, r.w - 24.0, 0.75), theme::SEP);
        let fy = r.bottom() + 14.0;
        foot(cv, tr("Умею AULA F75 и Logitech. Клавиши и кнопки мыши — с любыми."), sx - 12.0 + 12.0, fy, SIDE_W);
    }

    // Binds dead in admin windows (Steam run as admin, its games): start
    // aobs as admin too. Above the files, same small size.
    {
        let by = vp.bottom() - 40.0 - 38.0;
        let on = state.run_as_admin;
        let h = Hit::Dev(DevHit::Admin);
        let label = if on { tr("Работает от админа") } else { tr("Запускать от админа") };
        if !on {
            cv.text(tr("Бинды не работают в играх?"), R::new(sx + 4.0, by - 22.0, SIDE_W, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
        }
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        let lw = cv.measure(label, 12.5, Weight::Regular);
        let r = R::new(sx, by, lw + 40.0, 30.0);
        cv.push_transform(gfx::scale_around(1.0 - 0.04 * pv, r.cx(), r.cy(), 0.0, 0.0));
        cv.fill_rrect(r, 15.0, rgba(1.0, 1.0, 1.0, 0.06 + 0.05 * hv));
        if on {
            cv.fill_rrect(r, 15.0, gfx::with_a(widgets::tint::ADMIN, 0.22));
            cv.stroke_rrect(r.inset(0.75, 0.75), 15.0, gfx::with_a(widgets::tint::ADMIN, 0.8), 1.2);
        }
        let g = R::new(r.x + 6.0, r.cy() - 12.0, 24.0, 24.0);
        cv.push_transform(gfx::scale_around(0.72, g.cx(), g.cy(), 0.0, 0.0));
        widgets::glyph_shield(cv, g);
        cv.pop_transform();
        cv.text(label, R::new(r.x + 30.0, r.y, lw + 4.0, r.h), 12.5, Weight::Regular, gfx::mix(theme::TEXT2, theme::TEXT, hv.max(if on { 1.0 } else { 0.0 })), Align::Left);
        cv.pop_transform();
        if live {
            ix.hit(r.intersect(&vp), h);
        }
    }

    // Profile to a file and back: small, in the bottom-left corner.
    {
        let by = vp.bottom() - 40.0;
        let mut bx = sx;
        for (h, glyph, label) in [(DevHit::Export, widgets::glyph_export as fn(&Canvas, R), "Экспорт"), (DevHit::Import, widgets::glyph_import, "Импорт")] {
            let h = Hit::Dev(h);
            let label = tr(label);
            let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
            let lw = cv.measure(label, 12.5, Weight::Regular);
            let r = R::new(bx, by, lw + 40.0, 30.0);
            cv.push_transform(gfx::scale_around(1.0 - 0.04 * pv, r.cx(), r.cy(), 0.0, 0.0));
            cv.fill_rrect(r, 15.0, rgba(1.0, 1.0, 1.0, 0.06 + 0.05 * hv));
            let g = R::new(r.x + 6.0, r.cy() - 12.0, 24.0, 24.0);
            cv.push_transform(gfx::scale_around(0.72, g.cx(), g.cy(), 0.0, 0.0));
            glyph(cv, g);
            cv.pop_transform();
            cv.text(label, R::new(r.x + 30.0, r.y, lw + 4.0, r.h), 12.5, Weight::Regular, gfx::mix(theme::TEXT2, theme::TEXT, hv), Align::Left);
            cv.pop_transform();
            if live {
                ix.hit(r.intersect(&vp), h);
            }
            bx = r.right() + 8.0;
        }
    }

    // ---- the chosen device, on the right
    let x = detail_x(card);
    let w = card.right() - PAD - x;
    let area = R::new(x - 8.0, vp.y, card.right() - x + 8.0, vp.h);
    cv.clip(area);
    let mut y = vp.y + 4.0 - scroll;
    let dev = cur.dev.and_then(|i| state.devices.get(i));
    if cur.id == NAV_PROFILES {
        y = profiles_page(cv, ix, d, state, x, y, w, vp, live);
    } else {
        y = profile_strip(cv, ix, state, x, y, w, vp, live);
        y += 14.0;
        let tabs = tabs(cur.kind, dev);
        let tab = (d.tab[kind_slot(cur.kind)] as usize).min(tabs.len().saturating_sub(1));
        // The picture, with the device's name and state over it.
        let hero = R::new(x, y, w, HERO_H);
        let bg = cv.rad(hero.cx(), hero.y + hero.h * 0.45, hero.w * 0.6, hero.h * 0.8, &[(0.0, rgba(1.0, 1.0, 1.0, 0.085)), (1.0, rgba(1.0, 1.0, 1.0, 0.03))]);
        cv.fill_rrect_with(hero, 22.0, &bg);
        let title = dev.map_or_else(|| cur.name.clone(), |d| d.name.clone());
        cv.text(&title, R::new(hero.x + 20.0, hero.y + 14.0, hero.w * 0.6, 26.0), 19.0, Weight::Semibold, theme::TEXT, Align::Left);
        let status = match dev {
            None => tr("Подойдёт любая").to_string(),
            Some(d) if !d.online => tr("Не в сети — спит или выключено").to_string(),
            Some(d) if d.plain && tabs.is_empty() => tr("Подключены · настраивать нечего").to_string(),
            Some(_) if cur.kind == Kind::Headset => tr("Подключены").to_string(),
            Some(d) if d.light => tf!("Подключена · {}", tr(aula::mode_name(prof.light[0])).to_lowercase()),
            Some(_) => tr("Подключена").to_string(),
        };
        cv.text(&status, R::new(hero.x + 20.0, hero.y + 40.0, hero.w * 0.6, 18.0), 12.5, Weight::Regular, theme::TEXT3, Align::Left);
        // Charge (out of touch: unknown, three dots), a pin to show it in
        // the tray, a bell for a notice when it runs low.
        if let Some(dv) = dev.filter(|d| d.battery.is_some()) {
            let b = dv.battery.unwrap();
            let cy = hero.y + 27.0;
            let bx = if dv.online {
                let label = format!("{}%", b.pct);
                let lw = cv.measure(&label, 13.0, Weight::Semibold);
                let bx = hero.right() - 20.0 - lw;
                cv.text(&label, R::new(bx, hero.y + 16.0, lw, 22.0), 13.0, Weight::Semibold, theme::TEXT2, Align::Right);
                widgets::battery(cv, bx - 34.0, cy, b.pct, b.charging, theme::TEXT2);
                bx
            } else {
                let right = hero.right() - 20.0;
                let bx = right - widgets::dots_unknown(cv, right, cy + 1.0, theme::TEXT3);
                widgets::battery(cv, bx - 34.0, cy, 0, false, theme::TEXT3);
                bx
            };
            let pin_right = bx - 42.0;
            let p = Pin::bat(&dv.id);
            let h = Hit::PinBtn(p);
            let pinned = state.pins.contains(&p);
            let br = pins::pin_button(cv, pin_right, cy, pinned, ix.hover_v(h), ix.press_v(h), 1.0);
            if live {
                ix.hit(br.inset(-3.0, -3.0).intersect(&vp), h);
            }
            let h = Hit::Dev(DevHit::Bell);
            let on = state.dev_cfg.battery_alert.contains_key(&dv.id) || (d.alert.as_ref().is_some_and(|a| a.dev == dv.id) && d.alert_t.to > 0.5);
            let br = bell_button(cv, br.x - 4.0, cy, on, ix.hover_v(h), ix.press_v(h));
            d.bell_at.set((br.cx(), br.cy()));
            if live {
                ix.hit(br.inset(-3.0, -3.0).intersect(&vp), h);
            }
        }
        let art = R::new(hero.x + 16.0, hero.y + 60.0, hero.w - 32.0, hero.h - 72.0);
        let pick_vk = match d.pick {
            Some(Pick::Bind(vk)) if d.pick_t.to > 0.5 => Some(vk),
            _ => None,
        };
        let bound: Vec<u32> = prof.remaps.iter().map(|r| r.from).collect();
        match cur.kind {
            Kind::Keyboard => {
                let keys_tab = tabs.get(tab) == Some(&"Клавиши");
                let knob_tab = tabs.get(tab) == Some(&"Крутилка");
                let hl = |vk: u32| -> f32 {
                    if pick_vk == Some(vk) || matches!(d.capture, Capture::To(f) if f == vk) {
                        1.0
                    } else if keys_tab {
                        ix.hover_v(Hit::Dev(DevHit::Bind(vk)))
                    } else {
                        0.0
                    }
                };
                let light = if dev.is_some_and(|d| d.light && d.online) { (prof.light[0], prof.light[1], prof.light[2]) } else { (20, 0, 0) };
                let marks: &[u32] = if keys_tab { &bound } else { &[] };
                let pulse = if knob_tab { 0.55 + 0.45 * (d.t * 3.0).sin().abs() } else { 0.0 };
                let look = devart::KbLook { light, t: d.t, detail: true, key_hl: &hl, bound: marks, knob_hl: if knob_tab { pulse.max(0.7) } else { 0.0 }, accent: theme::ACCENT };
                let hits = if devart::Art::of(cur.kind, dev) == devart::Art::F75 { devart::keyboard(cv, art, &look) } else { devart::layout(cv, art, &look) };
                if keys_tab && live {
                    for (r, vk) in hits.keys {
                        ix.hit(r.intersect(&vp), Hit::Dev(DevHit::Bind(vk)));
                    }
                }
                if knob_tab && live {
                    // The knob itself opens what turning it does.
                    let (kx, ky, kr) = hits.knob;
                    ix.hit(R::new(kx - kr, ky - kr, kr * 2.0, kr * 2.0).intersect(&vp), Hit::Dev(DevHit::Turn));
                }
            }
            Kind::Mouse => {
                let buttons_tab = tab == 0;
                let hl = |vk: u32| -> f32 {
                    if pick_vk == Some(vk) {
                        1.0
                    } else if buttons_tab {
                        ix.hover_v(Hit::Dev(DevHit::Bind(vk)))
                    } else {
                        0.0
                    }
                };
                let mart = R::new(art.cx() - 90.0, art.y - 6.0, 180.0, art.h + 12.0);
                let look = devart::MouseLook { detail: true, hl: &hl, accent: theme::ACCENT, variant: dev.map_or(0, |d| d.variant) };
                let hits = match devart::Art::of(cur.kind, dev) {
                    devart::Art::ProX2(_) => devart::mouse(cv, mart, &look),
                    _ => devart::mouse_plain(cv, mart, &look),
                };
                if buttons_tab {
                    callouts(cv, ix, prof, &hits, art, vp, live);
                } else if let Some(dpi) = dev.and_then(|d| d.dpi) {
                    // The current DPI, big, beside the mouse.
                    let now = prof.dpi.get(&dev.unwrap().id).copied().unwrap_or(dpi.now);
                    let r = R::new(mart.right() + 30.0, art.cy() - 40.0, art.right() - mart.right() - 30.0, 50.0);
                    cv.text(&now.to_string(), r, 40.0, Weight::Bold, theme::TEXT, Align::Left);
                    cv.text(tr("DPI сейчас"), R::new(r.x + 2.0, r.bottom(), r.w, 20.0), 13.0, Weight::Regular, theme::TEXT3, Align::Left);
                }
            }
            _ => devart::any(cv, art.inset(art.w * 0.18, 0.0), devart::Art::of(cur.kind, dev), d.t, (20, 0, 0), true),
        }
        y += HERO_H + 16.0;
        // Tabs.
        if !tabs.is_empty() {
            let tw = 150.0_f32.min((w - 8.0) / tabs.len() as f32);
            let bar = R::new(x, y, tw * tabs.len() as f32 + 8.0, 40.0);
            cv.fill_rrect(bar, 20.0, rgba(1.0, 1.0, 1.0, 0.06));
            let s = d.tab_a.v.clamp(0.0, (tabs.len() - 1) as f32);
            let knob = R::new(bar.x + 4.0 + s * tw, bar.y + 4.0, tw, 32.0);
            cv.fill_rrect(knob, 16.0, rgba(1.0, 1.0, 1.0, 0.14));
            for (i, t) in tabs.iter().enumerate() {
                let r = R::new(bar.x + 4.0 + i as f32 * tw, bar.y + 4.0, tw, 32.0);
                let h = Hit::Dev(DevHit::Tab(i as u8));
                let on = i == tab;
                let hv = ix.hover_v(h);
                let c = if on { theme::TEXT } else { gfx::mix(theme::TEXT2, theme::TEXT, hv) };
                cv.text(tr(t), r, 13.5, if on { Weight::Semibold } else { Weight::Regular }, c, Align::Center);
                if live {
                    ix.hit(r.intersect(&vp), h);
                }
            }
            y += 40.0 + 20.0;
        }
        y = match (cur.kind, tabs.get(tab).copied()) {
            (Kind::Keyboard, Some("Подсветка")) => light_tab(cv, ix, prof, x, y, w, vp, live),
            (Kind::Keyboard, Some("Клавиши")) => keys_tab(cv, ix, d, prof, state, x, y, w, vp, live),
            (Kind::Keyboard, Some("Крутилка")) => knob_tab(cv, ix, prof, x, y, w, vp, live),
            (Kind::Mouse, Some("Кнопки")) => buttons_tab(cv, ix, d, prof, state, x, y, w, vp, live),
            (Kind::Mouse, Some("Чувствительность")) => sense_tab(cv, ix, prof, dev, state, d.onboard_sw.v, x, y, w, vp, live),
            (Kind::Headset, Some("Кнопки")) => headset_tab(cv, ix, d, prof, state, x, y, w, vp, live),
            _ => {
                let r = R::new(x, y, w, ROW);
                cv.fill_rrect(r, 16.0, theme::CELL);
                widgets::glyph_headphones(cv, row_well(cv, r, tint::HEADPHONES));
                let sub = match dev.and_then(|d| d.battery) {
                    Some(b) => tf!("Заряд {}%", b.pct),
                    None => tr("aobs видит их и покажет, если они пропадут").to_string(),
                };
                texts(cv, r, tr("Настраивать нечего"), Some(&sub), 16.0, theme::TEXT3);
                y + ROW + 10.0
            }
        };
    }
    cv.unclip();
    y + scroll - vp.y
}

/// Profile pills over a device: which one its settings below belong to.
#[allow(clippy::too_many_arguments)]
fn profile_strip(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, x: f32, y: f32, w: f32, vp: R, live: bool) -> f32 {
    let cfg = &state.dev_cfg;
    let mut px = x;
    let ph = 36.0;
    for (i, p) in cfg.profiles.iter().enumerate() {
        let lw = cv.measure(&p.name, 13.5, Weight::Semibold);
        let r = R::new(px, y, lw + 50.0, ph);
        if r.right() > x + w - 44.0 {
            break;
        }
        let h = Hit::Dev(DevHit::Profile(i as u8));
        let on = i == state.profile_now;
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        cv.push_transform(gfx::scale_around(1.0 - 0.04 * pv, r.cx(), r.cy(), 0.0, 0.0));
        cv.fill_rrect(r, ph * 0.5, rgba(1.0, 1.0, 1.0, 0.06 + 0.04 * hv));
        if on {
            cv.fill_rrect(r, ph * 0.5, gfx::with_a(theme::ACCENT, 0.22));
            cv.stroke_rrect(r.inset(0.75, 0.75), ph * 0.5, theme::ACCENT, 1.5);
        }
        let well = R::new(r.x + 5.0, r.y + 5.0, 26.0, 26.0);
        cv.fill_rrect(well, 13.0, widgets::profile_tint(&p.icon));
        cv.push_transform(gfx::scale_around(0.8, well.cx(), well.cy(), 0.0, 0.0));
        widgets::glyph_profile(cv, well, &p.icon);
        cv.pop_transform();
        cv.text(&p.name, R::new(well.right() + 8.0, r.y, lw + 4.0, ph), 13.5, if on { Weight::Semibold } else { Weight::Regular }, if on { theme::TEXT } else { theme::TEXT2 }, Align::Left);
        cv.pop_transform();
        if live {
            ix.hit(r.intersect(&vp), h);
        }
        px = r.right() + 8.0;
    }
    if cfg.profiles.len() < MAX_PROFILES {
        let r = R::new(px, y, ph, ph);
        let h = Hit::Dev(DevHit::AddProfile);
        let hv = ix.hover_v(h);
        cv.stroke_rrect(r.inset(0.75, 0.75), ph * 0.5, gfx::with_a(theme::ACCENT, 0.5 + 0.4 * hv), 1.5);
        let (cx, cy) = (r.cx(), r.cy());
        cv.line(cx - 6.0, cy, cx + 6.0, cy, theme::ACCENT, 1.8);
        cv.line(cx, cy - 6.0, cx, cy + 6.0, theme::ACCENT, 1.8);
        if live {
            ix.hit(r.intersect(&vp), h);
        }
    }
    // Pin the profile switcher to the tray.
    let h = Hit::PinBtn(Pin::Profile);
    let pinned = state.pins.contains(&Pin::Profile);
    let br = pins::pin_button(cv, x + w - 4.0, y + ph * 0.5, pinned, ix.hover_v(h), ix.press_v(h), 1.0);
    if live {
        ix.hit(br.inset(-3.0, -3.0).intersect(&vp), h);
    }
    y + ph
}

/// Labels around the mouse: what each button does; click to change.
fn callouts(cv: &Canvas, ix: &mut Interact<Hit>, p: &Profile, hits: &devart::MouseHits, art: R, vp: R, live: bool) {
    let (lw, lh) = (178.0, 46.0);
    for (vk, area, (ax, ay)) in &hits.buttons {
        let h = Hit::Dev(DevHit::Bind(*vk));
        let left = matches!(vk, 0x05 | 0x06);
        let ly = match vk {
            0x06 => art.y + art.h * 0.36,
            0x05 => art.y + art.h * 0.66,
            0x04 => art.y + art.h * 0.18,
            _ => art.y + art.h * 0.52,
        };
        let lr = if left { R::new(art.x, ly - lh * 0.5, lw, lh) } else { R::new(art.right() - lw, ly - lh * 0.5, lw, lh) };
        let hv = ix.hover_v(h);
        // Leader line: from the button out to the label.
        let ex = if left { lr.right() } else { lr.x };
        let kx = if left { ex + 18.0 } else { ex - 18.0 };
        let lc = gfx::mix(rgba(1.0, 1.0, 1.0, 0.25), theme::ACCENT, hv);
        cv.polyline(&[(*ax, *ay), (kx, ly), (ex, ly)], lc, 1.2);
        cv.fill_circle(*ax, *ay, 3.0, lc);
        cv.fill_rrect(lr, 12.0, rgba(1.0, 1.0, 1.0, 0.07 + 0.05 * hv));
        if hv > 0.001 {
            cv.stroke_rrect(lr.inset(0.75, 0.75), 12.0, gfx::with_a(theme::ACCENT, hv), 1.5);
        }
        let name = mediakeys::key_name(*vk, 0);
        let bound = bind_of(p, *vk).is_some();
        cv.text(&name, R::new(lr.x + 12.0, lr.y + 5.0, lr.w - 24.0, 18.0), 11.5, Weight::Regular, theme::TEXT3, Align::Left);
        cv.text(&bind_value(p, *vk), R::new(lr.x + 12.0, lr.y + 21.0, lr.w - 24.0, 20.0), 14.0, if bound { Weight::Semibold } else { Weight::Regular }, if bound { theme::ACCENT } else { theme::TEXT }, Align::Left);
        if live {
            ix.hit(lr.intersect(&vp), h);
            ix.hit(area.intersect(&vp), h);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn light_tab(cv: &Canvas, ix: &mut Interact<Hit>, prof: &Profile, x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let mut y = y0;
    let cols = 4;
    let (gap, th) = (8.0, 40.0);
    let tw = (w - gap * (cols - 1) as f32) / cols as f32;
    // Effects that play on their own, then those that answer key presses.
    for (title, reacts) in [("ЭФФЕКТ", false), ("ОТ НАЖАТИЙ", true)] {
        section(cv, tr(title), x, y, w, None);
        y += 26.0;
        let modes: Vec<&(u8, &str)> = aula::MODES.iter().filter(|(m, _)| aula::mode_reacts(*m) == reacts).collect();
        for (i, (m, name)) in modes.iter().enumerate() {
            let r = R::new(x + (tw + gap) * (i % cols) as f32, y + (th + gap) * (i / cols) as f32, tw, th);
            let on = prof.light[0] == *m;
            chip(cv, ix, r, tr(name), if on { 1.0 } else { 0.0 }, DevHit::Mode(*m), vp, live);
        }
        y += modes.len().div_ceil(cols) as f32 * (th + gap) + 14.0;
    }
    let grp = R::new(x, y, w, ROW * 2.0);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    for (i, (title, level, make, dim)) in [
        ("Яркость", prof.light[1], DevHit::Bright as fn(u8) -> DevHit, prof.light[0] == 20),
        ("Скорость", prof.light[2], DevHit::Speed as fn(u8) -> DevHit, !aula::mode_moves(prof.light[0])),
    ]
    .into_iter()
    .enumerate()
    {
        let r = R::new(x, y + ROW * i as f32, w, ROW);
        if i > 0 {
            row_sep(cv, r);
        }
        if dim {
            cv.push_layer(0.45, None);
        }
        widgets::glyph_light(cv, row_well(cv, r, if i == 0 { tint::LIGHT } else { gfx::with_a(tint::LIGHT, 0.75) }));
        texts(cv, r, tr(title), None, 130.0, theme::TEXT3);
        let rects = dots(cv, ix, r.right() - 16.0, r.cy(), level, make, dim);
        if dim {
            cv.pop_layer();
        }
        if live && !dim {
            for (j, dr) in rects.iter().enumerate() {
                ix.hit(dr.intersect(&vp), Hit::Dev(make(j as u8)));
            }
        }
    }
    y += grp.h + 10.0;
    y += foot(cv, tr("Цвета задаёт сама клавиатура. Свой эффект — в каждом профиле."), x, y, w);
    y
}

#[allow(clippy::too_many_arguments)]
fn keys_tab(cv: &Canvas, ix: &mut Interact<Hit>, d: &DevUi, prof: &Profile, state: &UiState, x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let mut y = y0;
    y += foot(cv, tr("Нажми клавишу на рисунке и выбери, что она делает."), x - 12.0, y, w + 24.0) + 14.0;
    section(cv, tr("НАЗНАЧЕНО"), x, y, w, None);
    y += 26.0;
    const KROW: f32 = 52.0;
    let keys: Vec<(usize, &Remap)> =
        prof.remaps.iter().enumerate().filter(|(_, r)| !mediakeys::MOUSE_BUTTONS.contains(&r.from) && !crate::headset::is_gesture(r.from)).collect();
    let nk = keys.len();
    let grp = R::new(x, y, w, KROW * (nk + 1) as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    for (row, (i, rm)) in keys.iter().enumerate() {
        let r = R::new(x, y + KROW * row as f32, w, KROW);
        if row > 0 {
            row_sep(cv, r);
        }
        let h = Hit::Dev(DevHit::Bind(rm.from));
        // Profile switches are in every profile already: nothing to copy.
        let copy = !rm.act.starts_with("profile:");
        let room = if copy { 88.0 } else { 52.0 };
        hover(cv, ix, grp, R::new(r.x, r.y, r.w - room, r.h), h);
        widgets::glyph_remap(cv, row_well(cv, r, tint::KEYS));
        if live {
            ix.hit(R::new(r.x, r.y, r.w - room, r.h).intersect(&vp), h);
        }
        bind_list_text(cv, ix, d, r, &mediakeys::key_name(rm.from, 0), rm, room, state, vp, live);
        if copy {
            copy_btn(cv, ix, r.right() - 64.0, r.cy(), rm.from, vp, live);
        }
        // ⊖ to remove.
        let h = Hit::Dev(DevHit::RemapDel(*i as u8));
        let hv = ix.hover_v(h);
        let (bx, by) = (r.right() - 28.0, r.cy());
        cv.fill_circle(bx, by, 10.0, gfx::mix(theme::RED, gfx::hex(0xff6961, 1.0), hv));
        cv.line(bx - 4.5, by, bx + 4.5, by, theme::WHITE, 2.0);
        if live {
            ix.hit(R::new(bx - 16.0, by - 16.0, 32.0, 32.0).intersect(&vp), h);
        }
    }
    {
        let r = R::new(x, y + KROW * nk as f32, w, KROW);
        if nk > 0 {
            row_sep(cv, r);
        }
        let h = Hit::Dev(DevHit::RemapAdd);
        hover(cv, ix, grp, r, h);
        let tx = r.x + TEXT_X;
        match d.capture {
            Capture::From | Capture::To(_) => {
                // Waiting for a key: a dot and the next step.
                cv.fill_circle(r.x + widgets::ICON_X + 14.0, r.cy(), 6.0, theme::ACCENT);
                cv.fill_circle(r.x + widgets::ICON_X + 14.0, r.cy(), 11.0, gfx::with_a(theme::ACCENT, 0.25));
                let (t, s) = match d.capture {
                    Capture::To(from) => (format!("{}  →  …", mediakeys::key_name(from, 0)), tr("Теперь — клавиша или сочетание")),
                    _ => (tr("Нажми клавишу").to_string(), tr("Ту, что заменить")),
                };
                texts(cv, r, &t, Some(s), 90.0, theme::TEXT3);
                cv.text(tr("Отмена"), R::new(r.right() - 90.0, r.y, 74.0, r.h), 14.0, Weight::Regular, theme::ACCENT, Align::Right);
            }
            _ => {
                let (cx, cy) = (r.x + widgets::ICON_X + 14.0, r.cy());
                cv.fill_circle(cx, cy, 11.0, theme::ACCENT);
                cv.line(cx - 5.0, cy, cx + 5.0, cy, theme::WHITE, 2.0);
                cv.line(cx, cy - 5.0, cx, cy + 5.0, theme::WHITE, 2.0);
                cv.text(tr("Клавиша, которой нет на рисунке"), R::new(tx, r.y, r.right() - tx - 16.0, r.h), 15.0, Weight::Regular, theme::ACCENT, Align::Left);
            }
        }
        if live {
            ix.hit(r.intersect(&vp), h);
        }
    }
    y += grp.h + 10.0;
    y += foot(cv, tr("F13–F24, медиаклавиши и любые другие. Работает на любой клавиатуре."), x, y, w);
    y
}

#[allow(clippy::too_many_arguments)]
fn headset_tab(cv: &Canvas, ix: &mut Interact<Hit>, d: &DevUi, prof: &Profile, state: &UiState, x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let mut y = y0;
    y += foot(cv, tr("Жест — только из «громче» и «тише»: других кнопок компьютер не видит."), x - 12.0, y, w + 24.0) + 14.0;
    section(cv, tr("ЖЕСТЫ"), x, y, w, None);
    y += 26.0;
    const KROW: f32 = 52.0;
    let gs: Vec<(usize, &Remap)> = prof.remaps.iter().enumerate().filter(|(_, r)| crate::headset::is_gesture(r.from)).collect();
    let n = gs.len();
    let grp = R::new(x, y, w, KROW * (n + 1) as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    for (row, (i, rm)) in gs.iter().enumerate() {
        let r = R::new(x, y + KROW * row as f32, w, KROW);
        if row > 0 {
            row_sep(cv, r);
        }
        let h = Hit::Dev(DevHit::Bind(rm.from));
        // Profile switches are in every profile already: nothing to copy.
        let copy = !rm.act.starts_with("profile:");
        let room = if copy { 88.0 } else { 52.0 };
        hover(cv, ix, grp, R::new(r.x, r.y, r.w - room, r.h), h);
        widgets::glyph_headphones(cv, row_well(cv, r, tint::HEADPHONES));
        if live {
            ix.hit(R::new(r.x, r.y, r.w - room, r.h).intersect(&vp), h);
        }
        bind_list_text(cv, ix, d, r, &crate::headset::name(rm.from), rm, room, state, vp, live);
        if copy {
            copy_btn(cv, ix, r.right() - 64.0, r.cy(), rm.from, vp, live);
        }
        let h = Hit::Dev(DevHit::RemapDel(*i as u8));
        let hv = ix.hover_v(h);
        let (bx, by) = (r.right() - 28.0, r.cy());
        cv.fill_circle(bx, by, 10.0, gfx::mix(theme::RED, gfx::hex(0xff6961, 1.0), hv));
        cv.line(bx - 4.5, by, bx + 4.5, by, theme::WHITE, 2.0);
        if live {
            ix.hit(R::new(bx - 16.0, by - 16.0, 32.0, 32.0).intersect(&vp), h);
        }
    }
    {
        let r = R::new(x, y + KROW * n as f32, w, KROW);
        if n > 0 {
            row_sep(cv, r);
        }
        let h = Hit::Dev(DevHit::HeadsetRec);
        hover(cv, ix, grp, r, h);
        let (cx, cy) = (r.x + widgets::ICON_X + 14.0, r.cy());
        if d.capture == Capture::Headset {
            cv.fill_circle(cx, cy, 6.0, theme::RED);
            cv.fill_circle(cx, cy, 11.0, gfx::with_a(theme::RED, 0.25));
            let now = crate::headset::live();
            let t = if now.is_empty() { tr("Жми «громче» и «тише» на наушниках").to_string() } else { format!("{} …", crate::headset::name_of(&now)) };
            texts(cv, r, &t, Some(tr("Пауза — конец жеста")), 90.0, theme::TEXT3);
            cv.text(tr("Отмена"), R::new(r.right() - 90.0, r.y, 74.0, r.h), 14.0, Weight::Regular, theme::ACCENT, Align::Right);
        } else {
            cv.fill_circle(cx, cy, 11.0, theme::ACCENT);
            cv.fill_circle(cx, cy, 4.5, theme::WHITE);
            cv.text(tr("Записать жест"), R::new(r.x + TEXT_X, r.y, r.right() - r.x - TEXT_X - 16.0, r.h), 15.0, Weight::Regular, theme::ACCENT, Align::Left);
        }
        if live {
            ix.hit(r.intersect(&vp), h);
        }
    }
    y += grp.h + 10.0;
    y += foot(cv, tr("Громкость после жеста вернётся как была."), x, y, w);
    y
}

/// "2 щелчка": the knob steps that switch a track.
fn ticks_label(n: u8) -> &'static str {
    tr(match n {
        1 => "1 щелчок",
        2 => "2 щелчка",
        3 => "3 щелчка",
        4 => "4 щелчка",
        _ => "5 щелчков",
    })
}

#[allow(clippy::too_many_arguments)]
fn knob_tab(cv: &Canvas, ix: &mut Interact<Hit>, prof: &Profile, x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let mut y = y0;
    let press = bind_of(prof, mediakeys::KNOB_PRESS).map_or_else(|| tr(Press::from_id(&prof.knob_press).label()).to_string(), bind_label);
    let mut rows = vec![(DevHit::Turn, tr("Поворот"), tr(Turn::from_id(&prof.knob_turn).label()))];
    // Tracks: how many steps make a switch.
    if Turn::from_id(&prof.knob_turn) == Turn::Tracks {
        rows.push((DevHit::Ticks, tr("Чувствительность"), ticks_label(prof.knob_ticks.clamp(1, mediakeys::MAX_TICKS))));
    }
    rows.push((DevHit::Press, tr("Нажатие"), press.as_str()));
    let grp = R::new(x, y, w, ROW * rows.len() as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    for (i, (h, title, value)) in rows.iter().enumerate() {
        let r = R::new(x, y + ROW * i as f32, w, ROW);
        if i > 0 {
            row_sep(cv, r);
        }
        widgets::glyph_knob(cv, row_well(cv, r, tint::KNOB));
        value_row(cv, ix, grp, r, *h, title, None, value, vp, live);
    }
    y += grp.h + 10.0;
    y += foot(cv, tr("Для любой клавиатуры с крутилкой или кнопками громкости."), x, y, w);
    y
}

#[allow(clippy::too_many_arguments)]
fn buttons_tab(cv: &Canvas, ix: &mut Interact<Hit>, d: &DevUi, prof: &Profile, state: &UiState, x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let mut y = y0;
    let btns = [0x02u32, 0x04, 0x06, 0x05];
    let grp = R::new(x, y, w, ROW * btns.len() as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    for (i, vk) in btns.iter().enumerate() {
        let r = R::new(x, y + ROW * i as f32, w, ROW);
        if i > 0 {
            row_sep(cv, r);
        }
        widgets::glyph_mouse(cv, row_well(cv, r, tint::MOUSE));
        let h = Hit::Dev(DevHit::Bind(*vk));
        hover(cv, ix, grp, r, h);
        if live {
            ix.hit(r.intersect(&vp), h);
        }
        let rm = bind_of(prof, *vk);
        // What it does, on the right, with the program's / switch's icon.
        let vw = rm.map_or_else(|| cv.measure(tr("Как обычно"), 14.0, Weight::Regular), |rm| bind_text_w(cv, "", rm, 14.0)).min(260.0);
        let vx = r.right() - 36.0 - vw;
        match rm {
            Some(rm) => bind_text(cv, "", rm, vx, r.y, r.h, vw, 14.0, theme::TEXT2, state),
            None => cv.text(tr("Как обычно"), R::new(vx, r.y, vw, r.h), 14.0, Weight::Regular, theme::TEXT2, Align::Right),
        }
        draw_chevron(cv, r.right() - 24.0, r.cy(), theme::TEXT3);
        // Before what it does: copy it into other profiles.
        let copy = rm.is_some_and(|q| !q.act.starts_with("profile:"));
        let left = if copy { vx - 40.0 } else { vx };
        if let Some(q) = rm.filter(|_| copy) {
            copy_btn(cv, ix, vx - 22.0, r.cy(), q.from, vp, live);
        }
        let name = mediakeys::key_name(*vk, 0);
        let extra = rm.is_some_and(|q| q.act.starts_with("run:") || q.act.starts_with(mediakeys::PIN_PRE));
        if extra {
            cv.text(&name, R::new(r.x + TEXT_X, r.y + 10.0, (left - r.x - TEXT_X - 12.0).max(20.0), 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
            bind_extra(cv, ix, d, rm.unwrap(), r.x + TEXT_X, r.y + 40.0, vp, live);
        } else {
            texts(cv, r, &name, None, r.right() - left + 12.0, theme::TEXT3);
        }
    }
    y += grp.h + 10.0;
    y += foot(cv, tr("Левая кнопка всегда щёлкает. Работает с любой мышью."), x, y, w);
    y
}

#[allow(clippy::too_many_arguments)]
fn sense_tab(cv: &Canvas, ix: &mut Interact<Hit>, prof: &Profile, dev: Option<&Device>, state: &UiState, sw: f32, x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let mut y = y0;
    let Some(dev) = dev else { return y };
    if let Some(dpi) = dev.dpi.filter(|_| dev.online) {
        let stages = devs::dpi_stages(prof, dev);
        let now = prof.dpi.get(&dev.id).copied().unwrap_or(dpi.now);
        section(cv, tr("УРОВНИ DPI"), x, y, w, Some(tr("кнопка «DPI по кругу» идёт по ним")));
        y += 26.0;
        // Track: the sensor's range (log scale), a mark per level.
        let panel = R::new(x, y, w, 118.0);
        cv.fill_rrect(panel, 16.0, theme::CELL);
        let tr = R::new(panel.x + 28.0, panel.y + 40.0, panel.w - 56.0, 6.0);
        cv.fill_rrect(tr, 3.0, rgba(1.0, 1.0, 1.0, 0.1));
        let lmin = (dpi.min.max(50) as f32).ln();
        let lmax = (dpi.max.max(dpi.min + 1) as f32).ln();
        let at = |v: u16| tr.x + tr.w * (((v.max(1) as f32).ln() - lmin) / (lmax - lmin)).clamp(0.0, 1.0);
        cv.fill_rrect(R::new(tr.x, tr.y, at(now) - tr.x, tr.h), 3.0, gfx::with_a(theme::ACCENT, 0.7));
        let mut last_x = f32::MIN;
        let mut below = false;
        for &s in &stages {
            let cx = at(s);
            let on = s == now;
            // Close neighbours: alternate the labels above and below.
            below = cx - last_x < 44.0 && !below;
            last_x = cx;
            cv.fill_circle(cx, tr.cy(), if on { 9.0 } else { 6.0 }, if on { theme::ACCENT } else { rgba(1.0, 1.0, 1.0, 0.7) });
            if on {
                cv.fill_circle(cx, tr.cy(), 3.5, theme::WHITE);
            }
            let ly = if below { tr.bottom() + 8.0 } else { tr.y - 30.0 };
            cv.text(&s.to_string(), R::new(cx - 30.0, ly, 60.0, 18.0), 12.0, if on { Weight::Semibold } else { Weight::Regular }, if on { theme::TEXT } else { theme::TEXT3 }, Align::Center);
        }
        if !stages.contains(&now) {
            let cx = at(now);
            cv.stroke_ellipse(cx, tr.cy(), 8.0, 8.0, theme::ACCENT, 2.0);
            cv.text(&now.to_string(), R::new(cx - 30.0, tr.bottom() + 6.0, 60.0, 16.0), 11.5, Weight::Semibold, theme::ACCENT, Align::Center);
        }
        cv.text(&dpi.min.to_string(), R::new(tr.x - 10.0, tr.bottom() + 6.0, 60.0, 16.0), 11.0, Weight::Regular, theme::TEXT3, Align::Left);
        cv.text(&dpi.max.to_string(), R::new(tr.right() - 50.0, tr.bottom() + 6.0, 60.0, 16.0), 11.0, Weight::Regular, theme::TEXT3, Align::Right);
        // Level chips: pick one to use now; "+" adds one.
        let mut cx = panel.x + 16.0;
        let cy = panel.bottom() - 46.0;
        for (i, &s) in stages.iter().enumerate() {
            let r = R::new(cx, cy, 72.0, 32.0);
            chip(cv, ix, r, &s.to_string(), if s == now { 1.0 } else { 0.0 }, DevHit::Stage(i as u8), vp, live);
            cx += 80.0;
        }
        if stages.len() < MAX_STAGES {
            let r = R::new(cx, cy, 32.0, 32.0);
            let h = Hit::Dev(DevHit::StageAdd);
            let hv = ix.hover_v(h);
            cv.stroke_rrect(r.inset(0.75, 0.75), 16.0, gfx::with_a(theme::ACCENT, 0.5 + 0.4 * hv), 1.5);
            cv.line(r.cx() - 6.0, r.cy(), r.cx() + 6.0, r.cy(), theme::ACCENT, 1.8);
            cv.line(r.cx(), r.cy() - 6.0, r.cx(), r.cy() + 6.0, theme::ACCENT, 1.8);
            if live {
                ix.hit(r.intersect(&vp), h);
            }
        }
        if stages.len() > 1 && stages.contains(&now) {
            let r = R::new(panel.right() - 16.0 - 110.0, cy, 110.0, 32.0);
            let h = Hit::Dev(DevHit::StageDel);
            let hv = ix.hover_v(h);
            cv.text(crate::i18n::tr("Убрать уровень"), r, 13.0, Weight::Regular, gfx::mix(gfx::with_a(theme::RED, 0.85), theme::RED, hv), Align::Right);
            if live {
                ix.hit(r.intersect(&vp), h);
            }
        }
        y += panel.h + 10.0;
        // "Сдвиг DPI" only matters once some key or button holds it.
        let shift_bound = prof.remaps.iter().any(|r| r.act == "dpi:shift");
        let grp = R::new(x, y, w, ROW * if shift_bound { 2.0 } else { 1.0 });
        cv.fill_rrect(grp, 16.0, theme::CELL);
        let r = R::new(x, y, w, ROW);
        widgets::glyph_dpi(cv, row_well(cv, r, tint::DPI));
        texts(cv, r, crate::i18n::tr("Этот уровень"), Some(crate::i18n::tr("Стрелками — на ступень")), 190.0, theme::TEXT3);
        stepper(cv, ix, r, &now.to_string(), DevHit::StageDown, DevHit::StageUp, vp, live);
        let r = R::new(x, y + ROW, w, ROW);
        if shift_bound {
            row_sep(cv, r);
            widgets::glyph_dpi(cv, row_well(cv, r, gfx::with_a(tint::DPI, 0.75)));
            let shift = prof.dpi_shift.get(&dev.id).copied().unwrap_or(devs::DPI_SHIFT);
            texts(cv, r, crate::i18n::tr("Сдвиг DPI"), Some(crate::i18n::tr("Пока держишь кнопку со «Сдвигом DPI»")), 190.0, theme::TEXT3);
            stepper(cv, ix, r, &shift.to_string(), DevHit::ShiftDown, DevHit::ShiftUp, vp, live);
        }
        y += grp.h + 22.0;
    }
    if !dev.rates.is_empty() && dev.online {
        section(cv, tr("ЧАСТОТА ОПРОСА"), x, y, w, None);
        y += 26.0;
        let cur = prof.rate.get(&dev.id).copied().or(dev.rate);
        let n = dev.rates.len();
        let gap = 8.0;
        let cw = ((w - gap * (n - 1) as f32) / n as f32).min(110.0);
        for (i, &hz) in dev.rates.iter().enumerate() {
            let r = R::new(x + (cw + gap) * i as f32, y, cw, 36.0);
            let label = if hz >= 1000 { tf!("{} кГц", hz / 1000) } else { tf!("{} Гц", hz) };
            chip(cv, ix, r, &label, if cur == Some(hz) { 1.0 } else { 0.0 }, DevHit::Rate(hz), vp, live);
        }
        y += 36.0 + 10.0;
        y += foot(cv, tr("1 кГц обычно хватает. Выше — плавнее, но батарея садится быстрее."), x, y, w);
    }
    if dev.onboard {
        y += 12.0;
        let r = R::new(x, y, w, ROW);
        cv.fill_rrect(r, 16.0, theme::CELL);
        let h = Hit::Dev(DevHit::Onboard);
        hover(cv, ix, r, r, h);
        widgets::glyph_chip(cv, row_well(cv, r, tint::MEMORY));
        texts(cv, r, tr("Сохранять в мышь"), Some(tr("DPI и частота работают и без aobs")), SWITCH_W + PIN_ROOM, theme::TEXT3);
        draw_switch(cv, r.right() - SWITCH_W - 16.0, r.cy(), sw, ix.press_v(h).max(0.0), false);
        if live {
            ix.hit(r.intersect(&vp), h);
        }
        pin_btn(cv, ix, r, h, Pin::mem(&dev.id), state, vp, live);
        y += ROW;
    }
    y
}

/// The profiles entry: tiles, the chosen one's settings, switching.
#[allow(clippy::too_many_arguments)]
fn profiles_page(cv: &Canvas, ix: &mut Interact<Hit>, d: &DevUi, state: &UiState, x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let cfg = &state.dev_cfg;
    let n = cfg.profiles.len().max(1);
    let pi = state.profile_now.min(n - 1);
    let default = Profile::default();
    let prof = cfg.profiles.get(pi).unwrap_or(&default);
    let mut y = y0;
    let intro = tr("Профиль хранит настройки всех девайсов разом. Правый клик по нему — имя, значок, кнопка.");
    let (_, ih) = cv.g.measure(intro, 13.5, Weight::Regular, w);
    cv.para(intro, R::new(x, y + 8.0, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
    y += ih + 30.0;

    // ---- tiles
    let auto_on = state.profile_now != cfg.active.min(n - 1);
    section(cv, tr("ПРОФИЛИ"), x, y, w, None);
    {
        let h = Hit::PinBtn(Pin::Profile);
        let pinned = state.pins.contains(&Pin::Profile);
        let br = pins::pin_button(cv, x + w - 4.0, y + 8.0, pinned, ix.hover_v(h), ix.press_v(h), 1.0);
        if live {
            ix.hit(br.inset(-3.0, -3.0).intersect(&vp), h);
        }
    }
    y += 26.0;
    let tw = (w - TILE_GAP * (COLS - 1) as f32) / COLS as f32;
    let tile = |i: usize| R::new(x + (tw + TILE_GAP) * (i % COLS) as f32, y + (TILE_H + TILE_GAP) * (i / COLS) as f32, tw, TILE_H);
    let count = (cfg.profiles.len() + 1).min(MAX_PROFILES);
    for i in 0..count {
        let tr = tile(i);
        let add = i >= cfg.profiles.len();
        let h = Hit::Dev(if add { DevHit::AddProfile } else { DevHit::Profile(i as u8) });
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        cv.push_transform(gfx::scale_around(1.0 + 0.02 * hv - 0.04 * pv, tr.cx(), tr.cy(), 0.0, 0.0));
        cv.fill_rrect(tr, 16.0, theme::CELL);
        if hv > 0.001 {
            cv.fill_rrect(tr, 16.0, rgba(1.0, 1.0, 1.0, 0.04 * hv));
        }
        let well = R::new(tr.cx() - 17.0, tr.y + 12.0, 34.0, 34.0);
        if add {
            cv.stroke_rrect(well.inset(0.75, 0.75), 10.0, gfx::with_a(theme::ACCENT, 0.7), 1.5);
            let (cx, cy) = (well.cx(), well.cy());
            cv.line(cx - 6.0, cy, cx + 6.0, cy, theme::ACCENT, 1.8);
            cv.line(cx, cy - 6.0, cx, cy + 6.0, theme::ACCENT, 1.8);
            cv.text(crate::i18n::tr("Добавить"), R::new(tr.x + 4.0, tr.y + 52.0, tr.w - 8.0, 18.0), 12.5, Weight::Regular, theme::TEXT2, Align::Center);
        } else {
            let p = &cfg.profiles[i];
            cv.fill_rrect(well, 10.0, widgets::profile_tint(&p.icon));
            widgets::glyph_profile(cv, well, &p.icon);
            let on = i == pi;
            let c = if on { theme::TEXT } else { theme::TEXT2 };
            let wt = if on { Weight::Semibold } else { Weight::Regular };
            cv.text(&p.name, R::new(tr.x + 4.0, tr.y + 52.0, tr.w - 8.0, 18.0), 12.5, wt, c, Align::Center);
            // Its number: how many times the keyboard blinks for it.
            cv.text(&(i + 1).to_string(), R::new(tr.x + 9.0, tr.y + 6.0, 14.0, 14.0), 10.5, Weight::Semibold, theme::TEXT3, Align::Left);
            if on && auto_on {
                cv.text(crate::i18n::tr("авто"), R::new(tr.right() - 40.0, tr.y + 6.0, 32.0, 14.0), 10.5, Weight::Semibold, theme::ACCENT, Align::Right);
            }
        }
        cv.pop_transform();
        if live {
            ix.hit(tr.intersect(&vp), h);
        }
    }
    {
        let s = d.sel.v.clamp(0.0, (cfg.profiles.len() - 1).max(0) as f32);
        let (a, b) = (tile(s.floor() as usize), tile(s.ceil() as usize));
        let t = s - s.floor();
        let r = R::new(lerp(a.x, b.x, t), lerp(a.y, b.y, t), tw, TILE_H).inset(-3.5, -3.5);
        cv.stroke_rrect(r, 19.0, theme::ACCENT, 2.0);
    }
    y += count.div_ceil(COLS) as f32 * (TILE_H + TILE_GAP) + 6.0;

    // ---- this profile
    let grp = R::new(x, y, w, ROW * 2.0);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    let r1 = R::new(x, y, w, ROW);
    {
        let well = row_well(cv, r1, widgets::profile_tint(&prof.icon));
        widgets::glyph_profile(cv, well, &prof.icon);
    }
    value_row(cv, ix, grp, r1, DevHit::Icon, tr("Значок и название"), None, &prof.name, vp, live);
    let r2 = R::new(x, y + ROW, w, ROW);
    row_sep(cv, r2);
    widgets::glyph_apps(cv, row_well(cv, r2, tint::APPS));
    let apps_sub = if prof.apps.is_empty() {
        tr("Профиль включится, когда они впереди").to_string()
    } else {
        prof.apps.iter().map(|a| crate::apps::pretty_exe(a)).collect::<Vec<_>>().join(", ")
    };
    let apps_val = if prof.apps.is_empty() { tr("Выбрать").to_string() } else { prof.apps.len().to_string() };
    value_row(cv, ix, grp, r2, DevHit::Apps, tr("Приложения"), Some(&apps_sub), &apps_val, vp, live);
    y += grp.h + 8.0;

    y += 18.0;

    // ---- switching
    section(cv, tr("ПЕРЕКЛЮЧЕНИЕ"), x, y, w, None);
    y += 26.0;
    let grp = R::new(x, y, w, ROW * 4.0);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    let ar = R::new(x, y, w, ROW);
    let ah = Hit::Dev(DevHit::Auto);
    hover(cv, ix, grp, ar, ah);
    widgets::glyph_apps(cv, row_well(cv, ar, tint::APPS));
    texts(cv, ar, tr("Профиль по приложению"), Some(tr("Сам включается, пока оно впереди")), SWITCH_W + PIN_ROOM, theme::TEXT3);
    draw_switch(cv, ar.right() - SWITCH_W - 16.0, ar.cy(), d.auto_sw.v, ix.press_v(ah).max(0.0), false);
    if live {
        ix.hit(ar.intersect(&vp), ah);
    }
    pin_btn(cv, ix, ar, ah, Pin::AutoProfile, state, vp, live);
    let ir = R::new(x, y + ROW, w, ROW);
    row_sep(cv, ir);
    let (ival, isub) = indicate_words(cfg);
    if cfg.indicate_screen {
        widgets::glyph_island(cv, row_well(cv, ir, tint::ISLAND));
    } else {
        widgets::glyph_blink(cv, row_well(cv, ir, tint::BLINK));
    }
    value_row(cv, ix, grp, ir, DevHit::Indicate, tr("Показ"), Some(isub), &ival, vp, live);
    // A key that flips a switch: the notch shows it.
    let br = R::new(x, y + ROW * 2.0, w, ROW);
    let bh = Hit::Dev(DevHit::BindIsland);
    row_sep(cv, br);
    hover(cv, ix, grp, br, bh);
    widgets::glyph_island(cv, row_well(cv, br, tint::ISLAND));
    texts(cv, br, tr("Переключение в челке"), Some(tr("Когда кнопка что-то включает")), SWITCH_W + PIN_ROOM, theme::TEXT3);
    draw_switch(cv, br.right() - SWITCH_W - 16.0, br.cy(), d.binds_sw.v, ix.press_v(bh).max(0.0), false);
    if live {
        ix.hit(br.intersect(&vp), bh);
    }
    pin_btn(cv, ix, br, bh, Pin::BindIsland, state, vp, live);
    // A key that flips a mic effect: its sound.
    let sr = R::new(x, y + ROW * 3.0, w, ROW);
    let sh = Hit::Dev(DevHit::BindSound);
    row_sep(cv, sr);
    hover(cv, ix, grp, sr, sh);
    widgets::glyph_chime(cv, row_well(cv, sr, tint::CHIME));
    texts(cv, sr, tr("Звук переключения"), Some(tr("Когда кнопка переключает эффект микрофона")), SWITCH_W + PIN_ROOM, theme::TEXT3);
    draw_switch(cv, sr.right() - SWITCH_W - 16.0, sr.cy(), d.sound_sw.v, ix.press_v(sh).max(0.0), false);
    if live {
        ix.hit(sr.intersect(&vp), sh);
    }
    pin_btn(cv, ix, sr, sh, Pin::BindSound, state, vp, live);
    y += grp.h + 22.0;

    // ---- keys that switch profiles (they link the devices)
    section(cv, tr("КНОПКИ ПРОФИЛЕЙ"), x, y, w, None);
    y += 26.0;
    let switches: Vec<&Remap> = prof.remaps.iter().filter(|r| r.act.starts_with("profile:")).collect();
    let n_rows = switches.len() + 1;
    let grp = R::new(x, y, w, ROW * n_rows as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    for (i, rm) in switches.iter().enumerate() {
        let r = R::new(x, y + ROW * i as f32, w, ROW);
        if i > 0 {
            row_sep(cv, r);
        }
        let (glyph, tn): (fn(&Canvas, R), _) = if rm.from == mediakeys::KNOB_PRESS {
            (widgets::glyph_knob, tint::KNOB)
        } else if mediakeys::is_mouse(rm.from) {
            (widgets::glyph_mouse, tint::KEYS)
        } else {
            (widgets::glyph_keyboard, tint::KEYS)
        };
        glyph(cv, row_well(cv, r, tn));
        switch_row(cv, ix, grp, r, rm, vp, live);
    }
    {
        // A key that steps through the profiles in turn.
        let r = R::new(x, y + ROW * switches.len() as f32, w, ROW);
        if !switches.is_empty() {
            row_sep(cv, r);
        }
        let h = Hit::Dev(DevHit::NextBind);
        hover(cv, ix, grp, r, h);
        let capturing = d.capture == Capture::ProfileKey(NEXT_KEY);
        let (title, sub, warn) = capture_words(d, capturing, ("Кнопка по кругу", "Профили по очереди · советуем F6"));
        let tc = if warn { theme::RED } else if capturing { theme::ACCENT } else { theme::TEXT };
        widgets::glyph_plus(cv, row_well(cv, r, if warn { theme::RED } else if capturing { theme::ACCENT } else { tint::KEYS }));
        cv.text(&title, R::new(r.x + TEXT_X, r.y + 10.0, r.w - TEXT_X - 16.0, 22.0), 15.0, Weight::Regular, tc, Align::Left);
        cv.text(&sub, R::new(r.x + TEXT_X, r.y + 31.0, r.w - TEXT_X - 16.0, 18.0), 12.0, Weight::Regular, if warn { theme::TEXT2 } else { theme::TEXT3 }, Align::Left);
        if live {
            ix.hit(r.intersect(&vp), h);
        }
    }
    y += grp.h;
    y += 10.0;
    y += foot(cv, tr("Кнопка одного профиля — правый клик по нему."), x, y, w);

    // ---- danger zone: always last
    if cfg.profiles.len() > 1 {
        y += 22.0;
        let rr = R::new(x, y, w, 46.0);
        let h = Hit::Dev(DevHit::Delete);
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        cv.fill_rrect(rr, 16.0, theme::CELL);
        if hv + pv > 0.001 {
            cv.fill_rrect(rr, 16.0, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
        }
        cv.text(&tf!("Удалить «{}»", prof.name), rr, 15.0, Weight::Regular, theme::RED, Align::Center);
        if live {
            ix.hit(rr.intersect(&vp), h);
        }
        y += 46.0;
    }
    y
}

/// The "Показ" row's value and subtitle.
fn indicate_words(cfg: &DevicesCfg) -> (String, &'static str) {
    let kb = match cfg.indicate.as_str() {
        "blink" => Some("дыхание"),
        "wave" => Some("волна"),
        _ => None,
    };
    let kb = kb.map(tr);
    match (cfg.indicate_screen, kb) {
        (true, Some(k)) => (tf!("Челка, {}", k), tr("Сверху экрана и на клавиатуре")),
        (true, None) => (tr("Челка").into(), tr("Сверху экрана")),
        (false, Some(k)) => {
            let mut c = k.chars();
            (c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default(), tr("На клавиатуре"))
        }
        (false, None) => (tr("Нет##none").into(), tr("Профиль не показывается")),
    }
}

/// The picker over the right side, from `y0`; returns where it ends.
#[allow(clippy::too_many_arguments)]
pub fn picker(cv: &Canvas, ix: &mut Interact<Hit>, d: &DevUi, state: &UiState, rows: &[Row], x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let Some(pick) = d.pick else { return y0 };
    let combo = matches!((d.capture, pick), (Capture::Combo(a), Pick::Bind(b)) if a == b);
    let opts = options(pick, state, rows, Some(d));
    let mut y = y0;
    cv.text(&d.pick_title(), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
    y += 46.0;
    let prof = state.dev_cfg.profiles.get(state.profile_now).map(|p| p.name.as_str()).unwrap_or("");
    let intro = match pick {
        Pick::Apps => tf!("Пока одно из них впереди, включён «{}».", prof),
        Pick::Indicate => tr("Как видно, что профиль сменился.").to_string(),
        Pick::Ticks => tr("Сколько щелчков подряд переключают трек.").to_string(),
        Pick::Bind(_) => tf!("Что делает в профиле «{}».", prof),
        Pick::Copy(vk) => {
            let what = bind_of(&state.dev_cfg.profiles[state.profile_now.min(state.dev_cfg.profiles.len().saturating_sub(1))], vk).map(bind_label).unwrap_or_default();
            tf!("Где ещё {} делает «{}».", mediakeys::key_name(vk, 0), what)
        }
        _ => tf!("В профиле «{}».", prof),
    };
    let (_, ih) = cv.g.measure(&intro, 13.5, Weight::Regular, w);
    cv.para(&intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
    y += ih + 18.0;
    // The knob's own presses come first, the keys after them.
    let knob = pick == Pick::Bind(mediakeys::KNOB_PRESS);
    if let Pick::Bind(from) = pick {
        if !knob {
            y = palette(cv, ix, state, from, x, y, w, vp, live);
        }
    }
    if opts.is_empty() {
        let grp = R::new(x, y, w, OROW);
        cv.fill_rrect(grp, 16.0, theme::CELL);
        cv.text(tr("Ищу приложения…"), grp, 14.0, Weight::Regular, theme::TEXT2, Align::Center);
        y += OROW + 10.0;
    }
    // Groups: a heading, then its rows in one rounded cell.
    let mut i = 0;
    while i < opts.len() {
        let g = opts[i].group;
        let end = (i..opts.len()).find(|&j| opts[j].group != g).unwrap_or(opts.len());
        if !g.is_empty() {
            section(cv, tr(g), x, y, w, None);
            y += 26.0;
        }
        let grp = R::new(x, y, w, OROW * (end - i) as f32);
        if grp.bottom() >= vp.y && grp.y <= vp.bottom() {
            cv.fill_rrect(grp, 16.0, theme::CELL);
        }
        for (k, o) in opts[i..end].iter().enumerate() {
            let oi = i + k;
            let r = R::new(x, y + OROW * k as f32, w, OROW);
            if r.bottom() < vp.y || r.y > vp.bottom() {
                continue;
            }
            let h = Hit::Dev(DevHit::Pick(oi as u8));
            hover(cv, ix, grp, r, h);
            if k > 0 {
                row_sep(cv, r);
            }
            match &o.icon {
                OptIcon::Profile(id) => {
                    let well = row_well(cv, r, widgets::profile_tint(id));
                    widgets::glyph_profile(cv, well, id);
                }
                OptIcon::Glyph(g, c) => g(cv, row_well(cv, r, *c)),
                OptIcon::Pin(p) => p.draw_icon(cv, R::new(r.x + widgets::ICON_X, r.cy() - 14.0, 28.0, 28.0), state),
                OptIcon::App(row) => {
                    let ir = R::new(r.x + widgets::ICON_X, r.cy() - 14.0, 28.0, 28.0);
                    match row.and_then(|i| rows.get(i)).and_then(|r| r.icon.as_ref()) {
                        Some(b) => cv.image(b, ir, 1.0),
                        None => {
                            cv.fill_rrect_accent(ir, 8.0, 0.85);
                            let letter: String = o.label.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                            cv.text(&letter, ir, 14.0, Weight::Semibold, theme::WHITE, Align::Center);
                        }
                    }
                }
            }
            let tx = r.x + TEXT_X;
            let tw = r.right() - 44.0 - tx;
            let capturing = o.id == "combo" && combo;
            let lc = if capturing { theme::ACCENT } else { theme::TEXT };
            match &o.sub {
                Some(s) => {
                    cv.text(&o.label, R::new(tx, r.y + 7.0, tw, 22.0), 15.0, Weight::Regular, lc, Align::Left);
                    cv.text(s, R::new(tx, r.y + 27.0, tw, 18.0), 12.0, Weight::Regular, if capturing { gfx::with_a(theme::ACCENT, 0.8) } else { theme::TEXT3 }, Align::Left);
                }
                None => cv.text(&o.label, R::new(tx, r.y, tw, r.h), 15.0, Weight::Regular, lc, Align::Left),
            }
            if o.on {
                let (cx, cy) = (r.right() - 26.0, r.cy());
                cv.polyline(&[(cx - 6.0, cy), (cx - 1.5, cy + 4.5), (cx + 6.5, cy - 5.0)], theme::ACCENT, 2.2);
            }
            if live {
                ix.hit(r.intersect(&vp), h);
            }
        }
        y += grp.h + 18.0;
        if knob && i == 0 {
            y = palette(cv, ix, state, mediakeys::KNOB_PRESS, x, y, w, vp, live);
        }
        i = end;
    }
    let note = tr(match pick {
        Pick::Apps => "Одно приложение — в одном профиле. Уйдёт с экрана — вернётся выбранный вручную.",
        Pick::Bind(mediakeys::KNOB_PRESS) => "Профили и переключатели — во всех профилях сразу.",
        Pick::Bind(vk) if mediakeys::is_mouse(vk) => "Для любой мыши. Профили и переключатели — во всех профилях сразу.",
        Pick::Bind(_) => "Для любой клавиатуры. Профили и переключатели — во всех профилях сразу.",
        _ => "",
    });
    if !note.is_empty() {
        y += foot(cv, note, x, y - 8.0, w);
    }
    y
}

/// The keys a key can send, picked as on the official AULA app: media
/// keys on top, then a full layout. Returns where it ends.
#[allow(clippy::too_many_arguments)]
fn palette(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, from: u32, x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let mut y = y0;
    let cur = state.dev_cfg.profiles.get(state.profile_now).and_then(|p| bind_of(p, from));
    let to_key = cur.filter(|r| r.act.is_empty() && r.mods == 0).map(|r| r.to);
    let to_tap = cur.and_then(|r| r.act.strip_prefix("tap:")).and_then(|v| v.parse::<u32>().ok());
    section(cv, tr("КЛАВИША"), x, y, w, None);
    y += 26.0;
    let n = devart::MEDIA_KEYS.len() as f32;
    let gap = 4.0;
    let bw = ((w - gap * (n - 1.0)) / n).min(40.0);
    let bh = bw.min(34.0);
    for (i, vk) in devart::MEDIA_KEYS.into_iter().enumerate() {
        let r = R::new(x + i as f32 * (bw + gap), y, bw, bh);
        let h = Hit::Dev(DevHit::PadTap(vk as u16));
        let on = to_tap == Some(vk);
        let hv = ix.hover_v(h);
        cv.fill_rrect(r, 8.0, rgba(1.0, 1.0, 1.0, 0.085 + 0.07 * hv));
        if on {
            cv.fill_rrect(r, 8.0, gfx::with_a(theme::ACCENT, 0.4));
            cv.stroke_rrect(r.inset(-1.0, -1.0), 9.0, theme::ACCENT, 1.5);
        }
        let s = (bh * 0.62).min(r.w - 6.0);
        devart::media_icon(cv, R::new(r.cx() - s * 0.5, r.cy() - s * 0.5, s, s), vk, gfx::mix(theme::TEXT2, theme::TEXT, hv.max(on as u8 as f32)));
        if live {
            ix.hit(r.intersect(&vp), h);
        }
    }
    y += bh + 8.0;
    let lh = w / (devart::FULL_W + 0.6) * (devart::FULL_H + 0.6);
    let lr = R::new(x, y, w, lh);
    let hits = {
        let hl = |vk: u32| if to_key == Some(vk) { 1.0 } else { ix.hover_v(Hit::Dev(DevHit::PadKey(vk as u16))) };
        devart::layout(cv, lr, &devart::KbLook { light: (20, 0, 0), t: 0.0, detail: true, key_hl: &hl, bound: &[], knob_hl: 0.0, accent: theme::ACCENT })
    };
    if live {
        for (r, vk) in hits.keys {
            ix.hit(r.intersect(&vp), Hit::Dev(DevHit::PadKey(vk as u16)));
        }
    }
    y + lh + 18.0
}

// ------------------------------------------------------------ battery bell --

/// The bell by the charge, right edge at `right`: lit while a notice is
/// set. Its rect.
fn bell_button(cv: &Canvas, right: f32, cy: f32, on: bool, hover: f32, press: f32) -> R {
    let r = R::new(right - 28.0, cy - 14.0, 28.0, 28.0);
    cv.push_transform(gfx::scale_around(1.0 - 0.1 * press.max(0.0), r.cx(), r.cy(), 0.0, 0.0));
    if on {
        cv.fill_circle(r.cx(), r.cy(), 14.0, gfx::with_a(theme::ACCENT, 0.16 + 0.08 * hover));
        widgets::glyph_bell(cv, r.cx(), r.cy(), 0.82, theme::ACCENT);
    } else {
        if hover > 0.001 {
            cv.fill_circle(r.cx(), r.cy(), 14.0, rgba(1.0, 1.0, 1.0, 0.08 * hover));
        }
        widgets::glyph_bell(cv, r.cx(), r.cy(), 0.82, gfx::mix(gfx::with_a(theme::TEXT3, 0.8), theme::TEXT2, hover));
    }
    cv.pop_transform();
    r
}

const AW: f32 = 300.0;
const AH: f32 = 16.0 + 36.0 + 16.0 + 48.0 + 16.0 + 40.0 + 16.0;

/// The bell's card: "notify at N %", the level set already (or the usual
/// one) so it can be saved at once. Takes every click while open.
pub fn alert_card(cv: &Canvas, ix: &mut Interact<Hit>, d: &DevUi, state: &UiState, card: R) {
    let Some(a) = d.alert.as_ref() else { return };
    let t = d.alert_t.v;
    if t <= 0.001 {
        return;
    }
    let live = d.alert_t.to > 0.5;
    let set = state.dev_cfg.battery_alert.get(&a.dev).copied();
    // Under the bell, where it was drawn this frame.
    let (ax, ay) = d.bell_at.get();
    let x = (ax + 40.0 - AW).clamp(card.x + 12.0, card.right() - 12.0 - AW);
    let y = ay + 22.0;
    let r = R::new(x, y, AW, AH);
    if live {
        ix.hit(card, Hit::Dev(DevHit::AlertOff));
        ix.hit(r, Hit::Dev(DevHit::AlertCard));
    }
    let tc = t.clamp(0.0, 1.0);
    let s = lerp(0.94, 1.0, t.min(1.04));
    cv.push_layer(tc, None);
    cv.push_transform(gfx::scale_around(s, ax.clamp(r.x, r.right()), r.y, 0.0, (1.0 - tc) * -6.0));
    cv.shadow(r, 18.0, 28.0, 10.0, 0.6);
    cv.fill_rrect(r, 18.0, rgba(0.155, 0.155, 0.165, 0.985));
    cv.stroke_rrect(r.inset(0.5, 0.5), 18.0, rgba(1.0, 1.0, 1.0, 0.08), 1.0);
    let (ix0, iw) = (x + 16.0, AW - 32.0);
    let mut cy = y + 16.0;

    // ---- what it is
    let well = R::new(ix0, cy, 36.0, 36.0);
    cv.fill_rrect(well, 11.0, tint::LOW);
    widgets::glyph_bell(cv, well.cx(), well.cy(), 0.95, theme::WHITE);
    let tx = well.right() + 12.0;
    cv.text(tr("Уведомить о заряде"), R::new(tx, cy - 1.0, ix0 + iw - tx, 20.0), 15.0, Weight::Semibold, theme::TEXT, Align::Left);
    cv.text(tr("Сверху экрана, один раз"), R::new(tx, cy + 19.0, ix0 + iw - tx, 16.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
    cy += 36.0 + 16.0;

    // ---- the level: "при" [−] [ 20 % ] [+]
    let row = R::new(ix0, cy, iw, 48.0);
    cv.fill_rrect(row, 12.0, theme::CELL);
    cv.text(tr("Когда останется"), R::new(row.x + 14.0, row.y, 140.0, row.h), 14.0, Weight::Regular, theme::TEXT2, Align::Left);
    let step = |cv: &Canvas, ix: &mut Interact<Hit>, cx: f32, h: DevHit, plus: bool| {
        let hh = Hit::Dev(h);
        let (hv, pv) = (ix.hover_v(hh), ix.press_v(hh).max(0.0));
        cv.fill_circle(cx, row.cy(), 13.0 - pv, rgba(1.0, 1.0, 1.0, 0.07 + 0.07 * hv));
        let c = gfx::mix(theme::TEXT2, theme::TEXT, hv);
        cv.line(cx - 4.5, row.cy(), cx + 4.5, row.cy(), c, 1.6);
        if plus {
            cv.line(cx, row.cy() - 4.5, cx, row.cy() + 4.5, c, 1.6);
        }
        if live {
            ix.hit(R::new(cx - 16.0, row.cy() - 16.0, 32.0, 32.0), hh);
        }
    };
    let plus_x = row.right() - 22.0;
    let field = R::new(plus_x - 18.0 - 64.0, row.cy() - 15.0, 64.0, 30.0);
    step(cv, ix, plus_x, DevHit::AlertUp, true);
    step(cv, ix, field.x - 18.0, DevHit::AlertDown, false);
    let fh = Hit::Dev(DevHit::AlertField);
    let ok = d.alert_value().is_some();
    cv.fill_rrect(field, 9.0, rgba(1.0, 1.0, 1.0, 0.06 + 0.02 * ix.hover_v(fh)));
    cv.stroke_rrect(field.inset(0.75, 0.75), 9.0, if ok { gfx::with_a(theme::ACCENT, 0.9) } else { theme::RED }, 1.5);
    let num = if a.text.is_empty() { "–" } else { a.text.as_str() };
    let nw = cv.measure(num, 16.0, Weight::Semibold);
    let pw = cv.measure("%", 14.0, Weight::Regular);
    let nx = field.cx() - (nw + 3.0 + pw) * 0.5;
    if a.fresh && !a.text.is_empty() {
        cv.fill_rrect(R::new(nx - 3.0, field.cy() - 11.0, nw + 6.0, 22.0), 5.0, gfx::with_a(theme::ACCENT, 0.32));
    }
    cv.text(num, R::new(nx, field.y, nw + 2.0, field.h), 16.0, Weight::Semibold, if a.text.is_empty() { theme::TEXT3 } else { theme::TEXT }, Align::Left);
    if !a.fresh {
        cv.line(nx + nw + 1.5, field.cy() - 8.0, nx + nw + 1.5, field.cy() + 8.0, theme::ACCENT, 1.6);
    }
    cv.text("%", R::new(nx + nw + 3.0, field.y, pw + 2.0, field.h), 14.0, Weight::Regular, theme::TEXT3, Align::Left);
    if live {
        ix.hit(field, fh);
    }
    cy += 48.0 + 16.0;

    // ---- turn off (if set) · save
    let btn = |cv: &Canvas, ix: &mut Interact<Hit>, br: R, label: &str, h: DevHit, primary: bool| {
        let hh = Hit::Dev(h);
        let (hv, pv) = (ix.hover_v(hh), ix.press_v(hh).max(0.0));
        cv.push_transform(gfx::scale_around(1.0 - 0.04 * pv, br.cx(), br.cy(), 0.0, 0.0));
        if primary {
            cv.fill_rrect_accent(br, 11.0, 0.9 + 0.1 * hv);
        } else {
            cv.fill_rrect(br, 11.0, rgba(1.0, 1.0, 1.0, 0.07 + 0.05 * hv));
        }
        cv.text(label, br, 14.0, if primary { Weight::Semibold } else { Weight::Regular }, if primary { theme::WHITE } else { theme::TEXT }, Align::Center);
        cv.pop_transform();
        if live {
            ix.hit(br, hh);
        }
    };
    let bw = (iw - 10.0) * 0.5;
    if set.is_some() {
        btn(cv, ix, R::new(ix0, cy, bw, 40.0), tr("Выключить"), DevHit::AlertStop, false);
        btn(cv, ix, R::new(ix0 + bw + 10.0, cy, bw, 40.0), tr("Сохранить"), DevHit::AlertSave, true);
    } else {
        btn(cv, ix, R::new(ix0, cy, iw, 40.0), tr("Сохранить"), DevHit::AlertSave, true);
    }
    cv.pop_transform();
    cv.pop_layer();
}

// ----------------------------------------------------------- profile menu --

const MW: f32 = 340.0;
const MROW: f32 = 44.0;
const LOOK: f32 = 28.0;

/// Height of the menu with `keys` bound keys.
fn menu_h(keys: usize, can_delete: bool) -> f32 {
    let mut h = 16.0 + 44.0 + 18.0; // name
    h += 22.0 + LOOK + 18.0; // looks
    h += 22.0 + MROW * (keys + 1) as f32 + 10.0; // keys
    if can_delete {
        h += 1.0 + MROW;
    }
    h + 6.0
}

/// The menu over a profile (right click): name, look, the key that
/// switches to it, delete. Drawn over the page; takes every click while open.
pub fn profile_menu(cv: &Canvas, ix: &mut Interact<Hit>, d: &DevUi, state: &UiState, card: R, vp: R) {
    let Some(m) = d.menu.as_ref() else { return };
    let t = d.menu_t.v;
    if t <= 0.001 {
        return;
    }
    let cfg = &state.dev_cfg;
    let Some(p) = cfg.profiles.get(m.idx) else { return };
    let live = d.menu_t.to > 0.5;
    let keys = profile_keys(cfg, m.idx);
    let can_delete = cfg.profiles.len() > 1;
    let mh = menu_h(keys.len(), can_delete);
    let (ax, ay) = m.at;
    let x = (ax - 28.0).clamp(card.x + 12.0, card.right() - 12.0 - MW);
    let mut y = ay + 12.0;
    if y + mh > vp.bottom() - 8.0 {
        y = (ay - 12.0 - mh).max(vp.y + 8.0);
    }
    let r = R::new(x, y, MW, mh);
    if live {
        // Everything outside closes it; nothing under it reacts.
        ix.hit(card, Hit::Dev(DevHit::MenuOff));
        ix.hit(r, Hit::Dev(DevHit::MenuCard));
    }
    let tc = t.clamp(0.0, 1.0);
    let s = lerp(0.94, 1.0, t.min(1.04));
    let (ox, oy) = (ax.clamp(r.x, r.right()), if ay < r.y { r.y } else { r.bottom() });
    cv.push_layer(tc, None);
    cv.push_transform(gfx::scale_around(s, ox, oy, 0.0, (1.0 - tc) * if ay < r.y { -6.0 } else { 6.0 }));
    cv.shadow(r, 18.0, 28.0, 10.0, 0.6);
    cv.fill_rrect(r, 18.0, rgba(0.155, 0.155, 0.165, 0.985));
    cv.stroke_rrect(r.inset(0.5, 0.5), 18.0, rgba(1.0, 1.0, 1.0, 0.08), 1.0);

    let tint = widgets::profile_tint(&p.icon);
    let ix0 = x + 16.0;
    let iw = MW - 32.0;
    let mut cy = y + 16.0;

    // ---- name: the profile's look, then the field (typing goes there)
    let well = R::new(ix0, cy, 44.0, 44.0);
    cv.fill_rrect(well, 13.0, tint);
    cv.push_transform(gfx::scale_around(1.15, well.cx(), well.cy(), 0.0, 0.0));
    widgets::glyph_profile(cv, well, &p.icon);
    cv.pop_transform();
    let field = R::new(well.right() + 12.0, cy + 4.0, ix0 + iw - well.right() - 12.0, 36.0);
    let fh = Hit::Dev(DevHit::MenuName);
    let capturing = d.capture == Capture::ProfileKey(m.idx as u8);
    let focus = !capturing;
    cv.fill_rrect(field, 10.0, rgba(1.0, 1.0, 1.0, 0.06 + 0.02 * ix.hover_v(fh)));
    cv.stroke_rrect(field.inset(0.75, 0.75), 10.0, if focus { gfx::with_a(theme::ACCENT, 0.9) } else { theme::HAIRLINE }, 1.5);
    let tx = field.x + 12.0;
    let tw = cv.measure(&m.name, 15.0, Weight::Regular).min(field.w - 26.0);
    if m.name.is_empty() {
        cv.text(&p.name, R::new(tx, field.y, field.w - 24.0, field.h), 15.0, Weight::Regular, theme::TEXT3, Align::Left);
    } else {
        if m.fresh && focus {
            cv.fill_rrect(R::new(tx - 3.0, field.cy() - 11.0, tw + 6.0, 22.0), 5.0, gfx::with_a(theme::ACCENT, 0.32));
        }
        cv.text(&m.name, R::new(tx, field.y, field.w - 24.0, field.h), 15.0, Weight::Regular, theme::TEXT, Align::Left);
    }
    if focus && !m.fresh {
        let cx = if m.name.is_empty() { tx } else { tx + tw + 1.5 };
        cv.line(cx, field.cy() - 9.0, cx, field.cy() + 9.0, theme::ACCENT, 1.6);
    }
    if live {
        ix.hit(field, fh);
    }
    cy += 44.0 + 18.0;

    // ---- looks
    section(cv, tr("ЗНАЧОК"), x + 2.0, cy, MW - 4.0, None);
    cy += 22.0;
    let n = PROFILES.len();
    let gap = (iw - LOOK * n as f32) / (n - 1) as f32;
    for (k, l) in PROFILES.iter().enumerate() {
        let wr = R::new(ix0 + k as f32 * (LOOK + gap), cy, LOOK, LOOK);
        let h = Hit::Dev(DevHit::MenuIcon(k as u8));
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        let on = p.icon == l.0;
        cv.push_transform(gfx::scale_around(1.0 + 0.1 * hv - 0.08 * pv, wr.cx(), wr.cy(), 0.0, 0.0));
        cv.fill_rrect(wr, 9.0, l.2);
        cv.push_transform(gfx::scale_around(0.82, wr.cx(), wr.cy(), 0.0, 0.0));
        widgets::glyph_profile(cv, wr, l.0);
        cv.pop_transform();
        cv.pop_transform();
        if on {
            cv.stroke_rrect(wr.inset(-3.5, -3.5), 12.0, theme::WHITE, 2.0);
        }
        if live {
            ix.hit(wr.inset(-gap * 0.5, -4.0), h);
        }
    }
    cy += LOOK + 18.0;

    // ---- the keys that switch to it
    section(cv, tr("КНОПКА"), x + 2.0, cy, MW - 4.0, Some(tr("во всех профилях")));
    cy += 22.0;
    let grp = R::new(x + 8.0, cy, MW - 16.0, MROW * (keys.len() + 1) as f32);
    cv.fill_rrect(grp, 12.0, theme::CELL);
    for (k, vk) in keys.iter().enumerate() {
        let rr = R::new(grp.x, cy + MROW * k as f32, grp.w, MROW);
        if k > 0 {
            cv.fill_rect(R::new(rr.x + 48.0, rr.y, rr.w - 48.0, 0.75), theme::SEP);
        }
        let (glyph, tn): (fn(&Canvas, R), _) = if *vk == mediakeys::KNOB_PRESS {
            (widgets::glyph_knob, tint::KNOB)
        } else if mediakeys::is_mouse(*vk) {
            (widgets::glyph_mouse, tint::KEYS)
        } else {
            (widgets::glyph_keyboard, tint::KEYS)
        };
        let wl = R::new(rr.x + 10.0, rr.cy() - 13.0, 26.0, 26.0);
        cv.fill_rrect(wl, 7.0, tn);
        cv.push_transform(gfx::scale_around(0.9, wl.cx(), wl.cy(), 0.0, 0.0));
        glyph(cv, wl);
        cv.pop_transform();
        cv.text(&mediakeys::key_name(*vk, 0), R::new(rr.x + 48.0, rr.y, rr.w - 96.0, rr.h), 14.5, Weight::Regular, theme::TEXT, Align::Left);
        // ✕: unbind.
        let h = Hit::Dev(DevHit::MenuUnbind(*vk));
        let (bx, by) = (rr.right() - 22.0, rr.cy());
        let hv = ix.hover_v(h);
        cv.fill_circle(bx, by, 11.0, rgba(1.0, 1.0, 1.0, 0.06 + 0.08 * hv));
        let c = gfx::mix(theme::TEXT2, theme::TEXT, hv);
        cv.line(bx - 3.8, by - 3.8, bx + 3.8, by + 3.8, c, 1.5);
        cv.line(bx - 3.8, by + 3.8, bx + 3.8, by - 3.8, c, 1.5);
        if live {
            ix.hit(R::new(bx - 15.0, by - 15.0, 30.0, 30.0), h);
        }
    }
    {
        let rr = R::new(grp.x, cy + MROW * keys.len() as f32, grp.w, MROW);
        if !keys.is_empty() {
            cv.fill_rect(R::new(rr.x + 48.0, rr.y, rr.w - 48.0, 0.75), theme::SEP);
        }
        let h = Hit::Dev(DevHit::MenuBind);
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        if hv + pv > 0.001 {
            cv.push_layer(1.0, Some((grp, 12.0)));
            cv.fill_rect(rr, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
            cv.pop_layer();
        }
        let (label, sub, warn) = capture_words(d, capturing, (if keys.is_empty() { "Назначить кнопку" } else { "Ещё кнопку" }, if keys.is_empty() { "Лучше F13–F24 или боковую мыши" } else { "" }));
        let wl = R::new(rr.x + 10.0, rr.cy() - 13.0, 26.0, 26.0);
        cv.fill_rrect(wl, 7.0, if warn { theme::RED } else if capturing { theme::ACCENT } else { gfx::with_a(tint::KEYS, 0.55) });
        widgets::glyph_plus(cv, wl);
        let lc = if warn { theme::RED } else if capturing { theme::ACCENT } else { theme::TEXT };
        if sub.is_empty() {
            cv.text(&label, R::new(rr.x + 48.0, rr.y, rr.w - 56.0, rr.h), 14.5, Weight::Regular, lc, Align::Left);
        } else {
            cv.text(&label, R::new(rr.x + 48.0, rr.y + 4.0, rr.w - 56.0, 20.0), 14.5, Weight::Regular, lc, Align::Left);
            cv.text(&sub, R::new(rr.x + 48.0, rr.y + 23.0, rr.w - 56.0, 16.0), 11.5, Weight::Regular, if warn { theme::TEXT2 } else { theme::TEXT3 }, Align::Left);
        }
        if live {
            ix.hit(rr, h);
        }
    }
    cy += grp.h + 10.0;

    // ---- delete (asks once more)
    if can_delete {
        cv.fill_rect(R::new(x, cy, MW, 0.75), theme::SEP);
        cy += 1.0;
        let rr = R::new(x, cy, MW, MROW);
        let h = Hit::Dev(DevHit::MenuDelete);
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        if hv + pv > 0.001 {
            cv.push_layer(1.0, Some((r, 18.0)));
            cv.fill_rect(rr, rgba(1.0, 0.27, 0.23, 0.06 * hv + 0.08 * pv));
            cv.pop_layer();
        }
        let label = if m.confirm { tr("Точно удалить?").to_string() } else { tf!("Удалить «{}»", p.name) };
        cv.text(&label, rr, 14.5, if m.confirm { Weight::Semibold } else { Weight::Regular }, theme::RED, Align::Center);
        if live {
            ix.hit(rr, h);
        }
    }
    cv.pop_transform();
    cv.pop_layer();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg3() -> DevicesCfg {
        let mut c = DevicesCfg::default();
        for n in ["Музыка", "Игры"] { // no-i18n
            c.profiles.push(Profile { name: n.into(), ..Default::default() });
        }
        c
    }

    #[test]
    fn profile_keys_warn_when_taken() {
        let mut c = cfg3();
        // F6 is free; Page Up has a job of its own.
        assert_eq!(clash_of(&c, 0x75, "profile:next"), None);
        assert!(clash_of(&c, 0x21, "profile:next").is_some());
        // Ctrl+F6 is free, Ctrl+C isn't.
        assert_eq!(clash_of(&c, mediakeys::combo_code(0x75, 1), "profile:next"), None);
        assert!(clash_of(&c, mediakeys::combo_code(0x43, 1), "profile:next").is_some());
        // Another bind on it, even in one profile.
        set_bind(&mut c, 1, 0x05, Some(Remap { from: 0x05, to: 0x43, mods: 1, act: String::new(), ..Default::default() }));
        assert!(clash_of(&c, 0x05, "profile:next").unwrap().contains("«Музыка»")); // no-i18n
        // The same bind again: nothing to warn about.
        set_bind(&mut c, 0, 0x76, Some(Remap { from: 0x76, act: "profile:next".into(), ..Default::default() }));
        assert_eq!(clash_of(&c, 0x76, "profile:next"), None);
        // The knob: only a press someone chose counts.
        assert_eq!(clash_of(&c, mediakeys::KNOB_PRESS, "profile:next"), None);
        c.profiles[2].knob_press = "play".into();
        assert!(clash_of(&c, mediakeys::KNOB_PRESS, "profile:next").is_some());
        c.profiles[2].knob_press = "profile".into();
        assert_eq!(clash_of(&c, mediakeys::KNOB_PRESS, "profile:next"), None);
    }

    #[test]
    fn combo_codes_round_trip() {
        let c = mediakeys::combo_code(0x21, 1 | 2);
        assert_eq!(mediakeys::split_code(c), (0x21, 3));
        assert_eq!(mediakeys::key_name(c, 0), "Ctrl+Shift+Page Up");
        assert_eq!(mediakeys::combo_code(0x75, 0), 0x75);
        assert!(mediakeys::is_mouse(mediakeys::combo_code(0x05, 1)));
        assert!(!crate::headset::is_gesture(c) && !mediakeys::is_mouse(crate::headset::encode(&[5])));
        // Unbinding one profile's switch takes it from all.
        let mut cfg = cfg3();
        set_bind(&mut cfg, 0, c, Some(Remap { from: c, act: "profile:next".into(), ..Default::default() }));
        assert!(cfg.profiles.iter().all(|p| bind_of(p, c).is_some()));
        set_bind(&mut cfg, 0, c, None);
        assert!(cfg.profiles.iter().all(|p| bind_of(p, c).is_none()));
    }

    #[test]
    fn switch_bind_goes_to_every_profile_until_taken_off() {
        let mut c = cfg3();
        let pin = |id: &str| Some(Remap { from: 0x78, act: format!("pin:{id}"), ..Default::default() });
        // Profile 2 has F9 for something of its own: that stays.
        set_bind(&mut c, 2, 0x78, Some(Remap { from: 0x78, to: 0x43, mods: 1, act: String::new(), ..Default::default() }));
        set_bind(&mut c, 0, 0x78, pin("mic_denoise"));
        assert_eq!(bind_of(&c.profiles[1], 0x78), pin("mic_denoise").as_ref());
        assert_eq!(bind_of(&c.profiles[2], 0x78).map(|r| r.to), Some(0x43));
        // Changed: the copies follow.
        set_bind(&mut c, 0, 0x78, pin("mic"));
        assert_eq!(bind_of(&c.profiles[1], 0x78), pin("mic").as_ref());
        // Taken off in one profile: only there.
        set_bind(&mut c, 1, 0x78, None);
        assert!(bind_of(&c.profiles[1], 0x78).is_none());
        assert_eq!(bind_of(&c.profiles[0], 0x78), pin("mic").as_ref());
        // From a profile switch (in every profile) to a switch's bind.
        set_bind(&mut c, 0, 0x79, Some(Remap { from: 0x79, act: "profile:next".into(), ..Default::default() }));
        set_bind(&mut c, 1, 0x79, Some(Remap { from: 0x79, act: "pin:taskbar".into(), ..Default::default() }));
        assert!(c.profiles.iter().all(|p| bind_of(p, 0x79).is_some_and(|r| r.act == "pin:taskbar")));
    }

    #[test]
    fn profile_switch_lives_in_every_profile() {
        let mut c = cfg3();
        set_bind(&mut c, 1, 0x05, Some(Remap { from: 0x05, act: "profile:Игры".into(), ..Default::default() })); // no-i18n
        assert!(c.profiles.iter().all(|p| p.remaps.iter().any(|r| r.from == 0x05 && r.act == "profile:Игры"))); // no-i18n
        // Back to a plain combo in one profile: gone from the others.
        set_bind(&mut c, 0, 0x05, Some(Remap { from: 0x05, to: 0x43, mods: 1, act: String::new(), ..Default::default() }));
        assert_eq!(c.profiles[0].remaps.len(), 1);
        assert!(c.profiles[1].remaps.is_empty() && c.profiles[2].remaps.is_empty());
    }

    #[test]
    fn own_binds_stay_in_their_profile() {
        let mut c = cfg3();
        set_bind(&mut c, 2, 0x7C, Some(Remap { from: 0x7C, to: 0x4D, mods: 3, act: String::new(), ..Default::default() }));
        set_bind(&mut c, 0, 0x7C, Some(Remap { from: 0x7C, act: "tap:179".into(), ..Default::default() }));
        assert_eq!(c.profiles[2].remaps[0].to, 0x4D);
        assert_eq!(c.profiles[0].remaps[0].act, "tap:179");
        set_bind(&mut c, 0, 0x7C, None);
        assert!(c.profiles[0].remaps.is_empty());
        assert_eq!(c.profiles[2].remaps.len(), 1);
    }

    #[test]
    fn rename_carries_its_keys() {
        let mut c = cfg3();
        let act = format!("profile:{}", c.profiles[1].name);
        set_bind(&mut c, 0, 0x7C, Some(Remap { from: 0x7C, act, ..Default::default() }));
        let other = c.profiles[0].name.clone();
        rename(&mut c, 1, "  Стримы "); // no-i18n
        assert_eq!(c.profiles[1].name, "Стримы"); // no-i18n
        assert!(c.profiles.iter().all(|p| p.remaps.iter().any(|r| r.act == "profile:Стримы"))); // no-i18n
        assert_eq!(profile_keys(&c, 1), vec![0x7C]);
        // Taken or empty names.
        rename(&mut c, 1, &other);
        assert_eq!(c.profiles[1].name, format!("{other} 2"));
        rename(&mut c, 1, "   ");
        assert_eq!(c.profiles[1].name, format!("{other} 2"));
    }

    #[test]
    fn delete_keeps_the_active_one() {
        let mut c = cfg3();
        c.active = 2;
        let keep = c.profiles[2].name.clone();
        assert!(delete_profile(&mut c, 0));
        assert_eq!(c.profiles[c.active].name, keep);
        assert!(delete_profile(&mut c, 1));
        assert_eq!(c.active, 0);
        assert!(!delete_profile(&mut c, 0));
    }

    #[test]
    fn dpi_ladder_stays_in_range() {
        assert_eq!(dpi_step(800, 100, 44000, true), 1000);
        assert_eq!(dpi_step(44000, 100, 44000, true), 44000);
        assert_eq!(dpi_step(100, 100, 44000, false), 100);
        assert_eq!(dpi_step(1300, 100, 3000, true), 1600);
        assert_eq!(dpi_step(2400, 100, 3000, true), 3000);
    }

    #[test]
    fn labels() {
        assert_eq!(bind_label(&Remap { from: 5, to: 0x43, mods: 1, act: String::new(), ..Default::default() }), "Копировать"); // no-i18n
        assert_eq!(bind_label(&Remap { from: 5, act: "profile:Игры".into(), ..Default::default() }), "Профиль «Игры»"); // no-i18n
        assert_eq!(bind_label(&Remap { from: 5, act: "dpi:shift".into(), ..Default::default() }), "Сдвиг DPI"); // no-i18n
    }
}
