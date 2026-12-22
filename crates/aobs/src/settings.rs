//! The main window: iOS Settings style list of apps to hide, veil style,
//! master switch. Opened from the tray popup.

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use aobs_spoiler::Palette;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE};

use crate::apps::{self, AppInfo};
use crate::audio::Status as AudioStatus;
use crate::ui::anim::{lerp, ramp, Anim};
use crate::ui::gfx::{self, draw_chevron, draw_switch, rgba, theme, Align, Canvas, Gfx, Weight, R, SWITCH_W};
use crate::ui::interact::Interact;
use crate::ui::pins::{self, EditHit, EditLayout, Pin};
use crate::ui::veil_preview::VeilPreview;
use crate::ui::widgets::{self, plural, row_sep, row_well, tint, TEXT_X};
use crate::ui::window::{self, Ev, Spec, UiWindow};
use crate::ui::{TickResult, UiAction, UiState};
use crate::i18n::tr;
use crate::win::{self, Hwnd};

#[path = "settings_devices.rs"]
mod devpage;
#[path = "settings_mic.rs"]
mod micpage;
#[path = "settings_taskbar.rs"]
mod tbpage;
#[path = "settings_agents.rs"]
mod agentpage;
#[path = "settings_sensors.rs"]
mod senspage;

const M: f32 = 30.0; // shadow margin
const CW: f32 = 440.0;
const RAD: f32 = 26.0;
const HEADER: f32 = 60.0;
const ROW: f32 = 60.0;
const PAD: f32 = 20.0;

/// (config name, label, the veil's palette).
const PALETTES: [(&str, &str, Palette); 3] = [
    ("graphite", "Графит", Palette::GRAPHITE),
    ("mist", "Туман", Palette::MIST),
    ("lavender", "Лаванда", Palette::LAVENDER),
];

/// Veil picker: three live thumbnails of the mist.
const VEIL_GAP: f32 = 10.0;
const VEIL_H: f32 = 76.0;
const VEIL_RAD: f32 = 14.0;
/// Thumbnail + its label.
const VEIL_CELL_H: f32 = VEIL_H + 30.0;

/// (config `notch` value, label).
/// The languages, as the language row offers them: the language and its
/// short name on the switch.
const LANGS: [(crate::i18n::Lang, &str); 3] =
    [(crate::i18n::Lang::En, "EN"), (crate::i18n::Lang::Uk, "УКР"), (crate::i18n::Lang::Ru, "РУС")]; // no-i18n

/// "Язык": the globe, the language's own name, a three-way switch, a pin.
fn lang_row(cv: &Canvas, ix: &mut Interact<Hit>, r: R, state: &UiState, vp: R, live: bool) {
    if live {
        ix.hit(r.intersect(&vp), Hit::LangRow);
    }
    widgets::glyph_globe(cv, row_well(cv, r, tint::LANG));
    let now = LANGS.iter().position(|l| l.0 == crate::i18n::get()).unwrap_or(0);
    let sw = 156.0;
    let sr = R::new(r.right() - 16.0 - sw, r.cy() - 15.0, sw, 30.0);
    // The pin left of the switch, as on the other rows.
    let ph = Hit::PinBtn(Pin::Lang);
    let near = (ix.hover_v(Hit::LangRow) + ix.hover_v(ph)).min(1.0);
    let pr = pins::pin_button(cv, sr.x - 6.0, r.cy(), state.pins.contains(&Pin::Lang), ix.hover_v(ph), ix.press_v(ph), near);
    if live {
        ix.hit(pr.inset(-3.0, -3.0).intersect(&vp), ph);
    }
    let tx = r.x + TEXT_X;
    let tw = pr.x - 6.0 - tx;
    cv.text(tr("Язык"), R::new(tx, r.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
    cv.text(LANGS[now].0.name(), R::new(tx, r.y + 31.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
    cv.fill_rrect(sr, 9.0, rgba(1.0, 1.0, 1.0, 0.07));
    let third = sr.w / 3.0;
    cv.fill_rrect(R::new(sr.x + 2.0 + third * now as f32, sr.y + 2.0, third - 4.0, sr.h - 4.0), 7.0, rgba(1.0, 1.0, 1.0, 0.16));
    for (i, (_, short)) in LANGS.iter().enumerate() {
        let c = R::new(sr.x + third * i as f32, sr.y, third, sr.h);
        let h = Hit::Lang(i as u8);
        let on = i == now;
        let col = gfx::mix(theme::TEXT2, theme::TEXT, if on { 1.0 } else { ix.hover_v(h) * 0.4 });
        cv.text(short, c, 12.5, if on { Weight::Semibold } else { Weight::Regular }, col, Align::Center);
        if live {
            ix.hit(c.intersect(&vp), h);
        }
    }
}

const NOTCH_STYLES: [(&str, &str); 3] = [("eye", "Глазик"), ("compact", "Полоска"), ("off", "Выключена")];

fn notch_index(name: &str) -> usize {
    NOTCH_STYLES.iter().position(|n| n.0 == name).unwrap_or(0)
}

fn veil_tile_w() -> f32 {
    (CW - 2.0 * PAD - 2.0 * VEIL_GAP) / 3.0
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Hit {
    Card,
    Header,
    Close,
    Master,
    Seg(u8),
    Row(usize),
    AltTab,
    /// Performance mode switch.
    Perf,
    /// Notch style segment.
    NotchSeg(u8),
    /// "Sound from all sources" switch (demo features).
    Audio,
    /// "Install driver" button next to it.
    Driver,
    /// "Demo features" row: opens that page.
    Demo,
    /// Back from the "Demo features" page (or from the Teams how-to).
    Back,
    /// "Teams setup" row / "Show me how" button: opens the how-to page.
    Howto,
    /// "Remove VB-CABLE driver".
    Remove,
    /// "Hear Teams on" row: opens the output picker.
    Out,
    /// A row of the output picker (index into `out_choices`).
    OutPick(u8),
    /// "Several monitors" row: opens that page.
    Monitors,
    /// A monitor's veil switch (its row or its box on the map).
    MonVeil(u8),
    /// "Smooth cursor crossing" switch.
    Cursor,
    /// "Hold at the edge" switch.
    CursorEdge,
    /// "Start with Windows" switch.
    Autostart,
    /// Interface language row: its pin room / a language (`LANGS` index).
    LangRow,
    Lang(u8),
    /// "Align with rulers" row.
    AlignOpen,
    /// The "arrange in Windows" link under the map: opens Display settings.
    WinDisplay,
    /// "Primary monitor" choice.
    Primary(u8),
    /// The "make it primary?" dialog: go ahead / cancel.
    PrimaryYes,
    PrimaryNo,
    /// The little "pin to tray" button next to a switch.
    PinBtn(Pin),
    /// The editable preview of the tray menu (drag a row, ⊖ badge).
    Edit(EditHit),
    /// "+" on the tray page: pin this one.
    PinAdd(Pin),
    /// "Tray menu" row: opens the pins manager page.
    Tray,
    /// The pin sheet: pin / cancel.
    SheetOk,
    SheetCancel,
    /// The "Devices" page and its picker.
    Dev(devpage::DevHit),
    /// The "Microphone" page.
    Mic(micpage::MicHit),
    /// The "Таскбар" page and the pages over it.
    Tb(tbpage::TbHit),
    /// The "ИИ-агенты" page.
    Agents(agentpage::AgentHit),
    /// The "Датчики" page.
    Sens(senspage::SensHit),
}

struct Row {
    app: AppInfo,
    running: bool,
    icon: Option<ID2D1Bitmap1>,
    on: Anim,
    /// Fade-in when the row first appears.
    appear: Anim,
}

pub struct Settings {
    win: UiWindow,
    ix: Interact<Hit>,
    show: Anim,
    master: Anim,
    seg: Anim,
    alttab: Anim,
    perf: Anim,
    autostart: Anim,
    notch_seg: Anim,
    audio: Anim,
    /// 0 = main page, 1 = the inner page `sub` (slides in from the right).
    page: Anim,
    /// Which inner page: 1 = "Demo features", 2 = "Several monitors".
    sub: u8,
    /// Per-monitor veil switches (same order as `UiState::monitors`).
    mon_on: Vec<Anim>,
    cursor_sw: Anim,
    edge_sw: Anim,
    /// The "make it primary?" dialog: for which monitor (index), and 0..1.
    ask_primary: Option<usize>,
    ask: Anim,
    /// Scroll of the "Several monitors" page and its content height.
    sub_scroll: Anim,
    sub_content_h: f32,
    /// 0..1: the "Teams setup" how-to, sliding in over the demo page.
    howto: Anim,
    /// Clock for the pulsing highlight in the Teams mock-up.
    howto_t: f32,
    /// 0..1: the output picker, sliding in over the demo page.
    outs: Anim,
    /// Output choice and device list last painted (they change off-thread).
    shown_out: (String, crate::audio::Outputs),
    /// Teams' own icon (from its package), loaded off-thread.
    teams_icon: Option<ID2D1Bitmap1>,
    teams_rx: Option<mpsc::Receiver<Option<(Vec<u8>, u32, u32)>>>,
    /// Audio state last painted (it changes off-thread): status, cable,
    /// Teams past the cable, driver removal open.
    shown_audio: (Option<AudioStatus>, Option<bool>, bool, bool),
    scroll: Anim,
    bar: Anim,
    bar_until: Instant,
    rows: Vec<Row>,
    ch: f32,
    content_h: f32,
    closing: bool,
    dirty: bool,
    next_refresh: Instant,
    /// Background scan in flight.
    scan: Option<mpsc::Receiver<Vec<apps::Scanned>>>,
    /// First scan arrived (until then rows are only the chosen apps).
    populated: bool,
    /// Live veil thumbnails (None until the shader is compiled).
    veil: Option<VeilPreview>,
    veil_tried: bool,
    /// Each thumbnail's own clock: it runs only while hovered.
    veil_t: [f32; 3],
    /// 0..1 playback speed, eased so the mist starts and stops smoothly.
    veil_play: [Anim; 3],
    /// Notch previews: 0 = resting, 1 = opened (hovered), with the real
    /// notch's spring.
    notch_open: [Anim; 3],
    /// Where the notch previews were last painted (debug hover).
    notch_cells: [R; 3],
    /// Where the thumbnails were last painted (debug hover).
    veil_cells: [R; 3],
    /// Pins being edited (the sheet's draft, or the manager page's list).
    draft: Vec<Pin>,
    /// Each pin's slot in the editor, springing on reorder.
    pin_pos: HashMap<Pin, Anim>,
    /// Each pin's presence in the menu, 0..1: rows open and collapse with it
    /// (and the "can pin" list the other way round).
    pin_vis: HashMap<Pin, Anim>,
    /// Row being dragged: the pin, cursor offset from its top, cursor y.
    drag: Option<(Pin, f32, f32)>,
    /// The live editor's rows, as last painted.
    edit_layout: EditLayout,
    /// The pin sheet: for which switch, 0..1, and whether it adds it.
    sheet: Option<Pin>,
    sheet_t: Anim,
    sheet_new: bool,
    /// Actions found outside the event loop (paths of pinned apps).
    pending: Vec<UiAction>,
    /// The "Девайсы" page (sub page 4).
    dev: devpage::DevUi,
    /// The "Микрофон" page (sub page 5).
    mic: micpage::MicUi,
    /// The "Таскбар" page (sub page 6).
    tb: tbpage::TbUi,
    /// The "ИИ-агенты" page (sub page 7).
    agents: agentpage::AgentUi,
    /// The "Датчики" page (sub page 8).
    sens: senspage::SensUi,
    /// The card widens for that page (0 narrow … 1 wide) to `wide_w`.
    wide: Anim,
    wide_w: f32,
}

fn palette_index(name: &str) -> usize {
    PALETTES.iter().position(|p| p.0 == name).unwrap_or(1)
}

/// The card's height and the window's width (logical), and the window's
/// physical size, for a monitor's work area at `s`.
fn fit(wk: win::Rect, s: f32) -> (f32, f32, i32, i32) {
    let avail = wk.h as f32 / s - 2.0 * M - 24.0;
    let ch = avail.clamp(420.0, 700.0);
    // Wide enough for the "Девайсы" page; the card is drawn narrow in
    // the middle and only grows there (the rest is click-through).
    let wide_w = devpage::WIDE.min(wk.w as f32 / s - 2.0 * M - 24.0).max(CW);
    (ch, wide_w, ((wide_w + 2.0 * M) * s) as i32, ((ch + 2.0 * M) * s) as i32)
}

impl Settings {
    pub fn open(g: &Gfx, state: &UiState) -> Option<Self> {
        let (cx, cy) = window::cursor();
        let mon = window::monitor_at(cx, cy);
        let s = mon.scale;
        let wk = mon.work;
        let (ch, wide_w, w, h) = fit(wk, s);
        let rect = win::Rect { x: wk.x + (wk.w - w) / 2, y: wk.y + (wk.h - h) / 2, w, h };
        let win = UiWindow::new(
            g,
            &Spec {
                title: "aobs",
                rect,
                topmost: false,
                no_activate: false,
                app_window: true,
                exclude_from_capture: true,
            },
            s,
        )?;
        let mut st = Self {
            win,
            ix: Interact::default(),
            show: Anim::new(0.0, 0.30, 0.86),
            master: Anim::new(if state.enabled { 1.0 } else { 0.0 }, 0.34, 0.8),
            seg: Anim::new(palette_index(&state.palette) as f32, 0.38, 0.78),
            alttab: Anim::new(if state.alttab_no_grid { 1.0 } else { 0.0 }, 0.34, 0.8),
            perf: Anim::new(if state.performance { 1.0 } else { 0.0 }, 0.34, 0.8),
            autostart: Anim::new(if state.autostart { 1.0 } else { 0.0 }, 0.34, 0.8),
            notch_seg: Anim::new(notch_index(&state.notch) as f32, 0.38, 0.78),
            audio: Anim::new(if state.teams_audio { 1.0 } else { 0.0 }, 0.34, 0.8),
            page: Anim::new(0.0, 0.36, 0.9),
            sub: 1,
            mon_on: Vec::new(),
            cursor_sw: Anim::new(if state.cursor_physical { 1.0 } else { 0.0 }, 0.34, 0.8),
            edge_sw: Anim::new(if state.cursor_edge { 1.0 } else { 0.0 }, 0.34, 0.8),
            ask_primary: None,
            ask: Anim::new(0.0, 0.26, 0.9),
            sub_scroll: Anim::new(0.0, 0.3, 1.0),
            sub_content_h: 0.0,
            howto: Anim::new(0.0, 0.36, 0.9),
            howto_t: 0.0,
            outs: Anim::new(0.0, 0.36, 0.9),
            shown_out: (state.audio_out.clone(), state.outputs.clone()),
            teams_icon: None,
            teams_rx: Some(apps::teams_icon_async((32.0 * s).round() as u32)),
            shown_audio: audio_key(state),
            scroll: Anim::new(0.0, 0.3, 1.0),
            bar: Anim::new(0.0, 0.25, 1.0),
            bar_until: Instant::now(),
            rows: Vec::new(),
            ch,
            content_h: 0.0,
            closing: false,
            dirty: true,
            next_refresh: Instant::now() + Duration::from_secs(3),
            scan: None,
            populated: false,
            veil: None,
            veil_tried: false,
            veil_t: [3.0, 11.0, 19.0],
            veil_play: [Anim::new(0.0, 0.6, 1.0); 3],
            notch_open: [Anim::new(0.0, 0.44, 0.76); 3],
            notch_cells: [R::default(); 3],
            veil_cells: [R::default(); 3],
            draft: state.pins.clone(),
            pin_pos: HashMap::new(),
            pin_vis: HashMap::new(),
            drag: None,
            edit_layout: EditLayout::default(),
            sheet: None,
            sheet_t: Anim::new(0.0, 0.32, 0.9),
            sheet_new: false,
            pending: Vec::new(),
            dev: devpage::DevUi::new(state),
            mic: micpage::MicUi::new(state),
            tb: tbpage::TbUi::new(state),
            agents: agentpage::AgentUi::new(state),
            sens: senspage::SensUi::new(state),
            wide: Anim::new(0.0, 0.42, 0.9),
            wide_w,
        };
        st.place_pins(true);
        // The veil shader compiles once per process; off this thread, and
        // until then the picker shows flat thumbnails.
        if !crate::gpu::bytecode_ready() {
            let _ = std::thread::Builder::new().name("aobs-shader".into()).spawn(|| {
                crate::gpu::bytecode();
            });
        }
        st.load_veil(g);
        // Installed or removed by hand since aobs started?
        crate::audio::check_cable(String::new());
        crate::audio::refresh_outputs();
        st.rebuild(state);
        st.start_scan(state);
        st.show.set(1.0);
        st.paint(g, state);
        st.win.show(true);
        Some(st)
    }

    pub fn hwnd(&self) -> Hwnd {
        self.win.hwnd
    }

    /// Pick up Teams' icon once it's decoded (`wait`: block a little, debug).
    fn poll_teams_icon(&mut self, g: &Gfx, wait: bool) {
        let Some(rx) = &self.teams_rx else { return };
        let got = if wait {
            rx.recv_timeout(Duration::from_secs(2)).map_err(|_| mpsc::TryRecvError::Disconnected)
        } else {
            rx.try_recv()
        };
        match got {
            Ok(icon) => {
                self.teams_rx = None;
                self.teams_icon = icon.and_then(|(b, w, h)| g.bitmap_from_bgra(&b, w, h));
                self.dirty = true;
            }
            Err(mpsc::TryRecvError::Disconnected) => self.teams_rx = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    fn load_veil(&mut self, g: &Gfx) {
        if !self.veil_tried && crate::gpu::bytecode_ready() {
            self.veil_tried = true;
            self.veil = VeilPreview::new(g);
            self.dirty = true;
        }
    }

    pub fn focus(&mut self) {
        unsafe {
            let h = win::h(self.win.hwnd);
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetForegroundWindow(h);
        }
    }

    fn close(&mut self) {
        if !self.closing {
            self.closing = true;
            self.dev.set_capture(devpage::Capture::Off);
            self.tb.reset(); // the taskbar back to what the windows say
            self.show = Anim::new(self.show.v, 0.17, 1.0);
            self.show.set(0.0);
            self.win.set_click_through(true);
        }
    }

    /// Instant placeholder list (no disk access): the chosen apps.
    fn rebuild(&mut self, state: &UiState) {
        let mut rows: Vec<Row> = state
            .targets
            .iter()
            .map(|exe| {
                let path = state.paths.get(exe).cloned();
                Row::new(AppInfo { exe: exe.clone(), path, name: apps::pretty_exe(exe) }, true, true)
            })
            .collect();
        rows.sort_by_key(|r| r.app.name.to_lowercase());
        self.rows = rows;
        self.remember_names();
    }

    /// How apps are called, for pinned ones in the tray.
    fn remember_names(&self) {
        for r in &self.rows {
            pins::remember_name(&r.app.exe, &r.app.name);
        }
    }

    fn start_scan(&mut self, state: &UiState) {
        if self.scan.is_some() {
            return;
        }
        let chosen = state.targets.iter().map(|e| (e.clone(), state.paths.get(e).cloned())).collect();
        let px = (32.0 * self.win.scale).round() as u32;
        self.scan = Some(apps::scan_async(chosen, px));
    }

    /// Merge a finished scan. The first one sets the order (chosen first);
    /// later ones only update and append, so nothing jumps under the cursor.
    fn apply_scan(&mut self, g: &Gfx, found: Vec<apps::Scanned>, state: &UiState) {
        let bitmap = |icon: &Option<(Vec<u8>, u32, u32)>| {
            icon.as_ref().and_then(|(b, w, h)| g.bitmap_from_bgra(b, *w, *h))
        };
        if !self.populated {
            self.populated = true;
            let mut chosen: Vec<Row> = Vec::new();
            let mut rest: Vec<Row> = Vec::new();
            for s in &found {
                let on = state.targets.contains(&s.info.exe);
                let mut row = Row::new(s.info.clone(), s.running, on);
                row.icon = bitmap(&s.icon);
                // Rows already on screen keep their look; new ones fade in.
                if !self.rows.iter().any(|r| r.app.exe == s.info.exe) {
                    row.appear = Anim::new(0.0, 0.32, 1.0);
                    row.appear.set(1.0);
                }
                if on { chosen.push(row) } else { rest.push(row) }
            }
            chosen.sort_by_key(|r| r.app.name.to_lowercase());
            rest.sort_by_key(|r| r.app.name.to_lowercase());
            chosen.extend(rest);
            self.rows = chosen;
        } else {
            for r in &mut self.rows {
                r.running = found.iter().any(|s| s.running && s.info.exe == r.app.exe);
            }
            for s in &found {
                match self.rows.iter_mut().find(|r| r.app.exe == s.info.exe) {
                    Some(r) => {
                        if r.icon.is_none() {
                            r.icon = bitmap(&s.icon);
                        }
                    }
                    None if s.running => {
                        let mut row = Row::new(s.info.clone(), true, state.targets.contains(&s.info.exe));
                        row.icon = bitmap(&s.icon);
                        row.appear = Anim::new(0.0, 0.32, 1.0);
                        row.appear.set(1.0);
                        self.rows.push(row);
                    }
                    None => {}
                }
            }
        }
        self.remember_names();
        // Pinned apps whose exe isn't remembered: their icons in the tray.
        for p in &state.pins {
            if let Pin::App(sym) = p {
                let exe = sym.get();
                if !state.paths.contains_key(&exe) {
                    if let Some(path) = self.rows.iter().find(|r| r.app.exe == exe).and_then(|r| r.app.path.clone()) {
                        self.pending.push(UiAction::RememberPath { exe, path });
                    }
                }
            }
        }
        self.dirty = true;
    }

    /// Point every pin's slot at its place in `draft` (`snap`: jump there).
    fn place_pins(&mut self, snap: bool) {
        for (i, p) in self.draft.iter().enumerate() {
            let a = self.pin_pos.entry(*p).or_insert(Anim::new(i as f32, 0.3, 0.86));
            if snap {
                *a = Anim::new(i as f32, 0.3, 0.86);
            } else {
                a.set(i as f32);
            }
            // New ones open from nothing.
            self.pin_vis.entry(*p).or_insert(Anim::new(if snap { 1.0 } else { 0.0 }, PIN_VIS.0, PIN_VIS.1));
        }
        for (p, a) in self.pin_vis.iter_mut() {
            let on = if self.draft.contains(p) { 1.0 } else { 0.0 };
            if snap {
                *a = Anim::new(on, PIN_VIS.0, PIN_VIS.1);
            } else {
                a.set(on);
            }
        }
    }

    /// The editor is the sheet's (changes wait for "pin") or the manager
    /// page's (changes apply at once).
    fn sheet_open(&self) -> bool {
        self.sheet.is_some() && self.sheet_t.to > 0.5
    }

    /// The pin sheet for `p`: the tray menu as it would be with it.
    fn open_sheet(&mut self, p: Pin, state: &UiState) {
        self.draft = state.pins.clone();
        self.sheet_new = !self.draft.contains(&p);
        if self.sheet_new {
            self.draft.push(p);
        }
        self.place_pins(true);
        if self.sheet_new {
            // The new row opens in the sheet as it comes up.
            let mut a = Anim::new(0.0, PIN_VIS.0, PIN_VIS.1);
            a.set(1.0);
            self.pin_vis.insert(p, a);
        }
        self.sheet = Some(p);
        self.sheet_t.set(1.0);
        self.drag = None;
        self.ix.on_leave();
    }

    /// The draft changed in the editor.
    fn edited(&mut self, r: &mut TickResult) {
        self.place_pins(false);
        if !self.sheet_open() {
            r.actions.push(pins::save_action(&self.draft));
        }
        self.dirty = true;
    }

    /// Under the header, its edges on whole pixels: at 125% a half-pixel
    /// edge let the main page show through the sub page in a thin line.
    fn viewport(&self) -> R {
        let c = self.card();
        let s = self.win.scale.max(0.5);
        let top = ((M + HEADER) * s).ceil() / s;
        let bottom = ((M + self.ch) * s).floor() / s;
        R::new(c.x, top, c.w, bottom - top)
    }

    fn max_scroll(&self) -> f32 {
        (self.content_h - self.viewport().h).max(0.0)
    }

    pub fn tick(&mut self, g: &Gfx, dt: f32, state: &UiState) -> TickResult {
        let mut r = TickResult::default();
        r.actions.append(&mut self.pending);
        for ev in self.win.events() {
            if self.closing {
                continue;
            }
            match ev {
                Ev::Move(x, y) if self.mic.drag.is_some() => {
                    self.ix.on_move(x, y);
                    if let Some(a) = self.mic.drag_to(x) {
                        r.actions.push(a);
                    }
                    self.dirty = true;
                }
                Ev::Move(x, y) if self.tb.drag.is_some() => {
                    self.ix.on_move(x, y);
                    if let Some(a) = self.tb.drag_to(x, y) {
                        r.actions.push(a);
                    }
                    self.dirty = true;
                }
                Ev::Move(x, y) if self.drag.is_none() => self.ix.on_move(x, y),
                Ev::Leave => self.ix.on_leave(),
                Ev::Move(x, y) => {
                    self.ix.on_move(x, y);
                    // Reorder live: the row under the cursor makes way.
                    let (p, grab, _) = self.drag.unwrap();
                    self.drag = Some((p, grab, y));
                    let n = self.draft.len();
                    let l = self.edit_layout;
                    if n > 0 && l.row > 0.0 {
                        let slot = ((y - grab - l.top) / l.row).round().clamp(0.0, (n - 1) as f32) as usize;
                        if let Some(at) = self.draft.iter().position(|q| *q == p) {
                            if at != slot {
                                self.draft.remove(at);
                                self.draft.insert(slot, p);
                                self.place_pins(false);
                            }
                        }
                    }
                    self.dirty = true;
                }
                Ev::Down(x, y) => match self.ix.on_down(x, y) {
                    Some(Hit::Header) => {
                        self.ix.on_leave();
                        self.win.begin_drag();
                        self.win.refresh_rect();
                    }
                    Some(Hit::Mic(h)) => {
                        if let Some(a) = self.mic.start_drag(h, x, state) {
                            r.actions.push(a);
                            self.dirty = true;
                        }
                    }
                    Some(Hit::Tb(h)) => {
                        if let Some(a) = self.tb.start_drag(h, x, y, state) {
                            r.actions.push(a);
                            self.dirty = true;
                        }
                    }
                    Some(Hit::Edit(EditHit::Row(p))) => {
                        let l = self.edit_layout;
                        let top = l.top + l.row * self.pin_pos.get(&p).map_or(0.0, |a| a.v);
                        self.drag = Some((p, y - top, y));
                        self.dirty = true;
                    }
                    _ => {}
                },
                Ev::Up(x, y) if self.mic.drag.is_some() => {
                    self.ix.on_up(x, y);
                    if let Some(a) = self.mic.end_drag() {
                        r.actions.push(a);
                    }
                    self.dirty = true;
                }
                Ev::Up(x, y) if self.tb.drag.is_some() => {
                    self.ix.on_up(x, y);
                    if let Some(a) = self.tb.end_drag() {
                        r.actions.push(a);
                    }
                    self.dirty = true;
                }
                Ev::Up(x, y) if self.drag.is_some() => {
                    let (p, grab, my) = self.drag.take().unwrap();
                    self.ix.on_up(x, y);
                    // Settle from where it was let go.
                    let l = self.edit_layout;
                    let n = self.draft.len().max(1);
                    let from = if l.row > 0.0 { ((my - grab - l.top) / l.row).clamp(0.0, (n - 1) as f32) } else { 0.0 };
                    let to = self.draft.iter().position(|q| *q == p).unwrap_or(0) as f32;
                    let mut a = Anim::new(from, 0.3, 0.86);
                    a.set(to);
                    self.pin_pos.insert(p, a);
                    if !self.sheet_open() && self.draft != state.pins {
                        r.actions.push(pins::save_action(&self.draft));
                    }
                    self.dirty = true;
                }
                Ev::Up(x, y) => match self.ix.on_up(x, y) {
                    Some(Hit::PinBtn(p)) => {
                        // A pinned app's icon in the tray needs its exe.
                        if let Pin::App(sym) = p {
                            let exe = sym.get();
                            if let Some(path) = self.rows.iter().find(|r| r.app.exe == exe).and_then(|r| r.app.path.clone()) {
                                r.actions.push(UiAction::RememberPath { exe, path });
                            }
                        }
                        self.open_sheet(p, state);
                    }
                    Some(Hit::Edit(EditHit::Remove(p))) => {
                        self.draft.retain(|q| *q != p);
                        self.edited(&mut r);
                    }
                    Some(Hit::PinAdd(p)) => {
                        if !self.draft.contains(&p) {
                            self.draft.push(p);
                            // Opens in its slot at the end of the list.
                            self.pin_pos.insert(p, Anim::new((self.draft.len() - 1) as f32, 0.3, 0.86));
                        }
                        self.edited(&mut r);
                    }
                    Some(Hit::SheetOk) => {
                        if self.draft != state.pins {
                            r.actions.push(pins::save_action(&self.draft));
                        }
                        self.sheet_t.set(0.0);
                        self.ix.on_leave();
                    }
                    Some(Hit::SheetCancel) => {
                        self.sheet_t.set(0.0);
                        self.ix.on_leave();
                    }
                    Some(Hit::Dev(devpage::DevHit::Open)) => {
                        self.sub = 4;
                        self.sub_scroll = Anim::new(0.0, 0.3, 1.0);
                        self.page.set(1.0);
                        self.ix.on_leave();
                    }
                    // "Значок и название": the profile's menu, by the row.
                    Some(Hit::Dev(devpage::DevHit::Icon)) => {
                        r.actions.extend(self.dev.open_menu(state.profile_now, (x - 120.0, y), state));
                        self.dirty = true;
                    }
                    Some(Hit::Dev(h)) => {
                        if matches!(h, devpage::DevHit::Nav(_)) {
                            self.sub_scroll = Anim::new(0.0, 0.3, 1.0);
                        }
                        if let Some(a) = self.dev.on_click(h, state, &self.rows) {
                            r.actions.push(a);
                        }
                        // "Запустить программу…": which one.
                        if let Some(from) = self.dev.ask_file.take() {
                            if let Some(path) = crate::actions::pick_file(win::h(self.win.hwnd)) {
                                r.actions.extend(self.dev.file_chosen(from, path, state));
                            }
                        }
                        if let Some(id) = self.dev.preview.take() {
                            r.actions.push(UiAction::PreviewIndicate(id));
                        }
                        // Apps to bind: keep the list fresh while it's open.
                        if matches!(self.dev.pick, Some(devpage::Pick::Apps | devpage::Pick::Run(_))) {
                            self.start_scan(state);
                        }
                        self.dirty = true;
                    }
                    Some(Hit::Mic(micpage::MicHit::Open)) => {
                        self.sub = 5;
                        self.sub_scroll = Anim::new(0.0, 0.3, 1.0);
                        self.page.set(1.0);
                        self.ix.on_leave();
                        crate::micfx::refresh(state.mic.device.clone());
                    }
                    Some(Hit::Mic(h)) => {
                        r.actions.extend(self.mic.on_click(h, state));
                        self.dirty = true;
                    }
                    Some(Hit::Tb(tbpage::TbHit::Open)) => {
                        self.sub = 6;
                        self.sub_scroll = Anim::new(0.0, 0.3, 1.0);
                        self.tb.stack.clear();
                        self.page.set(1.0);
                        self.ix.on_leave();
                    }
                    Some(Hit::Tb(h)) => {
                        let before = self.tb.top();
                        r.actions.extend(self.tb.on_click(h, state, &self.rows));
                        if self.tb.top() != before {
                            self.ix.on_leave();
                            if matches!(self.tb.top(), Some(tbpage::TbView::Pick(_) | tbpage::TbView::Ignore)) {
                                self.start_scan(state);
                            }
                        }
                        self.dirty = true;
                    }
                    Some(Hit::Agents(agentpage::AgentHit::Open)) => {
                        self.sub = 7;
                        self.sub_scroll = Anim::new(0.0, 0.3, 1.0);
                        self.page.set(1.0);
                        self.ix.on_leave();
                    }
                    Some(Hit::Agents(h)) => {
                        r.actions.extend(self.agents.on_click(h, state));
                        self.dirty = true;
                    }
                    Some(Hit::Sens(senspage::SensHit::Open)) => {
                        self.sub = 8;
                        self.sub_scroll = Anim::new(0.0, 0.3, 1.0);
                        self.page.set(1.0);
                        self.ix.on_leave();
                        crate::sysstats::touch();
                    }
                    Some(Hit::Sens(h)) => {
                        r.actions.extend(self.sens.on_click(h, state));
                        self.dirty = true;
                    }
                    Some(Hit::Tray) => {
                        self.sub = 3;
                        self.sub_scroll = Anim::new(0.0, 0.3, 1.0);
                        self.page.set(1.0);
                        self.ix.on_leave();
                    }
                    Some(Hit::Close) => self.close(),
                    Some(Hit::Master) => {
                        r.actions.push(UiAction::SetEnabled(!state.enabled));
                        self.master.set_bool(!state.enabled);
                    }
                    Some(Hit::Seg(i)) => {
                        let name = PALETTES[i as usize].0;
                        self.seg.set(i as f32);
                        if name != state.palette {
                            r.actions.push(UiAction::SetPalette(name.to_string()));
                        }
                    }
                    Some(Hit::NotchSeg(i)) => {
                        let name = NOTCH_STYLES[i as usize].0;
                        self.notch_seg.set(i as f32);
                        if name != state.notch {
                            r.actions.push(UiAction::SetNotch(name.to_string()));
                        }
                    }
                    Some(Hit::Perf) => {
                        r.actions.push(UiAction::SetPerformance(!state.performance));
                        self.perf.set_bool(!state.performance);
                        self.dirty = true;
                    }
                    Some(Hit::Lang(i)) => {
                        let code = LANGS[i as usize].0.code();
                        if code != crate::i18n::get().code() {
                            r.actions.push(UiAction::SetLang(code.to_string()));
                        }
                    }
                    Some(Hit::Autostart) => {
                        r.actions.push(UiAction::SetAutostart(!state.autostart));
                        self.autostart.set_bool(!state.autostart);
                    }
                    Some(Hit::AltTab) => {
                        r.actions.push(UiAction::SetAltTabNoGrid(!state.alttab_no_grid));
                        self.alttab.set_bool(!state.alttab_no_grid);
                    }
                    Some(Hit::Audio) if state.cable == Some(true) => {
                        r.actions.push(UiAction::SetTeamsAudio(!state.teams_audio));
                        self.audio.set_bool(!state.teams_audio);
                    }
                    Some(Hit::Demo) => {
                        self.sub = 1;
                        self.page.set(1.0);
                        self.ix.on_leave();
                    }
                    Some(Hit::Monitors) => {
                        self.sub = 2;
                        self.sub_scroll = Anim::new(0.0, 0.3, 1.0);
                        self.page.set(1.0);
                        self.ix.on_leave();
                    }
                    Some(Hit::Cursor) if state.monitors.len() >= 2 => {
                        r.actions.push(UiAction::SetCursorPhysical(!state.cursor_physical));
                        self.cursor_sw.set_bool(!state.cursor_physical);
                    }
                    Some(Hit::CursorEdge) if state.monitors.len() >= 2 => {
                        r.actions.push(UiAction::SetCursorEdge(!state.cursor_edge));
                        self.edge_sw.set_bool(!state.cursor_edge);
                    }
                    Some(Hit::AlignOpen) if state.monitors.len() >= 2 => {
                        r.actions.push(UiAction::StartAlign);
                    }
                    Some(Hit::WinDisplay) => open_display_settings(),
                    Some(Hit::Primary(i)) => {
                        // Ask first: Windows rearranges the whole desktop.
                        if state.monitors.get(i as usize).is_some_and(|m| !m.primary) {
                            self.ask_primary = Some(i as usize);
                            self.ask.set(1.0);
                            self.ix.on_leave();
                        }
                    }
                    Some(Hit::PrimaryYes) => {
                        if let Some(m) = self.ask_primary.and_then(|i| state.monitors.get(i)) {
                            r.actions.push(UiAction::SetPrimary(m.id.clone()));
                        }
                        self.ask.set(0.0);
                        self.ix.on_leave();
                    }
                    Some(Hit::PrimaryNo) => {
                        self.ask.set(0.0);
                        self.ix.on_leave();
                    }
                    Some(Hit::MonVeil(i)) => {
                        if let Some(m) = state.monitors.get(i as usize) {
                            r.actions.push(UiAction::SetMonitorVeil { id: m.id.clone(), on: !m.veiled });
                            if let Some(a) = self.mon_on.get_mut(i as usize) {
                                a.set_bool(!m.veiled);
                            }
                        }
                    }
                    Some(Hit::Back) => {
                        if self.dev.pick_live() {
                            self.dev.back_pick();
                        } else if self.outs.to > 0.5 {
                            self.outs.set(0.0);
                        } else if self.howto.to > 0.5 {
                            self.howto.set(0.0);
                        } else if self.sub == 6 && self.tb.top_live() {
                            self.tb.pop();
                        } else {
                            self.page.set(0.0);
                            self.tb.reset();
                            self.dev.set_capture(devpage::Capture::Off);
                        }
                        self.ix.on_leave();
                    }
                    Some(Hit::Howto) => {
                        self.howto.set(1.0);
                        self.ix.on_leave();
                    }
                    Some(Hit::Out) => {
                        crate::audio::refresh_outputs();
                        self.outs.set(1.0);
                        self.ix.on_leave();
                    }
                    Some(Hit::OutPick(i)) => {
                        if let Some((id, name, _)) = out_choices(state).into_iter().nth(i as usize) {
                            if id != state.audio_out {
                                r.actions.push(UiAction::SetAudioOut { id, name });
                            }
                            self.dirty = true;
                        }
                    }
                    Some(Hit::Driver) if state.audio != Some(AudioStatus::Installing) => {
                        r.actions.push(UiAction::InstallAudioDriver);
                        self.dirty = true;
                    }
                    Some(Hit::Remove) if !state.removing => {
                        r.actions.push(UiAction::RemoveAudioDriver);
                        self.dirty = true;
                    }
                    Some(Hit::Row(i)) => {
                        if let Some(row) = self.rows.get_mut(i) {
                            let on = !state.targets.contains(&row.app.exe);
                            row.on.set_bool(on);
                            r.actions.push(UiAction::SetTarget {
                                exe: row.app.exe.clone(),
                                path: row.app.path.clone(),
                                on,
                            });
                        }
                    }
                    _ => {}
                },
                Ev::Wheel(_) if self.sheet_open() || self.dev.menu_live() || self.dev.alert_live() => {}
                // Right click on a profile: its menu (name, look, key).
                Ev::RDown(x, y) if self.page.to > 0.5 && self.sub == 4 && !self.sheet_open() => {
                    match self.ix.at((x, y)) {
                        Some(Hit::Dev(devpage::DevHit::Profile(i))) if !self.dev.pick_live() || self.dev.menu_live() => {
                            r.actions.extend(self.dev.open_menu(i as usize, (x, y), state));
                        }
                        _ if self.dev.menu_live() => r.actions.extend(self.dev.close_menu(state)),
                        _ => {}
                    }
                    self.dirty = true;
                }
                // A side / middle mouse button for the profile's key.
                Ev::MouseKey(vk) if matches!(self.dev.capture, devpage::Capture::ProfileKey(_)) => {
                    self.dev.on_key(vk, None, state, &mut r.actions);
                    self.dirty = true;
                }
                Ev::Wheel(d) if self.page.to > 0.5 && self.sub == 4 && self.dev.pick_live() => {
                    let h = self.viewport().h;
                    self.dev.scroll_pick(d, h);
                    if let Some(m) = self.ix.mouse {
                        self.ix.on_move(m.0, m.1);
                    }
                }
                Ev::Wheel(d) if self.page.to > 0.5 && self.sub == 6 && self.tb.top_live() => {
                    let h = self.viewport().h;
                    self.tb.scroll_top(d, h);
                    if let Some(m) = self.ix.mouse {
                        self.ix.on_move(m.0, m.1);
                    }
                }
                Ev::Wheel(d) if self.page.to > 0.5 && (2..=7).contains(&self.sub) => {
                    let max = (self.sub_content_h - self.viewport().h).max(0.0);
                    let to = (self.sub_scroll.to - d * 90.0).clamp(0.0, max);
                    self.sub_scroll.set(to);
                    if let Some(m) = self.ix.mouse {
                        self.ix.on_move(m.0, m.1);
                    }
                }
                Ev::Wheel(_) if self.page.to > 0.5 => {}
                Ev::Wheel(d) => {
                    let to = (self.scroll.to - d * 90.0).clamp(0.0, self.max_scroll());
                    self.scroll.set(to);
                    self.bar.set(1.0);
                    self.bar_until = Instant::now() + Duration::from_millis(900);
                    // Hover follows the content moving under the cursor.
                    if let Some(m) = self.ix.mouse {
                        self.ix.on_move(m.0, m.1);
                    }
                }
                // Gone to another window while reading a key: the hook would
                // stay off for every key meanwhile.
                Ev::Deactivated if matches!(self.dev.capture, devpage::Capture::ProfileKey(_) | devpage::Capture::From | devpage::Capture::To(_) | devpage::Capture::Combo(_)) => {
                    self.dev.set_capture(devpage::Capture::Off);
                    self.dirty = true;
                }
                // A key being read for a remap (Esc cancels it).
                Ev::Key(vk) if self.dev.capture != devpage::Capture::Off => {
                    self.dev.on_key(vk, None, state, &mut r.actions);
                    self.dirty = true;
                }
                // The same, taken by the hook before Windows could act on it.
                Ev::HookKey(vk, mods) if self.dev.capture != devpage::Capture::Off => {
                    self.dev.on_key(vk, Some(mods), state, &mut r.actions);
                    self.dirty = true;
                }
                // Typing a site / text for a key; recording a macro.
                Ev::Char(c) if matches!(self.dev.capture, devpage::Capture::Text(..)) => {
                    self.dev.text_char(c);
                    self.dirty = true;
                }
                Ev::KeyUp(vk) if matches!(self.dev.capture, devpage::Capture::Macro(_)) => {
                    self.dev.rec_key(vk, true);
                    self.dirty = true;
                }
                // The bell's card: the level typed, Enter saves.
                Ev::Key(vk) if self.dev.alert_live() => {
                    self.dev.alert_key(vk, state, &mut r.actions);
                    self.dirty = true;
                }
                Ev::Char(c) if self.dev.alert_live() => {
                    self.dev.alert_char(c);
                    self.dirty = true;
                }
                // Typing the profile's name in its menu.
                Ev::Key(vk) if self.dev.menu_live() => {
                    self.dev.menu_key(vk, state, &mut r.actions);
                    self.dirty = true;
                }
                Ev::Char(c) if self.dev.menu_live() && self.dev.capture == devpage::Capture::Off => {
                    self.dev.menu_char(c);
                    self.dirty = true;
                }
                Ev::Close if self.dev.menu_live() => {
                    r.actions.extend(self.dev.close_menu(state));
                    self.close();
                }
                // Esc closes the dialog first, then inner pages.
                Ev::Key(0x1B) if self.sheet_open() => self.sheet_t.set(0.0),
                Ev::Key(0x1B) if self.dev.pick_live() => self.dev.back_pick(),
                Ev::Key(0x1B) if self.ask.to > 0.5 => self.ask.set(0.0),
                Ev::Key(0x1B) if self.outs.to > 0.5 => self.outs.set(0.0),
                Ev::Key(0x1B) if self.howto.to > 0.5 => self.howto.set(0.0),
                Ev::Key(0x1B) if self.page.to > 0.5 && self.sub == 6 && self.tb.top_live() => self.tb.pop(),
                Ev::Key(0x1B) if self.page.to > 0.5 => {
                    self.page.set(0.0);
                    self.tb.reset();
                    self.dev.set_capture(devpage::Capture::Off);
                }
                Ev::Key(0x1B) | Ev::Close => self.close(),
                Ev::Dpi(s) => self.rescale(g, s),
                _ => {}
            }
        }
        if !self.closing {
            // Where the window really is: Windows moves it on its own when the
            // desktop is rearranged (a new primary monitor shifts every
            // coordinate). A stale position made the window click-through
            // right under the cursor.
            self.win.refresh_rect();
            let inside = self.card().contains(self.win.cursor_local());
            self.win.set_click_through(!inside);
            let hand = matches!(self.ix.hover, Some(Hit::Close | Hit::Master | Hit::Seg(_) | Hit::NotchSeg(_) | Hit::Row(_) | Hit::AltTab | Hit::Perf | Hit::Autostart | Hit::Lang(_) | Hit::Driver | Hit::Demo | Hit::Monitors | Hit::MonVeil(_) | Hit::WinDisplay | Hit::Primary(_) | Hit::PrimaryYes | Hit::PrimaryNo | Hit::Back | Hit::Howto | Hit::Out | Hit::OutPick(_) | Hit::PinBtn(_) | Hit::Edit(_) | Hit::PinAdd(_) | Hit::Tray | Hit::SheetOk | Hit::SheetCancel | Hit::Dev(_) | Hit::Mic(_) | Hit::Tb(_) | Hit::Agents(_) | Hit::Sens(_)))
                || (self.ix.hover == Some(Hit::Audio) && state.cable == Some(true))
                || (matches!(self.ix.hover, Some(Hit::Cursor | Hit::CursorEdge | Hit::AlignOpen)) && state.monitors.len() >= 2)
                || (self.ix.hover == Some(Hit::Remove) && !state.removing);
            self.win.set_hand_cursor(hand);
            if Instant::now() >= self.next_refresh {
                self.start_scan(state);
                // Headsets come and go: keep the picker current.
                if self.page.to > 0.5 && self.sub == 1 {
                    crate::audio::refresh_outputs();
                }
                self.next_refresh = Instant::now() + Duration::from_secs(3);
            }
        }
        if Instant::now() >= self.bar_until {
            self.bar.set(0.0);
        }

        // Follow the real state.
        if !self.ix.is_pressed(Hit::Master) {
            self.master.set_bool(state.enabled);
        }
        if !matches!(self.ix.press, Some(Hit::NotchSeg(_))) {
            self.notch_seg.set(notch_index(&state.notch) as f32);
        }
        if !self.ix.is_pressed(Hit::AltTab) {
            self.alttab.set_bool(state.alttab_no_grid);
        }
        if !self.ix.is_pressed(Hit::Perf) {
            self.perf.set_bool(state.performance);
        }
        if !self.ix.is_pressed(Hit::Audio) {
            self.audio.set_bool(state.teams_audio);
        }
        if !self.ix.is_pressed(Hit::Autostart) {
            self.autostart.set_bool(state.autostart);
        }
        // Monitors come and go; switches follow the real state.
        if self.mon_on.len() != state.monitors.len() {
            self.mon_on = state.monitors.iter().map(|m| Anim::new(if m.veiled { 1.0 } else { 0.0 }, 0.34, 0.8)).collect();
            self.dirty = true;
        }
        if !self.ix.is_pressed(Hit::Cursor) {
            self.cursor_sw.set_bool(state.cursor_physical);
        }
        if !self.ix.is_pressed(Hit::CursorEdge) {
            self.edge_sw.set_bool(state.cursor_edge);
        }
        for (i, (a, m)) in self.mon_on.iter_mut().zip(&state.monitors).enumerate() {
            if !self.ix.is_pressed(Hit::MonVeil(i as u8)) {
                a.set_bool(m.veiled);
            }
        }
        if state.audio_out != self.shown_out.0 || state.outputs != self.shown_out.1 {
            self.shown_out = (state.audio_out.clone(), state.outputs.clone());
            self.dirty = true;
        }
        if audio_key(state) != self.shown_audio {
            self.shown_audio = audio_key(state);
            self.dirty = true;
        }
        if !matches!(self.ix.press, Some(Hit::Seg(_))) {
            self.seg.set(palette_index(&state.palette) as f32);
        }
        // The pins as saved, unless they're being edited in the sheet.
        if self.sheet.is_some() && self.sheet_t.to < 0.5 && self.sheet_t.v < 0.02 {
            self.sheet = None;
        }
        if self.sheet.is_none() && self.drag.is_none() && self.draft != state.pins {
            let had = std::mem::replace(&mut self.draft, state.pins.clone());
            for (i, p) in state.pins.iter().enumerate() {
                if !had.contains(p) {
                    self.pin_pos.insert(*p, Anim::new(i as f32, 0.3, 0.86));
                }
            }
            self.place_pins(false);
            self.dirty = true;
        }
        if let Some(rx) = &self.scan {
            match rx.try_recv() {
                Ok(found) => {
                    self.scan = None;
                    self.apply_scan(g, found, state);
                }
                Err(mpsc::TryRecvError::Disconnected) => self.scan = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        self.poll_teams_icon(g, false);
        self.load_veil(g);
        let mut moving = false;
        for (i, a) in self.notch_open.iter_mut().enumerate() {
            a.set_bool(!self.closing && self.ix.hover == Some(Hit::NotchSeg(i as u8)));
            moving |= a.step(dt);
        }
        for i in 0..PALETTES.len() {
            let p = &mut self.veil_play[i];
            // Performance mode: the thumbnails stay still.
            p.set_bool(!self.closing && !state.performance && self.ix.hover == Some(Hit::Seg(i as u8)));
            moving |= p.step(dt);
            let speed = p.v.max(0.0);
            if speed > 0.001 && self.veil.is_some() {
                self.veil_t[i] += dt * speed;
                moving = true;
            }
        }
        for row in &mut self.rows {
            row.on.set_bool(state.targets.contains(&row.app.exe));
            moving |= row.on.step(dt);
            moving |= row.appear.step(dt);
        }
        moving |= self.show.step(dt);
        moving |= self.master.step(dt);
        moving |= self.seg.step(dt);
        moving |= self.alttab.step(dt);
        moving |= self.perf.step(dt);
        moving |= self.autostart.step(dt);
        moving |= self.notch_seg.step(dt);
        moving |= self.audio.step(dt);
        moving |= self.page.step(dt);
        for a in &mut self.mon_on {
            moving |= a.step(dt);
        }
        moving |= self.cursor_sw.step(dt);
        moving |= self.edge_sw.step(dt);
        moving |= self.ask.step(dt);
        moving |= self.sheet_t.step(dt);
        for a in self.pin_pos.values_mut() {
            moving |= a.step(dt);
        }
        for a in self.pin_vis.values_mut() {
            moving |= a.step(dt);
        }
        moving |= self.sub_scroll.step(dt);
        moving |= self.mic.step(dt, state, &self.ix);
        moving |= self.agents.step(dt, state, &self.ix);
        moving |= self.sens.step(dt, state, &self.ix);
        // The sensors page shows live numbers: keep them coming.
        if self.sub == 8 && self.page.v > 0.01 && !self.closing {
            crate::sysstats::touch();
            // The cleaning's progress shows there too.
            let v = crate::sysstats::version().wrapping_add(crate::memclean::version() << 40);
            if v != self.sens.seen {
                self.sens.seen = v;
                self.dirty = true;
            }
        }
        let tb_open = self.page.to > 0.5 && self.sub == 6 && !self.closing;
        moving |= self.tb.step(dt, state, &self.ix, tb_open);
        r.actions.append(&mut self.tb.out);
        moving |= self.howto.step(dt);
        moving |= self.outs.step(dt);
        self.wide.set_bool(self.sub == 4 && self.page.to > 0.5);
        moving |= self.wide.step(dt);
        let shown = self.sub == 4 && self.page.v > 0.01 && !self.closing;
        moving |= self.dev.step(dt, state, &self.ix, shown);
        if let Some(a) = self.dev.take_headset(state) {
            r.actions.push(a);
            self.dirty = true;
        }
        if let Some(a) = self.dev.take_knob(state) {
            r.actions.push(a);
            self.dirty = true;
        }
        // The highlight in the Teams mock-up breathes while it's on screen.
        if self.howto.v > 0.01 && !self.closing {
            self.howto_t += dt;
            moving = true;
        }
        moving |= self.scroll.step(dt);
        moving |= self.bar.step(dt);
        moving |= self.ix.step(dt);
        if moving || self.dirty {
            self.paint(g, state);
            self.dirty = false;
        }
        r.animating = moving || self.bar.v > 0.0;
        r.done = self.closing && self.show.v <= 0.02;
        if r.done {
            self.win.hide();
        }
        r
    }

    fn card(&self) -> R {
        let w = lerp(CW, self.wide_w, self.wide.v);
        R::new(M + (self.wide_w - w) * 0.5, M, w, self.ch)
    }

    /// Onto a monitor with another scale: the window is sized anew for it
    /// (keeping the same pixels drew the card at the new scale, cut off at
    /// the bottom), the grabbed spot staying under the cursor.
    pub fn rescale(&mut self, g: &Gfx, s: f32) {
        self.win.refresh_rect();
        let rc = self.win.rect;
        let mon = window::monitor_at(rc.x + rc.w / 2, rc.y + rc.h / 2);
        let (ch, wide_w, w, h) = fit(mon.work, s);
        let (cx, cy) = window::cursor();
        let held = cx >= rc.x && cx < rc.x + rc.w && cy >= rc.y && cy < rc.y + rc.h;
        let (ax, ay) = if held { (cx, cy) } else { (rc.x + rc.w / 2, rc.y + rc.h / 2) };
        let x = ax - ((ax - rc.x) as f32 * w as f32 / rc.w.max(1) as f32) as i32;
        let y = ay - ((ay - rc.y) as f32 * h as f32 / rc.h.max(1) as f32) as i32;
        self.ch = ch;
        self.wide_w = wide_w;
        self.win.place(g, win::Rect { x, y, w, h }, s);
        self.dirty = true;
    }

    /// Debug (`--render-settings`): jump to a page without animation.
    pub fn debug_page(&mut self, demo: bool) {
        self.sub = 1;
        self.page = Anim::new(if demo { 1.0 } else { 0.0 }, 0.36, 0.9);
        self.dirty = true;
    }

    /// Debug: open the "ИИ-агенты" page without animation.
    pub fn debug_agents(&mut self) {
        self.sub = 7;
        self.page = Anim::new(1.0, 0.36, 0.9);
        self.sub_scroll = Anim::new(0.0, 0.3, 1.0);
        self.dirty = true;
    }

    /// Debug: open the "Датчики" page without animation, scrolled to `y`.
    pub fn debug_sensors(&mut self, y: f32) {
        self.sub = 8;
        self.page = Anim::new(1.0, 0.36, 0.9);
        self.sub_scroll = Anim::new(y, 0.3, 1.0);
        self.dirty = true;
    }

    /// Debug: open the "Микрофон" page without animation, scrolled to `y`.
    pub fn debug_mic(&mut self, y: f32) {
        self.sub = 5;
        self.page = Anim::new(1.0, 0.36, 0.9);
        self.sub_scroll = Anim::new(y, 0.3, 1.0);
        self.dirty = true;
    }

    /// Debug: open the "Таскбар" page without animation, scrolled to
    /// `y`, with layers over it: "edit:<i>", "rule:<i>:<k>", "pick:<i>",
    /// "ignore" (comma separated).
    pub fn debug_taskbar(&mut self, y: f32, over: &str) {
        self.sub = 6;
        self.page = Anim::new(1.0, 0.36, 0.9);
        self.sub_scroll = Anim::new(y, 0.3, 1.0);
        self.tb.stack.clear();
        for part in over.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let n: Vec<u16> = part.split(':').skip(1).filter_map(|v| v.parse().ok()).collect();
            let view = match part.split(':').next().unwrap_or("") {
                "edit" => tbpage::TbView::Edit(n.first().copied().unwrap_or(0) as u8, None),
                "rule" => tbpage::TbView::Edit(n.first().copied().unwrap_or(0) as u8, n.get(1).copied()),
                "pick" => tbpage::TbView::Pick(n.first().copied().unwrap_or(1) as u8),
                _ => tbpage::TbView::Ignore,
            };
            self.tb.push(view);
            if let Some(l) = self.tb.stack.last_mut() {
                l.t = Anim::new(1.0, 0.36, 0.9);
            }
        }
        self.dirty = true;
    }

    /// Debug: scroll the top layer of the taskbar page.
    pub fn debug_tb_scroll(&mut self, y: f32) {
        if let Some(l) = self.tb.stack.last_mut() {
            l.scroll = Anim::new(y, 0.3, 1.0);
        }
        self.dirty = true;
    }

    /// Debug: scroll the "Several monitors" page (clamped once painted).
    pub fn debug_sub_scroll(&mut self, y: f32) {
        self.sub_scroll = Anim::new(y, 0.3, 1.0);
        self.dirty = true;
    }

    /// Debug: the "make it primary?" dialog for monitor `i`, no animation.
    pub fn debug_ask_primary(&mut self, i: usize) {
        self.ask_primary = Some(i);
        self.ask = Anim::new(1.0, 0.26, 0.9);
        self.dirty = true;
    }

    /// Debug: open the "Several monitors" page without animation.
    pub fn debug_monitors(&mut self) {
        self.sub = 2;
        self.page = Anim::new(1.0, 0.36, 0.9);
        self.dirty = true;
    }

    /// Debug: the pin sheet for `p`, no animation (`drag`: lift the first
    /// row and pull it down a slot and a half).
    pub fn debug_pin_sheet(&mut self, p: Pin, state: &UiState, drag: bool) {
        self.open_sheet(p, state);
        self.sheet_t = Anim::new(1.0, 0.32, 0.9);
        if drag {
            self.debug_drag();
        }
        self.dirty = true;
    }

    /// Debug: freeze the pin sheet mid-animation (`t` 0..1).
    pub fn debug_sheet_t(&mut self, t: f32) {
        self.sheet_t = Anim::new(t, 0.32, 0.9);
        self.dirty = true;
    }

    /// Debug: unpin `p` (or pin it, if it isn't) as its ⊖ / "+" would.
    pub fn debug_toggle_pin(&mut self, p: Pin) {
        if self.draft.contains(&p) {
            self.draft.retain(|q| *q != p);
        } else {
            self.draft.push(p);
            self.pin_pos.insert(p, Anim::new((self.draft.len() - 1) as f32, 0.3, 0.86));
        }
        self.place_pins(false);
        self.dirty = true;
    }

    /// Debug: open the "Девайсы" page without animation, scrolled to `y`,
    /// on a device ("kb", "mouse", "headset", "#profiles") and tab, with a
    /// picker over it ("turn", "apps", "icon", "bind:<vk>") or a key being
    /// read ("capture", "combo:<vk>").
    /// Debug: the picker scrolled to its end.
    pub fn debug_pick_end(&mut self) {
        let h = self.viewport().h;
        self.dev.scroll_pick(-100_000.0, h);
    }

    pub fn debug_devices(&mut self, state: &UiState, y: f32, nav: &str, tab: u8, over: &str) {
        self.sub = 4;
        self.page = Anim::new(1.0, 0.36, 0.9);
        self.wide = Anim::new(1.0, 0.42, 0.9);
        self.sub_scroll = Anim::new(y, 0.3, 1.0);
        self.dev.choose(state, nav);
        let kind = match nav {
            "mouse" => crate::devices::Kind::Mouse,
            _ => crate::devices::Kind::Keyboard,
        };
        self.dev.set_tab(kind, tab);
        self.dev.t = 1.7;
        let pick = match over {
            "turn" => Some(devpage::Pick::Turn),
            "ticks" => Some(devpage::Pick::Ticks),
            "apps" => Some(devpage::Pick::Apps),
            "run" => Some(devpage::Pick::Run(0x05)),
            "icon" => Some(devpage::Pick::Icon),
            o if o.starts_with("focused:") => u32::from_str_radix(&o[8..], 16).ok().map(devpage::Pick::Focused),
            o if o.starts_with("copy:") => u32::from_str_radix(&o[5..], 16).ok().map(devpage::Pick::Copy),
            o => o
                .strip_prefix("bind:")
                .or_else(|| o.strip_prefix("combo:"))
                .and_then(|v| u32::from_str_radix(v, 16).ok())
                .map(devpage::Pick::Bind),
        };
        if let Some(p) = pick {
            self.dev.open_pick(p);
            self.dev.pick_t = Anim::new(1.0, 0.36, 0.9);
        }
        // Reading the key that goes round the profiles; one taken already.
        if over == "nextcap" || over == "nextclash" {
            self.dev.set_capture(devpage::Capture::ProfileKey(devpage::NEXT_KEY));
            if over == "nextclash" {
                self.dev.clash = Some((0x21, tr("Листает страницы").into()));
            }
        }
        if over == "indicate" {
            self.dev.open_pick(devpage::Pick::Indicate);
            self.dev.pick_t = Anim::new(1.0, 0.36, 0.9);
        }
        // The profile menu: open over a profile pill / tile, reading a key
        // for it, or a name being typed.
        for (pre, mode) in [("menu:", 0), ("menucap:", 1), ("menutype:", 2)] {
            if let Some(i) = over.strip_prefix(pre).and_then(|v| v.parse::<usize>().ok()) {
                let c = self.card();
                let at = if nav == "#profiles" { (devpage::detail_x(c) + 120.0 + 240.0 * i as f32, self.viewport().y + 160.0) } else { (devpage::detail_x(c) + 60.0 + 120.0 * i as f32, self.viewport().y + 40.0) };
                self.dev.open_menu(i, at, state);
                self.dev.menu_t = Anim::new(1.0, 0.3, 0.82);
                if mode == 1 {
                    self.dev.set_capture(devpage::Capture::ProfileKey(i as u8));
                }
                if mode == 2 {
                    for c in "Шутеры".chars() { // no-i18n: a typed profile name
                        self.dev.menu_char(c);
                    }
                }
            }
        }
        if over == "capture" {
            self.dev.capture = devpage::Capture::To(0x7C);
        }
        // The picker's end (actions, macros): recording one, typing an address.
        for pre in ["bindend:", "macrorec:", "texttype:", "bindsw:"] {
            if let Some(v) = over.strip_prefix(pre).and_then(|v| u32::from_str_radix(v, 16).ok()) {
                self.dev.open_pick(devpage::Pick::Bind(v));
                self.dev.pick_t = Anim::new(1.0, 0.36, 0.9);
                if pre == "macrorec:" {
                    self.dev.capture = devpage::Capture::Macro(v);
                    for (vk, up) in [(0x11, false), (0x56, false), (0x56, true), (0x11, true), (0x0D, false), (0x0D, true)] {
                        self.dev.rec_key(vk, up);
                    }
                }
                if pre == "bindsw:" {
                    // The switches' group (a debug scroll, about where it is).
                    self.dev.pick_scroll = Anim::new(1720.0, 0.3, 1.0);
                }
                if pre == "texttype:" {
                    self.dev.capture = devpage::Capture::Text(v, true);
                    self.dev.text = "github.com/notifications".into();
                }
            }
        }
        // The bell's card, as opened / with a level typed.
        if over == "bell" || over == "belltype" {
            self.dev.open_alert(state);
            self.dev.alert_t = Anim::new(1.0, 0.3, 0.82);
            if over == "belltype" {
                self.dev.alert_char('1');
                self.dev.alert_char('5');
            }
        }
        if over == "hsrec" {
            self.dev.capture = devpage::Capture::Headset;
        }
        if let Some(v) = over.strip_prefix("combo:").and_then(|v| u32::from_str_radix(v, 16).ok()) {
            self.dev.capture = devpage::Capture::Combo(v);
        }
        self.dirty = true;
    }

    /// Debug: freeze the page slide and the card's widening part way.
    pub fn debug_midway(&mut self, t: f32) {
        self.page = Anim::new(t, 0.36, 0.9);
        self.wide = Anim::new(t, 0.42, 0.9);
        self.dirty = true;
    }

    /// Debug: open the tray menu page without animation.
    pub fn debug_tray_page(&mut self) {
        self.sub = 3;
        self.page = Anim::new(1.0, 0.36, 0.9);
        self.dirty = true;
    }

    /// Debug: hold the first pinned row lifted, a slot and a half down
    /// (layout is known after the first paint).
    pub fn debug_drag(&mut self) {
        if let Some(&p) = self.draft.first() {
            let l = self.edit_layout;
            self.drag = Some((p, l.row * 0.5, l.top + l.row * 2.0));
        }
    }

    /// Debug: open the Teams how-to over the demo page, without animation.
    pub fn debug_howto(&mut self) {
        self.page = Anim::new(1.0, 0.36, 0.9);
        self.howto = Anim::new(1.0, 0.36, 0.9);
        self.dirty = true;
    }

    /// Debug: open the output picker over the demo page, without animation.
    pub fn debug_outs(&mut self) {
        self.page = Anim::new(1.0, 0.36, 0.9);
        self.outs = Anim::new(1.0, 0.36, 0.9);
        self.dirty = true;
    }

    /// Debug: put the cursor over veil thumbnail `i`.
    pub fn debug_hover_veil(&mut self, i: usize) {
        let c = self.veil_cells[i];
        self.ix.on_move(c.cx(), c.cy());
    }

    /// Debug: scroll the content to `y` without animation.
    pub fn debug_scroll(&mut self, y: f32) {
        self.scroll = Anim::new(y, 0.3, 1.0);
        self.dirty = true;
    }

    /// Debug: put the cursor over notch preview `i`.
    pub fn debug_hover_notch(&mut self, i: usize) {
        let c = self.notch_cells[i];
        self.ix.on_move(c.cx(), c.cy());
    }

    /// Debug: paint the current frame into a PNG.
    pub fn debug_snapshot(&mut self, g: &Gfx, state: &UiState, path: std::path::PathBuf) {
        self.poll_teams_icon(g, true);
        self.win.snapshot = Some(path);
        self.paint(g, state);
    }

    fn paint(&mut self, g: &Gfx, state: &UiState) {
        // Veil thumbnails are drawn by D3D first (outside Direct2D's frame).
        let scale = self.win.scale;
        let tile_px = ((veil_tile_w() * scale).round() as u32, (VEIL_H * scale).round() as u32);
        let mut veil_frames: [Option<ID2D1Bitmap1>; 3] = Default::default();
        if let Some(v) = self.veil.as_mut() {
            for (i, f) in veil_frames.iter_mut().enumerate() {
                *f = v.frame(g, i, tile_px, scale, self.veil_t[i], 1500.0 * i as f32, PALETTES[i].2);
            }
        }
        let mut veil_cells = [R::default(); 3];
        let card = self.card();
        let vp = self.viewport();
        let show = self.show.v;
        let alpha = show.clamp(0.0, 1.0);
        let scale = lerp(0.97, 1.0, show);
        // Scroll offsets land on whole device pixels: Direct2D snaps text
        // to the pixel grid, shapes and images it doesn't, so a fractional
        // offset makes text twitch against its rows while scrolling.
        let dev_px = self.win.scale;
        let snap = move |v: f32| (v * dev_px).round() / dev_px;
        let scroll = snap(self.scroll.v);
        let master = self.master.v;
        let seg = self.seg.v;
        let alttab = self.alttab.v;
        let perf = self.perf.v;
        let autostart = self.autostart.v;
        // Palettes don't apply to the flat black veil: dim the picker.
        let veils_a = lerp(1.0, 0.4, perf.clamp(0.0, 1.0));
        let nseg = self.notch_seg.v;
        let notch_open = self.notch_open.map(|a| a.v);
        let mut notch_cells = [R::default(); 3];
        let audio = self.audio.v;
        let sub_page = self.sub;
        let mon_on: Vec<f32> = self.mon_on.iter().map(|a| a.v).collect();
        let cursor_sw = self.cursor_sw.v;
        let edge_sw = self.edge_sw.v;
        let ask = self.ask.v.clamp(0.0, 1.0);
        let ask_live = self.ask.to > 0.5;
        let ask_name = self.ask_primary.and_then(|i| state.monitors.get(i)).map(|m| m.name.clone()).unwrap_or_default();
        let sub_scroll = snap(self.sub_scroll.v);
        let mut sub_content_h = self.sub_content_h;
        let installing = state.audio == Some(AudioStatus::Installing);
        let page = self.page.v.clamp(0.0, 1.0);
        let howto = self.howto.v.clamp(0.0, 1.0);
        let howto_t = self.howto_t;
        let teams_icon = self.teams_icon.clone();
        let outs = self.outs.v.clamp(0.0, 1.0);
        let outs_live = self.outs.to > 0.5;
        let how_live = self.howto.to > 0.5 && !outs_live;
        let pick_live = self.dev.pick_live() && self.sub == 4 && !self.sheet_open();
        let sub_live = self.page.to > 0.5 && !how_live && !outs_live && !self.sheet_open() && !pick_live;
        let dev = &self.dev;
        let mic = &self.mic;
        let mut mic_layout = self.mic.layout;
        let tb = &self.tb;
        let agents_ui = &self.agents;
        let sens_ui = &self.sens;
        let mut tb_layout = self.tb.layout;
        let mut tb_heights: Vec<f32> = self.tb.stack.iter().map(|l| l.content_h).collect();
        let tb_titles = self.tb.titles(state, &self.rows);
        let tb_first = self.tb.stack.first().map_or(0.0, |l| l.t.c01());
        let tb_top_i = self.tb.stack.iter().rposition(|l| l.t.to > 0.5);
        let pick = dev.pick_t.v.clamp(0.0, 1.0);
        let mut pick_h = dev.pick_h;
        let main_live = self.page.to < 0.5 && !self.sheet_open();
        let choices = out_choices(state);
        let (out_sub, out_warn) = out_summary(state);
        let bypass = state.teams_bypass && state.teams_audio && state.cable == Some(true);
        // (subtitle, is a warning)
        let audio_sub: (&str, bool) = match (state.cable, state.audio) {
            (_, Some(AudioStatus::Installing)) => ("Ставлю драйвер — подтверди установку", false),
            _ if state.removing => ("Удаляю драйвер — нажми Remove Driver", false),
            (None, _) => ("Проверяю драйвер…", false),
            (Some(false), Some(AudioStatus::NeedsReboot)) => ("Драйвер установлен — перезагрузи ПК", true),
            (Some(false), _) => ("Нужен аудиодрайвер VB-CABLE", false),
            (Some(true), _) if !state.teams_audio => ("Выключено", false),
            (Some(true), _) if bypass => ("Teams играет мимо aobs — зрители не слышат", true),
            (Some(true), Some(AudioStatus::Running)) => ("Работает — звук идёт на демонстрацию", false),
            (Some(true), Some(AudioStatus::NoCable)) => ("Звук Windows идёт в CABLE — выбери наушники", true),
            (Some(true), _) => ("Включено — жду звука из Teams", false),
        };
        let bar = self.bar.c01();
        // The editor: draft, slots, dragged row, each switch's value.
        let draft = self.draft.clone();
        let pin_pos: HashMap<Pin, f32> = self.pin_pos.iter().map(|(p, a)| (*p, a.v)).collect();
        let drag = self.drag.map(|(p, grab, y)| (p, y - grab));
        let pin_vis: HashMap<Pin, f32> = self.pin_vis.iter().map(|(p, a)| (*p, a.v)).collect();
        // Unpinned rows still collapsing, under the others.
        let leaving: Vec<Pin> = self.pin_vis.iter().filter(|(p, a)| a.v > 0.002 && !draft.contains(p)).map(|(p, _)| *p).collect();
        let mut vals: HashMap<Pin, f32> = HashMap::new();
        vals.insert(Pin::AltTab, self.alttab.v);
        vals.insert(Pin::Perf, self.perf.v);
        vals.insert(Pin::Autostart, self.autostart.v);
        vals.insert(Pin::Audio, self.audio.v);
        vals.insert(Pin::Cursor, self.cursor_sw.v);
        vals.insert(Pin::Edge, self.edge_sw.v);
        vals.insert(Pin::AutoProfile, self.dev.auto_sw.v);
        vals.insert(Pin::BindIsland, self.dev.binds_sw.v);
        vals.insert(Pin::BindSound, self.dev.sound_sw.v);
        vals.insert(Pin::MicFx, self.mic.on.v);
        vals.insert(Pin::Taskbar, self.tb.on.v);
        vals.insert(Pin::AgentClaude, self.agents.claude.v);
        vals.insert(Pin::AgentCodex, self.agents.codex.v);
        vals.insert(Pin::AgentAnswer, self.agents.answer.v);
        vals.insert(Pin::AgentHover, self.agents.hover.v);
        vals.insert(Pin::AgentWork, self.agents.work.v);
        vals.insert(Pin::Denoise, self.mic.dn.v);
        vals.insert(Pin::Glitch, self.mic.glitch.v);
        vals.insert(Pin::Listen, self.mic.listen.v);
        vals.insert(Pin::Pitch, ramp(self.mic.pitch.v.abs(), 0.0, 0.5));
        for p in draft.iter().copied() {
            match p {
                Pin::App(sym) => {
                    let exe = sym.get();
                    if let Some(r) = self.rows.iter().find(|r| r.app.exe == exe) {
                        vals.insert(p, r.on.v);
                    }
                }
                Pin::Mon(sym) => {
                    let id = sym.get();
                    if let Some(i) = state.monitors.iter().position(|m| m.id.eq_ignore_ascii_case(&id)) {
                        if let Some(a) = self.mon_on.get(i) {
                            vals.insert(p, a.v);
                        }
                    }
                }
                _ => {}
            }
        }
        let sheet = self.sheet;
        let sheet_t = self.sheet_t.v.clamp(0.0, 1.0);
        let sheet_live = self.sheet_open();
        let sheet_new = self.sheet_new;
        let mut layout = self.edit_layout;
        let ed = EdArgs { draft: &draft, pos: &pin_pos, drag, vals: &vals, vis: &pin_vis, leaving: &leaving };
        let ix = &mut self.ix;
        let rows = &self.rows;
        let populated = self.populated;
        let mut content_h = 0.0;

        let chosen = state.targets.len();
        let master_sub = if state.enabled && !state.protecting {
            tr("Включится во время звонка").to_string()
        } else if state.enabled {
            if state.hidden > 0 {
                tf!("Под завесой {} {}", state.hidden, plural(state.hidden, "окно", "окна", "окон"))
            } else {
                tr("Включено").to_string()
            }
        } else {
            tr("Выключено — всё видно").to_string()
        };

        self.win.draw(g, |cv: &Canvas| {
            let bounds = R::new(card.x - 28.0, card.y - 28.0, card.w + 56.0, card.h + 66.0); // + shadow
            cv.begin_anim(bounds, scale, card.cx(), card.cy(), 0.0, (1.0 - show) * 6.0, alpha);

            cv.shadow(card, RAD, 26.0, 10.0, 0.6);
            cv.fill_rrect(card, RAD, theme::BG);
            cv.push_layer(1.0, Some((card, RAD)));
            ix.hit(card, Hit::Card);

            // ---------------- scrolling content
            cv.clip(vp);
            cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, -page * CW * 0.3, 0.0));
            let x = card.cx() - CW * 0.5 + PAD;
            let w = CW - 2.0 * PAD;
            let mut y = vp.y - scroll + 4.0;

            cv.text(tr("Скрытие окон"), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
            y += 46.0;
            let desc = tr("Выбранные окна видите только вы. В звонке или стриме зрители видят вместо них завесу.");
            let (_, dh) = cv.g.measure(desc, 13.5, Weight::Regular, w);
            cv.para(desc, R::new(x, y, w, dh + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
            y += dh + 18.0;

            let tile = R::new(x, y, w, 72.0);
            widgets::master_tile(cv, tile, master, ix.hover_v(Hit::Master), ix.press_v(Hit::Master), &master_sub);
            ix.hit(tile.intersect(&vp), Hit::Master);
            y += 72.0 + 26.0;

            // Veil style.
            section(cv, tr("ЗАВЕСА"), x, y, w, None);
            y += 26.0;
            // Live thumbnails; hovering one plays its mist.
            let tw = veil_tile_w();
            for (i, (_, label, pal)) in PALETTES.iter().enumerate() {
                let cell = R::new(x + (tw + VEIL_GAP) * i as f32, y, tw, VEIL_H);
                veil_cells[i] = cell;
                let near = 1.0 - (seg - i as f32).abs().min(1.0);
                let hv = ix.hover_v(Hit::Seg(i as u8));
                let ps = ix.press_v(Hit::Seg(i as u8)).max(0.0);
                cv.push_transform(gfx::scale_around(1.0 + 0.03 * hv - 0.05 * ps, cell.cx(), cell.cy(), 0.0, 0.0));
                cv.push_layer(veils_a, Some((cell, VEIL_RAD)));
                match &veil_frames[i] {
                    Some(b) => cv.image(b, cell, 1.0),
                    None => {
                        // Shader not ready yet: the palette's flat colours.
                        let c = |v: [f32; 3]| rgba(v[0], v[1], v[2], 1.0);
                        cv.fill_rect(cell, c(pal.base));
                        cv.fill_rect(R::new(cell.x, cell.cy(), cell.w, cell.h * 0.5), gfx::with_a(c(pal.cloud), 0.35));
                    }
                }
                cv.pop_layer();
                cv.stroke_rrect(cell.inset(0.5, 0.5), VEIL_RAD - 0.5, rgba(1.0, 1.0, 1.0, 0.08 + 0.06 * hv), 1.0);
                cv.pop_transform();
                let c = gfx::mix(theme::TEXT2, theme::TEXT, (near + hv * 0.4).min(1.0));
                let lw = if near > 0.5 { Weight::Semibold } else { Weight::Regular };
                cv.text(tr(label), R::new(cell.x, cell.bottom() + 6.0, cell.w, 20.0), 13.0, lw, c, Align::Center);
                ix.hit(R::new(cell.x, cell.y, cell.w, VEIL_CELL_H).intersect(&vp), Hit::Seg(i as u8));
            }
            // Selection ring, sliding between thumbnails.
            let ring = R::new(x + (tw + VEIL_GAP) * seg, y, tw, VEIL_H).inset(-4.0, -4.0);
            cv.stroke_rrect(ring, VEIL_RAD + 4.0, gfx::with_a(theme::ACCENT, veils_a), 2.0);
            y += VEIL_CELL_H + 6.0;

            // Performance mode: flat black veil drawn once, no animations.
            let pr = R::new(x, y, w, ROW);
            cv.fill_rrect(pr, 16.0, theme::CELL);
            let (hv, pv) = (ix.hover_v(Hit::Perf), ix.press_v(Hit::Perf).max(0.0));
            if hv + pv > 0.001 {
                cv.push_layer(1.0, Some((pr, 16.0)));
                cv.fill_rect(pr, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
                cv.pop_layer();
            }
            widgets::glyph_bolt(cv, row_well(cv, pr, tint::PERF));
            let tx = pr.x + TEXT_X;
            let tw = pr.right() - SWITCH_W - PIN_ROOM - tx;
            cv.text(tr("Режим производительности"), R::new(tx, pr.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
            cv.text(
                tr("Чёрная завеса вместо тумана, без анимаций"),
                R::new(tx, pr.y + 31.0, tw, 18.0),
                12.0,
                Weight::Regular,
                theme::TEXT3,
                Align::Left,
            );
            draw_switch(cv, pr.right() - SWITCH_W - 16.0, pr.cy(), perf, pv, false);
            ix.hit(pr.intersect(&vp), Hit::Perf);
            pin_btn(cv, ix, pr, Hit::Perf, Pin::Perf, state, vp, main_live);
            y += ROW + 26.0;

            // Alt+Tab during calls.
            section(cv, tr("ВО ВРЕМЯ ЗВОНКА"), x, y, w, None);
            y += 26.0;
            let ar = R::new(x, y, w, ROW);
            cv.fill_rrect(ar, 16.0, theme::CELL);
            let (hv, pv) = (ix.hover_v(Hit::AltTab), ix.press_v(Hit::AltTab).max(0.0));
            if hv + pv > 0.001 {
                cv.push_layer(1.0, Some((ar, 16.0)));
                cv.fill_rect(ar, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
                cv.pop_layer();
            }
            widgets::glyph_alttab(cv, row_well(cv, ar, tint::ALTTAB));
            let tx = ar.x + TEXT_X;
            let tw = ar.right() - SWITCH_W - PIN_ROOM - tx;
            cv.text(tr("Alt+Tab без превью"), R::new(tx, ar.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
            cv.text(
                tr("Сразу, без сетки превью на демонстрации"),
                R::new(tx, ar.y + 31.0, tw, 18.0),
                12.0,
                Weight::Regular,
                theme::TEXT3,
                Align::Left,
            );
            draw_switch(cv, ar.right() - SWITCH_W - 16.0, ar.cy(), alttab, pv, false);
            ix.hit(ar.intersect(&vp), Hit::AltTab);
            pin_btn(cv, ix, ar, Hit::AltTab, Pin::AltTab, state, vp, main_live);
            y += ROW + 26.0;

            // Notch over hidden windows: eye tab, slim sliver or none.
            section(cv, tr("ЧЕЛКА НАД СКРЫТЫМИ ОКНАМИ"), x, y, w, None);
            y += 26.0;
            // Mock windows with the notch on top; hovering one opens its
            // notch the way the real one opens.
            let tw = veil_tile_w();
            for (i, (_, label)) in NOTCH_STYLES.iter().enumerate() {
                let cell = R::new(x + (tw + VEIL_GAP) * i as f32, y, tw, VEIL_H);
                notch_cells[i] = cell;
                let h = Hit::NotchSeg(i as u8);
                let near = 1.0 - (nseg - i as f32).abs().min(1.0);
                let hv = ix.hover_v(h);
                let ps = ix.press_v(h).max(0.0);
                cv.push_transform(gfx::scale_around(1.0 + 0.03 * hv - 0.05 * ps, cell.cx(), cell.cy(), 0.0, 0.0));
                cv.push_layer(1.0, Some((cell, VEIL_RAD)));
                notch_mock(cv, cell, i, notch_open[i]);
                cv.pop_layer();
                cv.stroke_rrect(cell.inset(0.5, 0.5), VEIL_RAD - 0.5, rgba(1.0, 1.0, 1.0, 0.08 + 0.06 * hv), 1.0);
                cv.pop_transform();
                let c = gfx::mix(theme::TEXT2, theme::TEXT, (near + hv * 0.4).min(1.0));
                let lw = if near > 0.5 { Weight::Semibold } else { Weight::Regular };
                cv.text(tr(label), R::new(cell.x, cell.bottom() + 6.0, cell.w, 20.0), 13.0, lw, c, Align::Center);
                ix.hit(R::new(cell.x, cell.y, cell.w, VEIL_CELL_H).intersect(&vp), h);
            }
            let ring = R::new(x + (tw + VEIL_GAP) * nseg, y, tw, VEIL_H).inset(-4.0, -4.0);
            cv.stroke_rrect(ring, VEIL_RAD + 4.0, theme::ACCENT, 2.0);
            y += VEIL_CELL_H + 4.0;
            let note = tr(match state.notch.as_str() {
                "off" => "Без челки окна не показать по одному.",
                "compact" => "Полоска над окном — наведи, чтобы показать его зрителям.",
                _ => "Глазик над окном — наведи, чтобы показать его зрителям.",
            });
            let (_, nh) = cv.g.measure(note, 12.0, Weight::Regular, w - 24.0);
            cv.para(note, R::new(x + 12.0, y, w - 24.0, nh + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
            y += nh + 26.0;

            // "Devices", "Several monitors" and "Demo features": rows that
            // open their own pages, one group, then "Start with Windows".
            // "Несколько мониторов" only on a PC that has had two.
            let mons = state.monitors_seen;
            let k = if mons { 1.0 } else { 0.0 };
            let more = R::new(x, y, w, ROW * (8.0 + k));
            cv.fill_rrect(more, 16.0, theme::CELL);
            // Keyboards, mice, profiles.
            devpage::main_row(cv, ix, state, more, R::new(x, y, w, ROW), vp, main_live);
            // Noise suppression, voice, bad connection.
            let micr = R::new(x, y + ROW, w, ROW);
            row_sep(cv, micr);
            micpage::main_row(cv, ix, state, more, micr, vp, main_live);
            // The taskbar's look.
            let tbr = R::new(x, y + ROW * 2.0, w, ROW);
            row_sep(cv, tbr);
            tbpage::main_row(cv, ix, state, more, tbr, vp, main_live);
            // Claude Code, Codex.
            let agr = R::new(x, y + ROW * 3.0, w, ROW);
            row_sep(cv, agr);
            agentpage::main_row(cv, ix, state, more, agr, vp, main_live);
            // CPU, temperatures, charge.
            let snr = R::new(x, y + ROW * 4.0, w, ROW);
            row_sep(cv, snr);
            senspage::main_row(cv, ix, state, more, snr, vp, main_live);
            let dr = R::new(x, y + ROW * (5.0 + k), w, ROW);
            row_sep(cv, dr);
            let (hv, pv) = (ix.hover_v(Hit::Demo), ix.press_v(Hit::Demo).max(0.0));
            if hv + pv > 0.001 {
                cv.push_layer(1.0, Some((more, 16.0)));
                cv.fill_rect(dr, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
                cv.pop_layer();
            }
            glyph_screen(cv, row_well(cv, dr, tint::DEMO));
            let tx = dr.x + TEXT_X;
            let tw = dr.right() - 40.0 - tx;
            cv.text(tr("Возможности демки"), R::new(tx, dr.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
            let demo_sub = if state.teams_audio && state.cable == Some(true) {
                "Звук из всех источников · включён"
            } else {
                "Звук из всех источников"
            };
            cv.text(tr(demo_sub), R::new(tx, dr.y + 31.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
            draw_chevron(cv, dr.right() - 24.0, dr.cy(), theme::TEXT3);
            ix.hit(dr.intersect(&vp), Hit::Demo);
            let mr = R::new(x, y + ROW * 5.0, w, ROW);
            if mons {
                row_sep(cv, mr);
                let (hv, pv) = (ix.hover_v(Hit::Monitors), ix.press_v(Hit::Monitors).max(0.0));
                if hv + pv > 0.001 {
                    cv.push_layer(1.0, Some((more, 16.0)));
                    cv.fill_rect(mr, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
                    cv.pop_layer();
                }
                glyph_monitors(cv, row_well(cv, mr, tint::MONITORS));
                let tx = mr.x + TEXT_X;
                let tw = mr.right() - 40.0 - tx;
                cv.text(tr("Несколько мониторов"), R::new(tx, mr.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
                cv.text(&monitors_summary(state), R::new(tx, mr.y + 31.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
                draw_chevron(cv, mr.right() - 24.0, mr.cy(), theme::TEXT3);
                ix.hit(mr.intersect(&vp), Hit::Monitors);
            }
            // Start with Windows.
            let sr = R::new(x, y + ROW * (6.0 + k), w, ROW);
            row_sep(cv, sr);
            let (hv, pv) = (ix.hover_v(Hit::Autostart), ix.press_v(Hit::Autostart).max(0.0));
            if hv + pv > 0.001 {
                cv.push_layer(1.0, Some((more, 16.0)));
                cv.fill_rect(sr, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
                cv.pop_layer();
            }
            widgets::glyph_launch(cv, row_well(cv, sr, tint::STARTUP));
            let tx = sr.x + TEXT_X;
            let tw = sr.right() - SWITCH_W - PIN_ROOM - tx;
            cv.text(tr("Запуск с Windows"), R::new(tx, sr.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
            cv.text(tr("Сам стартует при входе"), R::new(tx, sr.y + 31.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
            draw_switch(cv, sr.right() - SWITCH_W - 16.0, sr.cy(), autostart, pv, false);
            ix.hit(sr.intersect(&vp), Hit::Autostart);
            pin_btn(cv, ix, sr, Hit::Autostart, Pin::Autostart, state, vp, main_live);
            // Interface language.
            let lr = R::new(x, y + ROW * (7.0 + k), w, ROW);
            row_sep(cv, lr);
            lang_row(cv, ix, lr, state, vp, main_live);
            y += ROW * (8.0 + k) + 26.0;

            // Apps.
            let right = if chosen > 0 {
                Some(format!("{} {}", chosen, plural(chosen, "выбрано", "выбрано", "выбрано")))
            } else {
                None
            };
            section(cv, tr("ПРИЛОЖЕНИЯ"), x, y, w, right.as_deref());
            y += 26.0;
            let gh = (rows.len().max(1) as f32) * ROW;
            let grp = R::new(x, y, w, gh);
            cv.fill_rrect(grp, 16.0, theme::CELL);
            if rows.is_empty() {
                let msg = tr(if populated { "Нет открытых окон" } else { "Ищу приложения…" });
                cv.text(msg, grp, 14.0, Weight::Regular, theme::TEXT2, Align::Center);
            }
            for (i, row) in rows.iter().enumerate() {
                let rr = R::new(grp.x, grp.y + i as f32 * ROW, grp.w, ROW);
                if rr.bottom() < vp.y || rr.y > vp.bottom() {
                    continue;
                }
                let h = Hit::Row(i);
                let fade = row.appear.c01();
                if fade < 0.999 {
                    cv.push_layer(fade, None);
                }
                let hv = ix.hover_v(h);
                let pv = ix.press_v(h).max(0.0);
                if hv + pv > 0.001 {
                    cv.push_layer(1.0, Some((grp, 16.0)));
                    cv.fill_rect(rr, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
                    cv.pop_layer();
                }
                if i > 0 {
                    cv.fill_rect(R::new(rr.x + 62.0, rr.y, rr.w - 62.0, 0.75), theme::SEP);
                }
                let ir = R::new(rr.x + 15.0, rr.cy() - 16.0, 32.0, 32.0);
                match &row.icon {
                    Some(b) => cv.image(b, ir, if row.running { 1.0 } else { 0.55 }),
                    None => {
                        cv.fill_rrect_accent(ir, 9.0, 0.85);
                        let letter: String = row.app.name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                        cv.text(&letter, ir, 15.0, Weight::Semibold, theme::WHITE, Align::Center);
                    }
                }
                let tx = ir.right() + 14.0;
                let tw = rr.right() - SWITCH_W - PIN_ROOM - tx;
                cv.text(&row.app.name, R::new(tx, rr.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
                // Explorer is also the desktop and taskbar; only its folder
                // windows (and every app's Open / Save As dialog) are covered.
                let what = if row.app.exe == "explorer.exe" {
                    tr("explorer.exe · папки и диалоги файлов").to_string()
                } else {
                    row.app.exe.clone()
                };
                let sub = if row.running { what } else { tf!("{} · не запущено", what) };
                cv.text(&sub, R::new(tx, rr.y + 31.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
                draw_switch(cv, rr.right() - SWITCH_W - 16.0, rr.cy(), row.on.v, ix.press_v(h).max(0.0), false);
                if fade < 0.999 {
                    cv.pop_layer();
                }
                ix.hit(rr.intersect(&vp), h);
                pin_btn(cv, ix, rr, h, Pin::app(&row.app.exe), state, vp, main_live);
            }
            y += gh + 10.0;
            let foot = tr("Выбранные остаются в списке и скрываются сразу, даже новые окна.");
            let (_, fh) = cv.g.measure(foot, 12.0, Weight::Regular, w - 24.0);
            cv.para(foot, R::new(x + 12.0, y, w - 24.0, fh + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
            y += fh + 26.0;

            // The pins manager.
            section(cv, tr("МЕНЮ В ТРЕЕ"), x, y, w, None);
            y += 26.0;
            let tray_r = R::new(x, y, w, ROW);
            cv.fill_rrect(tray_r, 16.0, theme::CELL);
            let (hv, pv) = (ix.hover_v(Hit::Tray), ix.press_v(Hit::Tray).max(0.0));
            if hv + pv > 0.001 {
                cv.push_layer(1.0, Some((tray_r, 16.0)));
                cv.fill_rect(tray_r, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
                cv.pop_layer();
            }
            let well = row_well(cv, tray_r, tint::PINS);
            pins::glyph_pin(cv, well.cx(), well.cy(), 0.95, theme::WHITE);
            let tx = tray_r.x + TEXT_X;
            let tw = tray_r.right() - 40.0 - tx;
            cv.text(tr("Закреплённые"), R::new(tx, tray_r.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
            cv.text(&pins_summary(state), R::new(tx, tray_r.y + 31.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
            draw_chevron(cv, tray_r.right() - 24.0, tray_r.cy(), theme::TEXT3);
            ix.hit(tray_r.intersect(&vp), Hit::Tray);
            y += ROW + 28.0;
            content_h = y + scroll - vp.y;

            cv.pop_transform();

            // Scroll indicator.
            let max = (content_h - vp.h).max(1.0);
            if bar > 0.0 && content_h > vp.h {
                let th = (vp.h * vp.h / content_h).max(36.0);
                let ty = vp.y + 4.0 + (vp.h - th - 8.0) * (scroll / max).clamp(0.0, 1.0);
                cv.fill_rrect(R::new(card.right() - 7.0, ty, 3.5, th), 1.75, rgba(1.0, 1.0, 1.0, 0.35 * bar));
            }

            // ---------------- "Several monitors" page
            if page > 0.001 && sub_page == 2 {
                let dx = (1.0 - page) * card.w;
                cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, dx, 0.0));
                cv.fill_rect(R::new(card.x, vp.y, card.w, vp.h), theme::BG);
                if sub_live {
                    ix.hit(vp, Hit::Card);
                }
                let end = monitors_page(cv, ix, state, &mon_on, cursor_sw, edge_sw, x, vp.y + 4.0 - sub_scroll, w, vp, sub_live);
                sub_content_h = end + sub_scroll - vp.y + 24.0;
                cv.pop_transform();
            }

            // ---------------- "Микрофон" page
            if page > 0.001 && sub_page == 5 {
                let dx = (1.0 - page) * card.w;
                cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, dx, 0.0));
                cv.fill_rect(R::new(card.x, vp.y, card.w, vp.h), theme::BG);
                if sub_live {
                    ix.hit(vp, Hit::Card);
                }
                let (end, l) = micpage::page(cv, ix, mic, state, x, vp.y + 4.0 - sub_scroll, w, vp, sub_live);
                mic_layout = l;
                sub_content_h = end + sub_scroll - vp.y + 24.0;
                cv.pop_transform();
            }

            // ---------------- "ИИ-агенты" page
            if page > 0.001 && sub_page == 7 {
                let dx = (1.0 - page) * card.w;
                cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, dx, 0.0));
                cv.fill_rect(R::new(card.x, vp.y, card.w, vp.h), theme::BG);
                if sub_live {
                    ix.hit(vp, Hit::Card);
                }
                let end = agentpage::page(cv, ix, agents_ui, state, x, vp.y + 4.0 - sub_scroll, w, vp, sub_live);
                sub_content_h = end + sub_scroll - vp.y + 24.0;
                cv.pop_transform();
            }

            // ---------------- "Датчики" page
            if page > 0.001 && sub_page == 8 {
                let dx = (1.0 - page) * card.w;
                cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, dx, 0.0));
                cv.fill_rect(R::new(card.x, vp.y, card.w, vp.h), theme::BG);
                if sub_live {
                    ix.hit(vp, Hit::Card);
                }
                let end = senspage::page(cv, ix, sens_ui, state, x, vp.y + 4.0 - sub_scroll, w, vp, sub_live);
                sub_content_h = end + sub_scroll - vp.y + 24.0;
                cv.pop_transform();
            }

            // ---------------- "Таскбар" page and the pages over it
            if page > 0.001 && sub_page == 6 {
                let dx = (1.0 - page) * card.w - tb_first * CW * 0.3;
                cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, dx, 0.0));
                cv.fill_rect(R::new(card.x, vp.y, card.w, vp.h), theme::BG);
                let live = sub_live && tb_top_i.is_none();
                if live {
                    ix.hit(vp, Hit::Card);
                }
                let end = tbpage::page(cv, ix, tb, state, x, vp.y + 4.0 - sub_scroll, w, vp, live);
                sub_content_h = end + sub_scroll - vp.y + 24.0;
                cv.pop_transform();
                for (k, l) in tb.stack.iter().enumerate() {
                    let t = l.t.c01();
                    if t < 0.001 {
                        continue;
                    }
                    let next = tb.stack.get(k + 1).map_or(0.0, |n| n.t.c01());
                    let dx = (1.0 - t) * card.w + (1.0 - page) * card.w - next * CW * 0.3;
                    cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, dx, 0.0));
                    cv.fill_rect(R::new(card.x, vp.y, card.w, vp.h), theme::BG);
                    let live = sub_live && tb_top_i == Some(k);
                    if live {
                        ix.hit(vp, Hit::Card);
                    }
                    let ls = snap(l.scroll.v);
                    let (end, lay) = tbpage::layer(cv, ix, tb, l.view, state, rows, x, vp.y + 4.0 - ls, w, vp, live);
                    tb_heights[k] = end + ls - vp.y + 24.0;
                    if live {
                        tb_layout = lay;
                    }
                    cv.pop_transform();
                }
            }

            // ---------------- "Девайсы" page (and its picker over the right side)
            if page > 0.001 && sub_page == 4 {
                let dx = (1.0 - page) * card.w;
                cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, dx, 0.0));
                cv.fill_rect(R::new(card.x, vp.y, card.w, vp.h), theme::BG);
                if sub_live || pick_live {
                    ix.hit(vp, Hit::Card);
                }
                let h = devpage::page(cv, ix, dev, state, card, vp, sub_scroll, sub_live);
                sub_content_h = h + 24.0;
                if pick > 0.001 {
                    let px = devpage::detail_x(card);
                    let area = R::new(px - 8.0, vp.y, card.right() - px + 8.0, vp.h);
                    let dx = (1.0 - pick) * (area.w + 16.0);
                    cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, dx, 0.0));
                    cv.fill_rect(R::new(area.x - 8.0, area.y, area.w + 8.0, area.h), theme::BG);
                    cv.fill_rect(R::new(area.x - 8.0, area.y + 8.0, 0.75, area.h - 16.0), gfx::with_a(theme::SEP, pick));
                    let ps = snap(dev.pick_scroll.v);
                    let end = devpage::picker(cv, ix, dev, state, rows, px, vp.y + 4.0 - ps, card.right() - PAD - px, vp, pick_live);
                    pick_h = end + ps - vp.y + 24.0;
                    cv.pop_transform();
                }
                devpage::profile_menu(cv, ix, dev, state, card, vp);
                devpage::alert_card(cv, ix, dev, state, card);
                cv.pop_transform();
            }

            // ---------------- "Tray menu" page: the pins manager
            if page > 0.001 && sub_page == 3 {
                let dx = (1.0 - page) * card.w;
                cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, dx, 0.0));
                cv.fill_rect(R::new(card.x, vp.y, card.w, vp.h), theme::BG);
                if sub_live {
                    ix.hit(vp, Hit::Card);
                }
                let (end, l) = tray_page(cv, ix, state, &ed, x, vp.y + 4.0 - sub_scroll, w, vp, sub_live);
                if !sheet_live {
                    layout = l;
                }
                sub_content_h = end + sub_scroll - vp.y + 24.0;
                cv.pop_transform();
            }

            // ---------------- "Demo features" page
            if page > 0.001 && sub_page == 1 {
                // Slides in from the right; slides a little left under the how-to.
                let dx = (1.0 - page) * card.w - howto.max(outs) * CW * 0.3;
                // Opaque, so the main page underneath doesn't show through.
                cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, dx, 0.0));
                cv.fill_rect(R::new(card.x, vp.y, card.w, vp.h), theme::BG);
                if sub_live {
                    ix.hit(vp, Hit::Card); // swallow clicks meant for the page below
                }
                let mut y = vp.y + 4.0;
                cv.text(tr("Возможности демки"), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
                y += 46.0;
                let intro = tr("Доп. функции для демонстрации.");
                let (_, ih) = cv.g.measure(intro, 13.5, Weight::Regular, w);
                cv.para(intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
                y += ih + 18.0;
                section(cv, tr("ЗВУК"), x, y, w, None);
                y += 26.0;
                let cable = state.cable == Some(true);
                // One group: the switch, then "Teams setup" once there's a driver.
                let grp = R::new(x, y, w, if cable { ROW * 3.0 } else { ROW });
                cv.fill_rrect(grp, 16.0, theme::CELL);
                let row_hover = |cv: &Canvas, r: R, hv: f32, pv: f32| {
                    if hv + pv > 0.001 {
                        cv.push_layer(1.0, Some((grp, 16.0)));
                        cv.fill_rect(r, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
                        cv.pop_layer();
                    }
                };
                let ar = R::new(x, y, w, ROW);
                let (hv, pv) = (ix.hover_v(Hit::Audio), ix.press_v(Hit::Audio).max(0.0));
                if cable {
                    row_hover(cv, ar, hv, pv);
                }
                // Right side: the switch, or the install button until there's a driver.
                let show_button = !cable && state.audio != Some(AudioStatus::NeedsReboot) && state.cable.is_some();
                let label = tr(if installing { "Установка…" } else { "Установить драйвер" });
                let bw = cv.measure(label, 13.0, Weight::Semibold) + 28.0;
                let right_w = if cable { SWITCH_W + PIN_ROOM - 26.0 } else if show_button { bw } else { 0.0 };
                widgets::glyph_speaker(cv, row_well(cv, ar, tint::SOUND));
                let tx = ar.x + TEXT_X;
                let tw = ar.right() - right_w - 16.0 - 10.0 - tx;
                cv.text(tr("Звук из всех источников"), R::new(tx, ar.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
                let (sub, warn) = audio_sub;
                let sub_c = if warn { theme::RED } else { theme::TEXT3 };
                cv.text(tr(sub), R::new(tx, ar.y + 31.0, tw, 18.0), 12.0, Weight::Regular, sub_c, Align::Left);
                if cable {
                    draw_switch(cv, ar.right() - SWITCH_W - 16.0, ar.cy(), audio, pv, false);
                    if sub_live {
                        ix.hit(ar.intersect(&vp), Hit::Audio);
                    }
                    pin_btn(cv, ix, ar, Hit::Audio, Pin::Audio, state, vp, sub_live);
                } else if show_button {
                    let br = R::new(ar.right() - 16.0 - bw, ar.cy() - 16.0, bw, 32.0);
                    let (bh, bp) = (ix.hover_v(Hit::Driver), ix.press_v(Hit::Driver).max(0.0));
                    cv.begin_anim(br.inset(-2.0, -2.0), 1.0 - 0.04 * bp, br.cx(), br.cy(), 0.0, 0.0, 1.0);
                    if installing {
                        cv.fill_rrect(br, 16.0, rgba(1.0, 1.0, 1.0, 0.10));
                    } else {
                        cv.fill_rrect_accent(br, 16.0, 1.0);
                        cv.fill_rrect(br, 16.0, rgba(1.0, 1.0, 1.0, 0.10 * bh));
                    }
                    let tc = if installing { theme::TEXT2 } else { theme::WHITE };
                    cv.text(label, br, 13.0, Weight::Semibold, tc, Align::Center);
                    cv.end_anim();
                    if sub_live {
                        ix.hit(br.intersect(&vp), Hit::Driver);
                    }
                }
                y += ROW;
                if cable {
                    // "Hear Teams on": which output aobs plays Teams to.
                    let orr = R::new(x, y, w, ROW);
                    row_sep(cv, orr);
                    let (hv, pv) = (ix.hover_v(Hit::Out), ix.press_v(Hit::Out).max(0.0));
                    row_hover(cv, orr, hv, pv);
                    widgets::glyph_headphones(cv, row_well(cv, orr, tint::HEADPHONES));
                    let tx = orr.x + TEXT_X;
                    let tw = orr.right() - 40.0 - tx;
                    cv.text(tr("Слушать звук Teams в"), R::new(tx, orr.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
                    let sc = if out_warn { theme::RED } else { theme::TEXT3 };
                    cv.text(&out_sub, R::new(tx, orr.y + 31.0, tw, 18.0), 12.0, Weight::Regular, sc, Align::Left);
                    draw_chevron(cv, orr.right() - 24.0, orr.cy(), theme::TEXT3);
                    if sub_live {
                        ix.hit(orr.intersect(&vp), Hit::Out);
                    }
                    y += ROW;
                    // "Teams setup": how to pick the cable as Teams' speaker.
                    let howto_r = R::new(x, y, w, ROW);
                    row_sep(cv, howto_r);
                    let (hv, pv) = (ix.hover_v(Hit::Howto), ix.press_v(Hit::Howto).max(0.0));
                    row_hover(cv, howto_r, hv, pv);
                    let label = tr("Покажи как");
                    let bw = cv.measure(label, 13.0, Weight::Semibold) + 28.0;
                    let right_w = if bypass { bw } else { 14.0 };
                    // Teams' own icon, like the app list rows.
                    let ir = R::new(howto_r.x + widgets::ICON_X, howto_r.cy() - 14.0, 28.0, 28.0);
                    teams_glyph(cv, ir, teams_icon.as_ref());
                    let tx = howto_r.x + TEXT_X;
                    let tw = howto_r.right() - right_w - 16.0 - 10.0 - tx;
                    cv.text(tr("Настройка Teams"), R::new(tx, howto_r.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
                    let (sub, sub_c) = if bypass {
                        ("В Teams выбран не тот динамик", theme::RED)
                    } else {
                        ("Динамик в Teams — CABLE Input", theme::TEXT3)
                    };
                    cv.text(tr(sub), R::new(tx, howto_r.y + 31.0, tw, 18.0), 12.0, Weight::Regular, sub_c, Align::Left);
                    if bypass {
                        let br = R::new(howto_r.right() - 16.0 - bw, howto_r.cy() - 16.0, bw, 32.0);
                        cv.begin_anim(br.inset(-2.0, -2.0), 1.0 - 0.04 * pv, br.cx(), br.cy(), 0.0, 0.0, 1.0);
                        cv.fill_rrect_accent(br, 16.0, 1.0);
                        cv.fill_rrect(br, 16.0, rgba(1.0, 1.0, 1.0, 0.10 * hv));
                        cv.text(label, br, 13.0, Weight::Semibold, theme::WHITE, Align::Center);
                        cv.end_anim();
                    } else {
                        draw_chevron(cv, howto_r.right() - 24.0, howto_r.cy(), theme::TEXT3);
                    }
                    if sub_live {
                        ix.hit(howto_r.intersect(&vp), Hit::Howto);
                    }
                    y += ROW;
                }
                y += 10.0;
                let about = tr("Discord не передаёт звук Teams. aobs пускает его через кабель: зрители слышат Teams, ты — как обычно. Остальной звук не трогается. Показывай весь экран. Нужен драйвер VB-CABLE, ставится один раз.");
                let (_, ah) = cv.g.measure(about, 12.0, Weight::Regular, w - 24.0);
                cv.para(about, R::new(x + 12.0, y, w - 24.0, ah + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
                y += ah + 22.0;
                if cable || state.removing {
                    // Destructive action, iOS style: a red label in its own cell.
                    let rr = R::new(x, y, w, 48.0);
                    let live = !state.removing;
                    let (hv, pv) = (ix.hover_v(Hit::Remove), ix.press_v(Hit::Remove).max(0.0));
                    cv.fill_rrect(rr, 16.0, theme::CELL);
                    if live && hv + pv > 0.001 {
                        cv.fill_rrect(rr, 16.0, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
                    }
                    let (label, c) = if live {
                        ("Удалить драйвер VB-CABLE", theme::RED)
                    } else {
                        ("Открыл установщик — нажми Remove Driver", theme::TEXT2)
                    };
                    cv.text(tr(label), rr, 15.0, Weight::Regular, c, Align::Center);
                    if sub_live && live {
                        ix.hit(rr.intersect(&vp), Hit::Remove);
                    }
                    y += 48.0 + 8.0;
                    let note = tr("Выключит звук на демке и откроет установщик. Teams сам вернётся на наушники.");
                    let (_, nh) = cv.g.measure(note, 12.0, Weight::Regular, w - 24.0);
                    cv.para(note, R::new(x + 12.0, y, w - 24.0, nh + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
                    y += nh + 20.0;
                }
                let _ = y;
                cv.pop_transform();
            }

            // ---------------- "Teams setup" how-to (over the demo page)
            if howto > 0.001 {
                let dx = (1.0 - howto) * card.w;
                cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, dx, 0.0));
                cv.fill_rect(R::new(card.x, vp.y, card.w, vp.h), theme::BG);
                if how_live {
                    ix.hit(vp, Hit::Card);
                }
                let mut y = vp.y + 4.0;
                cv.text(tr("Настройка Teams"), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
                y += 46.0;
                let intro = tr("Teams обходит aobs. Один раз выбери в нём кабель — он запомнит.");
                let (_, ih) = cv.g.measure(intro, 13.5, Weight::Regular, w);
                cv.para(intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
                y += ih + 16.0;
                let mock = R::new(x, y, w, 212.0);
                teams_mock(cv, mock, howto_t, teams_icon.as_ref());
                y += mock.h + 18.0;
                let steps = [
                    "«…» у аватарки → «Параметры»",
                    "«Устройства»",
                    "«Динамик» → «CABLE Input»",
                ];
                for (i, s) in steps.iter().enumerate() {
                    let s = tr(s);
                    let tx = x + 34.0;
                    let (_, sh) = cv.g.measure(s, 13.5, Weight::Regular, w - 34.0);
                    step_badge(cv, x + 11.0, y + 10.0, i + 1);
                    cv.para(s, R::new(tx, y, w - 34.0, sh + 4.0), 13.5, Weight::Regular, theme::TEXT, Align::Left);
                    y += sh.max(20.0) + 10.0;
                }
                y += 6.0;
                let foot = tr("Звонок перезапускать не нужно. Выключишь звук на демке — верни в Teams наушники.");
                let (_, fh) = cv.g.measure(foot, 12.0, Weight::Regular, w - 24.0);
                cv.para(foot, R::new(x + 12.0, y, w - 24.0, fh + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
                cv.pop_transform();
            }

            // ---------------- output picker (over the demo page)
            if outs > 0.001 {
                let dx = (1.0 - outs) * card.w;
                cv.push_transform(gfx::scale_around(1.0, 0.0, 0.0, dx, 0.0));
                cv.fill_rect(R::new(card.x, vp.y, card.w, vp.h), theme::BG);
                if outs_live {
                    ix.hit(vp, Hit::Card);
                }
                let mut y = vp.y + 4.0;
                cv.text(tr("Звук Teams"), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
                y += 46.0;
                let intro = tr("Где ты слышишь Teams. Зрители слышат его в любом случае.");
                let (_, ih) = cv.g.measure(intro, 13.5, Weight::Regular, w);
                cv.para(intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
                y += ih + 18.0;
                section(cv, tr("СЛУШАТЬ В"), x, y, w, None);
                y += 26.0;
                const OROW: f32 = 52.0;
                let grp = R::new(x, y, w, OROW * choices.len() as f32);
                cv.fill_rrect(grp, 16.0, theme::CELL);
                for (i, (id, name, plugged)) in choices.iter().enumerate() {
                    let rr = R::new(x, y + OROW * i as f32, w, OROW);
                    let h = Hit::OutPick(i as u8);
                    let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
                    if hv + pv > 0.001 {
                        cv.push_layer(1.0, Some((grp, 16.0)));
                        cv.fill_rect(rr, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
                        cv.pop_layer();
                    }
                    if i > 0 {
                        row_sep(cv, rr);
                    }
                    // Windows' choice, headphones or a speaker.
                    let low = name.to_lowercase();
                    let well_a = if *plugged { 1.0 } else { 0.45 };
                    if id.is_empty() {
                        widgets::glyph_windows(cv, row_well(cv, rr, gfx::with_a(tint::WINDOWS, tint::WINDOWS.a * well_a)));
                    } else if ["науш", "headphone", "headset", "гарнитур", "earbud", "buds"].iter().any(|k| low.contains(k)) { // no-i18n: device names
                        widgets::glyph_headphones(cv, row_well(cv, rr, gfx::with_a(tint::HEADPHONES, tint::HEADPHONES.a * well_a)));
                    } else {
                        widgets::glyph_speaker(cv, row_well(cv, rr, gfx::with_a(tint::SOUND, tint::SOUND.a * well_a)));
                    }
                    let tx = rr.x + TEXT_X;
                    let tw = rr.right() - 44.0 - tx;
                    let sub = if id.is_empty() {
                        (!state.outputs.default.is_empty()).then(|| tf!("Сейчас: {}", state.outputs.default))
                    } else if !plugged {
                        Some(tr("Не подключено").to_string())
                    } else {
                        None
                    };
                    let tc = if *plugged { theme::TEXT } else { theme::TEXT2 };
                    match &sub {
                        Some(sub) => {
                            cv.text(name, R::new(tx, rr.y + 7.0, tw, 22.0), 15.0, Weight::Regular, tc, Align::Left);
                            cv.text(sub, R::new(tx, rr.y + 27.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
                        }
                        None => cv.text(name, R::new(tx, rr.y, tw, rr.h), 15.0, Weight::Regular, tc, Align::Left),
                    }
                    if *id == state.audio_out {
                        let (cx, cy) = (rr.right() - 26.0, rr.cy());
                        cv.polyline(&[(cx - 6.0, cy), (cx - 1.5, cy + 4.5), (cx + 6.5, cy - 5.0)], theme::ACCENT, 2.2);
                    }
                    if outs_live {
                        ix.hit(rr.intersect(&vp), h);
                    }
                }
                y += grp.h + 10.0;
                let foot = tr("Teams играет в выбранное устройство, пока оно подключено, иначе — как в Windows.");
                let (_, fh) = cv.g.measure(foot, 12.0, Weight::Regular, w - 24.0);
                cv.para(foot, R::new(x + 12.0, y, w - 24.0, fh + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
                cv.pop_transform();
            }
            cv.unclip();

            // ---------------- header (fixed, frosts over content when scrolled)
            let hdr = R::new(card.x, card.y, card.w, HEADER);
            let sc = ramp(scroll, 0.0, 24.0);
            let sc = sc * (1.0 - page);
            cv.fill_rect(hdr, gfx::with_a(theme::BG, 0.0 + 0.92 * sc));
            cv.fill_rect(R::new(hdr.x, hdr.bottom() - 0.75, hdr.w, 0.75), gfx::with_a(theme::SEP, sc));
            ix.hit(hdr, Hit::Header);

            let logo = R::new(card.x + PAD, card.y + 16.0, 28.0, 28.0);
            let small = ramp(scroll, 40.0, 70.0) * (1.0 - page);
            if page < 0.999 {
                cv.push_layer(1.0 - page, None);
                cv.logo(logo, 8.5);
                cv.text("aobs", R::new(logo.right() + 10.0, logo.y, 120.0, 28.0), 15.0, Weight::Semibold, gfx::with_a(theme::TEXT, 1.0 - small / (1.0 - page).max(0.001)), Align::Left);
                cv.pop_layer();
            }
            cv.text(tr("Скрытие окон"), R::new(card.x, card.y + 4.0 * (1.0 - small), card.w, HEADER), 15.0, Weight::Semibold, gfx::with_a(theme::TEXT, small), Align::Center);
            if page > 0.001 {
                // "‹ Назад" in place of the logo.
                let br = R::new(card.x + PAD - 6.0, card.y + 14.0, 96.0, 32.0);
                let bh = ix.hover_v(Hit::Back);
                let bc = gfx::with_a(gfx::mix(theme::ACCENT, theme::TEXT, 0.25 * bh), page);
                cv.polyline(&[(br.x + 14.0, br.cy() - 6.0), (br.x + 8.0, br.cy()), (br.x + 14.0, br.cy() + 6.0)], bc, 2.0);
                cv.text(tr("Назад"), R::new(br.x + 20.0, br.y, 80.0, br.h), 15.0, Weight::Regular, bc, Align::Left);
                if sub_live || how_live || outs_live || pick_live {
                    ix.hit(br, Hit::Back);
                }
                let hr = R::new(card.x, card.y, card.w, HEADER);
                let title = match sub_page {
                    2 => "Несколько мониторов",
                    3 => "Меню в трее",
                    4 => "Девайсы",
                    5 => "Микрофон",
                    6 => "Таскбар",
                    7 => "ИИ-агенты",
                    8 => "Датчики",
                    _ => "Возможности демки",
                };
                let over = match sub_page {
                    4 => pick,
                    6 => tb_first,
                    _ => howto.max(outs),
                };
                if sub_page == 6 {
                    for (t, a) in &tb_titles {
                        cv.text(t, hr, 15.0, Weight::Semibold, gfx::with_a(theme::TEXT, page * a), Align::Center);
                    }
                }
                cv.text(tr(title), hr, 15.0, Weight::Semibold, gfx::with_a(theme::TEXT, page * (1.0 - over)), Align::Center);
                if sub_page == 4 && pick > 0.001 {
                    cv.text(&dev.pick_title(), hr, 15.0, Weight::Semibold, gfx::with_a(theme::TEXT, page * pick), Align::Center);
                }
                cv.text(tr("Настройка Teams"), hr, 15.0, Weight::Semibold, gfx::with_a(theme::TEXT, howto * (1.0 - outs)), Align::Center);
                cv.text(tr("Звук Teams"), hr, 15.0, Weight::Semibold, gfx::with_a(theme::TEXT, outs), Align::Center);
            }

            let cr = R::new(card.right() - PAD - 30.0, card.y + 15.0, 30.0, 30.0);
            let hv = ix.hover_v(Hit::Close);
            let ps = ix.press_v(Hit::Close).max(0.0);
            cv.push_transform(gfx::scale_around(1.0 - 0.08 * ps, cr.cx(), cr.cy(), 0.0, 0.0));
            cv.fill_circle(cr.cx(), cr.cy(), 15.0, rgba(1.0, 1.0, 1.0, 0.08 + 0.07 * hv));
            let (cx, cy, d) = (cr.cx(), cr.cy(), 4.6);
            let xc = gfx::mix(theme::TEXT2, theme::TEXT, hv);
            cv.line(cx - d, cy - d, cx + d, cy + d, xc, 2.0);
            cv.line(cx + d, cy - d, cx - d, cy + d, xc, 2.0);
            cv.pop_transform();
            ix.hit(cr.inset(-4.0, -4.0), Hit::Close);

            if ask > 0.001 {
                primary_dialog(cv, ix, card, ask, ask_live, &ask_name);
            }
            if let (Some(p), true) = (sheet, sheet_t > 0.001) {
                let l = pin_sheet(cv, ix, state, &ed, card, sheet_t, sheet_live, p, sheet_new);
                if sheet_live {
                    layout = l;
                }
            }

            cv.pop_layer(); // card clip
            cv.stroke_rrect(card.inset(0.5, 0.5), RAD - 0.5, theme::HAIRLINE, 1.0);
            cv.end_anim();
        });
        self.content_h = content_h;
        self.sub_content_h = sub_content_h;
        self.dev.pick_h = pick_h;
        self.veil_cells = veil_cells;
        self.notch_cells = notch_cells;
        self.edit_layout = layout;
        self.mic.layout = mic_layout;
        self.tb.layout = tb_layout;
        let vh = self.viewport().h;
        for (l, h) in self.tb.stack.iter_mut().zip(tb_heights) {
            l.content_h = h;
            let max = (h - vh).max(0.0);
            if l.scroll.to > max {
                l.scroll = Anim::new(max, 0.3, 1.0);
            }
        }
        self.ix.end_frame();
        let max = self.max_scroll();
        if self.scroll.to > max {
            self.scroll.set(max);
        }
        let sub_max = (self.sub_content_h - self.viewport().h).max(0.0);
        if self.sub_scroll.to > sub_max {
            // Too far (monitor unplugged, debug jump): back in range at once.
            self.sub_scroll = Anim::new(sub_max, 0.3, 1.0);
            self.dirty = true;
        }
    }
}

impl Row {
    fn new(app: AppInfo, running: bool, on: bool) -> Self {
        Self {
            app,
            running,
            icon: None,
            on: Anim::new(if on { 1.0 } else { 0.0 }, 0.34, 0.78),
            appear: Anim::new(1.0, 0.32, 1.0),
        }
    }
}

/// Notch preview: the top of a chat-like window with notch style `style`
/// (index into NOTCH_STYLES) hanging from its edge, `open` 0..1 (springy)
/// from resting to the opened island. Drawn at 3/4 of the real size.
fn notch_mock(cv: &Canvas, cell: R, style: usize, open: f32) {
    // The window the notch sits on (what you see; viewers see the veil).
    cv.fill_rect(cell, gfx::hex(0x24252b, 1.0));
    // Title bar: the notch hangs over it, as over a real window's top edge.
    cv.fill_rect(R::new(cell.x, cell.y, cell.w, 18.0), gfx::hex(0x3b3c45, 1.0));
    for d in 0..3 {
        cv.fill_circle(cell.right() - 12.0 - d as f32 * 10.0, cell.y + 9.0, 2.2, rgba(1.0, 1.0, 1.0, 0.22));
    }
    let bar = rgba(1.0, 1.0, 1.0, 0.09);
    for (k, len) in [0.62_f32, 0.44, 0.7, 0.36].iter().enumerate() {
        let ry = cell.y + 28.0 + k as f32 * 14.0;
        let mine = k % 2 == 1;
        let bw = (cell.w - 40.0) * len;
        if mine {
            cv.fill_rrect(R::new(cell.right() - 12.0 - bw, ry - 3.5, bw, 7.0), 3.5, gfx::with_a(theme::ACCENT, 0.28));
        } else {
            cv.fill_circle(cell.x + 15.0, ry, 4.5, bar);
            cv.fill_rrect(R::new(cell.x + 25.0, ry - 3.5, bw, 7.0), 3.5, bar);
        }
    }
    if style == 2 {
        return; // no notch
    }

    let k = 0.75;
    let compact = style == 1;
    let (rw, rh) = crate::notch::rest_size(if compact { 1.0 } else { 0.0 }, false);
    let ow = (cell.w - 14.0) / k;
    let w = lerp(rw, ow, open).max(1.0);
    let h = lerp(rh, 50.0, open).max(1.0);
    let cx = cell.cx();
    // `notch_path` draws from y = 0 (the top of the notch's own window).
    cv.push_transform(gfx::scale_around(k, cx, 0.0, 0.0, cell.y));
    let isl = R::new(cx - w * 0.5, 0.0, w, h);
    let o = ramp(h, rh + 4.0, 50.0);
    if o > 0.05 {
        cv.push_layer(o, None);
        cv.shadow(R::new(isl.x + 6.0, isl.y - 10.0, isl.w - 12.0, isl.h + 6.0), isl.h * 0.5, 12.0, 4.0, 0.5);
        cv.pop_layer();
    }
    if let Some(geom) = crate::notch::notch_path(cv, isl) {
        let rest_c = if compact { rgba(0.08, 0.08, 0.1, 0.42) } else { rgba(0.045, 0.045, 0.055, 0.94) };
        cv.fill_path(&geom, gfx::mix(rest_c, rgba(0.035, 0.035, 0.045, 0.985), o));
        let line = lerp(if compact { 0.0 } else { 0.13 }, 0.07, o);
        if line > 0.005 {
            cv.stroke_path(&geom, rgba(1.0, 1.0, 1.0, line), 1.0);
        }
    }
    let tab = 1.0 - ramp(o, 0.0, 0.35);
    if !compact && tab > 0.01 {
        cv.eye(isl.cx(), isl.cy() + 0.5, crate::notch::REST_EYE, 0.55, None, tab);
    }
    let content = ramp(o, 0.5, 1.0);
    if content > 0.01 {
        cv.push_layer(content, Some((isl, isl.h * 0.5)));
        let cy = isl.cy() + 1.0;
        cv.eye(isl.x + 24.0, cy, 22.0, 0.0, None, 1.0);
        let tx = isl.x + 42.0;
        let tw = isl.right() - 16.0 - 30.0 - 10.0 - tx;
        cv.fill_rrect(R::new(tx, cy - 9.0, tw * 0.95, 7.0), 3.5, rgba(1.0, 1.0, 1.0, 0.85));
        cv.fill_rrect(R::new(tx, cy + 3.0, tw * 0.7, 6.0), 3.0, rgba(1.0, 1.0, 1.0, 0.4));
        let bx = isl.right() - 12.0 - 15.0;
        cv.fill_circle(bx, cy, 15.0, rgba(1.0, 1.0, 1.0, 0.13));
        cv.eye(bx, cy + 0.5, 20.0, 1.0, Some([1.0, 1.0, 1.0]), 1.0);
        cv.pop_layer();
    }
    cv.pop_transform();
}

/// A little screen with a play mark (demo features).
fn glyph_screen(cv: &Canvas, r: R) {
    let (cx, cy) = (r.cx(), r.cy() - 1.0);
    cv.stroke_rrect(R::new(cx - 8.0, cy - 6.0, 16.0, 11.0), 2.0, theme::WHITE, 1.6);
    cv.line(cx - 4.0, cy + 8.5, cx + 4.0, cy + 8.5, theme::WHITE, 1.6);
    cv.polyline(&[(cx - 1.8, cy - 3.0), (cx + 2.8, cy - 0.5), (cx - 1.8, cy + 2.0), (cx - 1.8, cy - 3.0)], theme::WHITE, 1.4);
}

/// Two screens side by side on one stand line.
fn glyph_monitors(cv: &Canvas, r: R) {
    let (cx, cy) = (r.cx(), r.cy() - 1.0);
    cv.stroke_rrect(R::new(cx - 9.5, cy - 5.5, 9.0, 9.0), 1.8, theme::WHITE, 1.5);
    cv.stroke_rrect(R::new(cx + 0.5, cy - 5.5, 9.0, 9.0), 1.8, theme::WHITE, 1.5);
    cv.line(cx - 5.0, cy + 7.5, cx + 5.0, cy + 7.5, theme::WHITE, 1.5);
}

/// "Make it primary?": a dialog over the dimmed window. Windows moves the
/// taskbar, the desktop origin and often windows too, so it's asked first.
fn primary_dialog(cv: &Canvas, ix: &mut Interact<Hit>, card: R, t: f32, live: bool, name: &str) {
    cv.fill_rect(card, rgba(0.0, 0.0, 0.0, 0.55 * t));
    if live {
        ix.hit(card, Hit::Card); // nothing under the dialog takes clicks
    }
    let w = card.w - 2.0 * 28.0;
    let pad = 20.0;
    let tw = w - 2.0 * pad;
    let title = tf!("Сделать «{}» основным?", name);
    let body = tr("Сюда переедут таскбар и новые окна. Экраны мигнут, окна могут сдвинуться.");
    let (_, th) = cv.g.measure(&title, 17.0, Weight::Semibold, tw);
    let (_, bh) = cv.g.measure(body, 13.0, Weight::Regular, tw);
    let h = pad + 40.0 + 12.0 + th + 8.0 + bh + 20.0 + 40.0 + pad;
    let r = R::new(card.x + 28.0, card.cy() - h * 0.5, w, h);
    let bounds = R::new(r.x - 26.0, r.y - 26.0, r.w + 52.0, r.h + 60.0); // + shadow
    cv.begin_anim(bounds, lerp(0.94, 1.0, t), r.cx(), r.cy(), 0.0, 0.0, t);
    cv.shadow(r, 22.0, 24.0, 8.0, 0.6);
    cv.fill_rrect(r, 22.0, theme::BG_POP);
    cv.stroke_rrect(r.inset(0.5, 0.5), 21.5, theme::HAIRLINE, 1.0);
    // Warning sign in an orange well.
    let well = R::new(r.x + pad, r.y + pad, 40.0, 40.0);
    cv.fill_rrect(well, 11.0, tint::PERF);
    let (cx, cy) = (well.cx(), well.cy());
    cv.polyline(&[(cx, cy - 9.0), (cx + 9.5, cy + 7.5), (cx - 9.5, cy + 7.5), (cx, cy - 9.0)], theme::WHITE, 1.8);
    cv.line(cx, cy - 3.0, cx, cy + 2.0, theme::WHITE, 1.8);
    cv.fill_circle(cx, cy + 4.8, 1.1, theme::WHITE);
    let mut y = r.y + pad + 40.0 + 12.0;
    cv.para(&title, R::new(r.x + pad, y, tw, th + 4.0), 17.0, Weight::Semibold, theme::TEXT, Align::Left);
    y += th + 8.0;
    cv.para(body, R::new(r.x + pad, y, tw, bh + 4.0), 13.0, Weight::Regular, theme::TEXT2, Align::Left);
    y += bh + 20.0;
    let bh2 = 40.0;
    let half = (tw - 10.0) * 0.5;
    let no = R::new(r.x + pad, y, half, bh2);
    let yes = R::new(no.right() + 10.0, y, half, bh2);
    let (nh, np) = (ix.hover_v(Hit::PrimaryNo), ix.press_v(Hit::PrimaryNo).max(0.0));
    cv.begin_anim(no.inset(-2.0, -2.0), 1.0 - 0.04 * np, no.cx(), no.cy(), 0.0, 0.0, 1.0);
    cv.fill_rrect(no, bh2 * 0.5, rgba(1.0, 1.0, 1.0, lerp(0.08, 0.14, nh)));
    cv.text(tr("Отмена"), no, 14.0, Weight::Regular, theme::TEXT, Align::Center);
    cv.end_anim();
    let (yh, yp) = (ix.hover_v(Hit::PrimaryYes), ix.press_v(Hit::PrimaryYes).max(0.0));
    cv.begin_anim(yes.inset(-2.0, -2.0), 1.0 - 0.04 * yp, yes.cx(), yes.cy(), 0.0, 0.0, 1.0);
    cv.fill_rrect_accent(yes, bh2 * 0.5, 1.0);
    cv.fill_rrect(yes, bh2 * 0.5, rgba(1.0, 1.0, 1.0, 0.10 * yh));
    cv.text(tr("Сделать основным"), yes, 14.0, Weight::Semibold, theme::WHITE, Align::Center);
    cv.end_anim();
    cv.end_anim();
    if live {
        ix.hit(r, Hit::Card);
        ix.hit(no, Hit::PrimaryNo);
        ix.hit(yes, Hit::PrimaryYes);
    }
}

/// Windows Settings → System → Display, where screens are arranged.
fn open_display_settings() {
    use windows::core::w;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), w!("ms-settings:display"), None, None, SW_SHOWNORMAL);
    }
}

/// Subtitle of the "Several monitors" row.
fn monitors_summary(state: &UiState) -> String {
    let n = state.monitors.len();
    let veiled = state.monitors.iter().filter(|m| m.veiled).count();
    match n {
        0 | 1 => tr("Подключён один монитор").to_string(),
        _ if veiled == n => tf!("{} {} · завеса на всех", n, plural(n, "монитор", "монитора", "мониторов")),
        _ if veiled == 0 => tr("Завеса выключена на всех").to_string(),
        _ => tf!("Завеса на {} из {}", veiled, n),
    }
}

/// The "Several monitors" page from `y`: a map of the screens as Windows
/// arranges them, then a veil switch per monitor. Clicking a screen on the
/// map flips its switch too.
#[allow(clippy::too_many_arguments)]
fn monitors_page(
    cv: &Canvas,
    ix: &mut Interact<Hit>,
    state: &UiState,
    on: &[f32],
    cursor_sw: f32,
    edge_sw: f32,
    x: f32,
    y0: f32,
    w: f32,
    vp: R,
    live: bool,
) -> f32 {
    let mut y = y0;
    cv.text(tr("Несколько мониторов"), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
    y += 46.0;
    let intro = tr("Где прятать окна, если экранов несколько.");
    let (_, ih) = cv.g.measure(intro, 13.5, Weight::Regular, w);
    cv.para(intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
    y += ih + 18.0;
    section(cv, tr("ЗАВЕСА НА МОНИТОРАХ"), x, y, w, None);
    y += 26.0;

    // Map: the desktop scaled into a cell, gaps between screens.
    let mons = &state.monitors;
    let map = R::new(x, y, w, 132.0);
    cv.fill_rrect(map, 16.0, theme::CELL);
    if !mons.is_empty() {
        let (l, t) = (mons.iter().map(|m| m.rect.x).min().unwrap_or(0), mons.iter().map(|m| m.rect.y).min().unwrap_or(0));
        let r = mons.iter().map(|m| m.rect.x + m.rect.w).max().unwrap_or(1);
        let b = mons.iter().map(|m| m.rect.y + m.rect.h).max().unwrap_or(1);
        let (dw, dh) = ((r - l).max(1) as f32, (b - t).max(1) as f32);
        let inner = map.inset(22.0, 18.0);
        let k = (inner.w / dw).min(inner.h / dh);
        let ox = inner.x + (inner.w - dw * k) * 0.5;
        let oy = inner.y + (inner.h - dh * k) * 0.5;
        for (i, m) in mons.iter().enumerate() {
            let v = on.get(i).copied().unwrap_or(if m.veiled { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
            let h = Hit::MonVeil(i as u8);
            let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
            let sr = R::new(ox + (m.rect.x - l) as f32 * k, oy + (m.rect.y - t) as f32 * k, m.rect.w as f32 * k, m.rect.h as f32 * k)
                .inset(2.5, 2.5);
            cv.begin_anim(sr.inset(-2.0, -2.0), 1.0 + 0.02 * hv - 0.04 * pv, sr.cx(), sr.cy(), 0.0, 0.0, 1.0);
            // Veiled: the accent mist; free: a plain dark screen.
            cv.fill_rrect(sr, 6.0, gfx::mix(rgba(1.0, 1.0, 1.0, 0.05), gfx::with_a(theme::ACCENT, 0.30), v));
            cv.fill_rrect(sr, 6.0, rgba(1.0, 1.0, 1.0, 0.05 * hv));
            cv.stroke_rrect(sr.inset(0.5, 0.5), 5.5, gfx::mix(rgba(1.0, 1.0, 1.0, 0.22), gfx::with_a(theme::ACCENT, 0.9), v), 1.2);
            if m.primary {
                // Taskbar.
                cv.fill_rect(R::new(sr.x + 1.0, sr.bottom() - 5.0, sr.w - 2.0, 4.0), rgba(1.0, 1.0, 1.0, 0.16));
            }
            cv.text(&(i + 1).to_string(), R::new(sr.x, sr.cy() - 17.0, sr.w, 22.0), 17.0, Weight::Semibold, theme::TEXT, Align::Center);
            let tag = tr(if v > 0.5 { "завеса" } else { "видно" });
            cv.text(tag, R::new(sr.x, sr.cy() + 4.0, sr.w, 16.0), 11.0, Weight::Regular, theme::TEXT2, Align::Center);
            cv.end_anim();
            if live {
                ix.hit(sr.intersect(&vp), h);
            }
        }
    }
    y += map.h + 8.0;

    // A link to Windows' own arrangement page, styled as a hyperlink.
    {
        let label = tr("Расположить экраны в Windows ↗");
        let lw = cv.measure(label, 13.0, Weight::Regular);
        let lr = R::new(x + 12.0, y, lw, 20.0);
        let hv = ix.hover_v(Hit::WinDisplay);
        let pv = ix.press_v(Hit::WinDisplay).max(0.0);
        let c = gfx::with_a(theme::ACCENT, 1.0 - 0.25 * pv);
        cv.text(label, lr, 13.0, Weight::Regular, c, Align::Left);
        // Underline shows on hover, like a web link.
        if hv > 0.001 {
            cv.fill_rect(R::new(lr.x, lr.bottom() - 2.0, lw, 1.0), gfx::with_a(theme::ACCENT, hv));
        }
        if live {
            ix.hit(lr.inset(-4.0, -2.0).intersect(&vp), Hit::WinDisplay);
        }
        y += 20.0 + 10.0;
    }

    // A switch per monitor.
    let grp = R::new(x, y, w, ROW * mons.len().max(1) as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    if mons.is_empty() {
        cv.text(tr("Не вижу мониторов"), grp, 14.0, Weight::Regular, theme::TEXT2, Align::Center);
    }
    for (i, m) in mons.iter().enumerate() {
        let rr = R::new(x, y + ROW * i as f32, w, ROW);
        let h = Hit::MonVeil(i as u8);
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        if hv + pv > 0.001 {
            cv.push_layer(1.0, Some((grp, 16.0)));
            cv.fill_rect(rr, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
            cv.pop_layer();
        }
        if i > 0 {
            row_sep(cv, rr);
        }
        widgets::glyph_monitor_n(cv, row_well(cv, rr, tint::MONITORS), i + 1);
        let tx = rr.x + TEXT_X;
        let tw = rr.right() - SWITCH_W - PIN_ROOM - tx;
        cv.text(&m.name, R::new(tx, rr.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
        let size = format!("{} × {}", m.rect.w, m.rect.h);
        let sub = match (m.primary, m.veiled) {
            (true, true) => tf!("Основной · {}", size),
            (false, true) => size,
            (true, false) => tf!("Основной · {} · окна видно", size),
            (false, false) => tf!("{} · окна видно", size),
        };
        cv.text(&sub, R::new(tx, rr.y + 31.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
        let v = on.get(i).copied().unwrap_or(if m.veiled { 1.0 } else { 0.0 });
        draw_switch(cv, rr.right() - SWITCH_W - 16.0, rr.cy(), v, pv, false);
        if live {
            ix.hit(rr.intersect(&vp), h);
        }
        pin_btn(cv, ix, rr, h, Pin::mon(&m.id), state, vp, live);
    }
    y += grp.h + 10.0;
    let foot = tr("Без завесы монитор показывает окна как есть. Окно на стыке — под завесой.");
    let (_, fh) = cv.g.measure(foot, 12.0, Weight::Regular, w - 24.0);
    cv.para(foot, R::new(x + 12.0, y, w - 24.0, fh + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
    y += fh + 26.0;

    // Cursor crossing at the real height + the rulers to set it up.
    let many = mons.len() >= 2;
    section(cv, tr("ПЕРЕХОД КУРСОРА"), x, y, w, None);
    y += 26.0;
    let grp = R::new(x, y, w, ROW * 3.0);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    cv.push_layer(if many { 1.0 } else { 0.45 }, None);
    let row_hover = |cv: &Canvas, ix: &Interact<Hit>, r: R, h: Hit| {
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        if many && hv + pv > 0.001 {
            cv.push_layer(1.0, Some((grp, 16.0)));
            cv.fill_rect(r, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
            cv.pop_layer();
        }
    };
    let cr = R::new(x, y, w, ROW);
    row_hover(cv, ix, cr, Hit::Cursor);
    widgets::glyph_cursor(cv, row_well(cv, cr, tint::CURSOR));
    let tx = cr.x + TEXT_X;
    let tw = cr.right() - SWITCH_W - PIN_ROOM - tx;
    cv.text(tr("Ровный переход курсора"), R::new(tx, cr.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
    let csub = tr(if many { "На ту же высоту, что и в жизни" } else { "Нужно два монитора и больше" });
    cv.text(csub, R::new(tx, cr.y + 31.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
    draw_switch(cv, cr.right() - SWITCH_W - 16.0, cr.cy(), cursor_sw, ix.press_v(Hit::Cursor).max(0.0), false);
    let er = R::new(x, y + ROW, w, ROW);
    row_sep(cv, er);
    row_hover(cv, ix, er, Hit::CursorEdge);
    widgets::glyph_edge(cv, row_well(cv, er, tint::EDGE));
    let tx = er.x + TEXT_X;
    let tw = er.right() - SWITCH_W - PIN_ROOM - tx;
    cv.text(tr("Упор между экранами"), R::new(tx, er.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
    cv.text(tr("Чтобы перейти, надави сильнее"), R::new(tx, er.y + 31.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
    draw_switch(cv, er.right() - SWITCH_W - 16.0, er.cy(), edge_sw, ix.press_v(Hit::CursorEdge).max(0.0), false);
    let ar = R::new(x, y + ROW * 2.0, w, ROW);
    row_sep(cv, ar);
    row_hover(cv, ix, ar, Hit::AlignOpen);
    widgets::glyph_ruler(cv, row_well(cv, ar, tint::RULER));
    let tx = ar.x + TEXT_X;
    let tw = ar.right() - SWITCH_W - PIN_ROOM - tx;
    cv.text(tr("Выровнять по линейкам"), R::new(tx, ar.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
    let unknown = mons.iter().any(|m| !m.mm_known);
    let asub = tr(if unknown { "Линейки на всех экранах · размер одного примерный" } else { "Линейки в миллиметрах на всех экранах" });
    cv.text(asub, R::new(tx, ar.y + 31.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
    draw_chevron(cv, ar.right() - 24.0, ar.cy(), theme::TEXT3);
    cv.pop_layer();
    if live {
        ix.hit(cr.intersect(&vp), Hit::Cursor);
        ix.hit(er.intersect(&vp), Hit::CursorEdge);
        ix.hit(ar.intersect(&vp), Hit::AlignOpen);
    }
    // Pinnable even with one monitor (it's dimmed in the tray until then).
    pin_btn(cv, ix, cr, Hit::Cursor, Pin::Cursor, state, vp, live);
    pin_btn(cv, ix, er, Hit::CursorEdge, Pin::Edge, state, vp, live);
    pin_btn(cv, ix, ar, Hit::AlignOpen, Pin::Align, state, vp, live);
    y += grp.h + 10.0;
    let foot = tr("Курсор переходит между экранами разного размера на ту же высоту. Линейками один раз покажи, как стоят мониторы.");
    let (_, fh) = cv.g.measure(foot, 12.0, Weight::Regular, w - 24.0);
    cv.para(foot, R::new(x + 12.0, y, w - 24.0, fh + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
    y += fh + 26.0;

    // Primary monitor.
    section(cv, tr("ОСНОВНОЙ МОНИТОР"), x, y, w, None);
    y += 26.0;
    const PROW: f32 = ROW;
    let grp = R::new(x, y, w, PROW * mons.len().max(1) as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    for (i, m) in mons.iter().enumerate() {
        let rr = R::new(x, y + PROW * i as f32, w, PROW);
        let h = Hit::Primary(i as u8);
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        if hv + pv > 0.001 {
            cv.push_layer(1.0, Some((grp, 16.0)));
            cv.fill_rect(rr, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
            cv.pop_layer();
        }
        if i > 0 {
            row_sep(cv, rr);
        }
        widgets::glyph_monitor_n(cv, row_well(cv, rr, tint::MONITORS), i + 1);
        let tx = rr.x + TEXT_X;
        cv.text(&m.name, R::new(tx, rr.y, rr.right() - 44.0 - tx, rr.h), 15.0, Weight::Regular, theme::TEXT, Align::Left);
        if m.primary {
            let (cx, cy) = (rr.right() - 26.0, rr.cy());
            cv.polyline(&[(cx - 6.0, cy), (cx - 1.5, cy + 4.5), (cx + 6.5, cy - 5.0)], theme::ACCENT, 2.2);
        }
        if live {
            ix.hit(rr.intersect(&vp), h);
        }
    }
    y += grp.h + 10.0;
    let foot = tr("Тут таскбар и новые окна. Экраны мигнут.");
    let (_, fh) = cv.g.measure(foot, 12.0, Weight::Regular, w - 24.0);
    cv.para(foot, R::new(x + 12.0, y, w - 24.0, fh + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
    y + fh + 4.0
}

/// The output picker's rows: (id, name, plugged in). First "as in Windows"
/// (id ""), then every real output; a picked one that's unplugged stays
/// listed so the choice is visible.
fn out_choices(state: &UiState) -> Vec<(String, String, bool)> {
    let mut v = vec![(String::new(), tr("Как в Windows").to_string(), true)];
    v.extend(state.outputs.list.iter().map(|(id, n)| (id.clone(), n.clone(), true)));
    let listed = state.outputs.list.iter().any(|(id, _)| *id == state.audio_out);
    if !state.audio_out.is_empty() && !listed && !state.outputs.list.is_empty() {
        let name = if state.audio_out_name.is_empty() { tr("Выбранное устройство") } else { &state.audio_out_name };
        v.push((state.audio_out.clone(), name.to_string(), false));
    }
    v
}

/// Subtitle of the "Hear Teams on" row: (text, is a warning).
fn out_summary(state: &UiState) -> (String, bool) {
    let def = &state.outputs.default;
    if state.audio_out.is_empty() {
        return if def.is_empty() { (tr("Как в Windows").into(), false) } else { (tf!("Как в Windows · {}", def), false) };
    }
    if let Some((_, name)) = state.outputs.list.iter().find(|(id, _)| *id == state.audio_out) {
        return (name.clone(), false);
    }
    if state.outputs.list.is_empty() {
        // Not looked up yet.
        return (state.audio_out_name.clone(), false);
    }
    // Long device names get cut: the news goes first.
    (tf!("Не подключено — играю в {}", def), true)
}

/// What of the audio state the settings window shows (repaint when it changes).
fn audio_key(state: &UiState) -> (Option<AudioStatus>, Option<bool>, bool, bool) {
    (state.audio, state.cable, state.teams_bypass, state.removing)
}

/// Teams' icon in `r`; until it's loaded (or without Teams installed) a
/// stand-in in Teams' indigo with a "T".
fn teams_glyph(cv: &Canvas, r: R, icon: Option<&ID2D1Bitmap1>) {
    match icon {
        Some(b) => cv.image(b, r, 1.0),
        None => {
            cv.fill_rrect(r, r.w * 0.28, gfx::hex(0x5b5fc7, 1.0));
            cv.text("T", r, r.w * 0.55, Weight::Bold, theme::WHITE, Align::Center);
        }
    }
}

/// Numbered step marker: accent disc with a white digit.
fn step_badge(cv: &Canvas, cx: f32, cy: f32, n: usize) {
    cv.fill_circle_accent(cx, cy, 10.0, 1.0);
    cv.text(&n.to_string(), R::new(cx - 10.0, cy - 10.0, 20.0, 20.0), 11.5, Weight::Bold, theme::WHITE, Align::Center);
}

/// The new Teams' Settings → Devices page, drawn small, with the three
/// places to click marked 1-2-3 and the speaker box breathing. `t` seconds.
fn teams_mock(cv: &Canvas, r: R, t: f32, icon: Option<&ID2D1Bitmap1>) {
    let ink = |a: f32| rgba(1.0, 1.0, 1.0, a);
    let pulse = 0.5 - 0.5 * (t * std::f32::consts::TAU / 1.6).cos(); // 0..1, 1.6 s
    cv.push_layer(1.0, Some((r, 14.0)));
    cv.fill_rect(r, gfx::hex(0x1f1f1f, 1.0));

    // Title bar: Teams' icon and name, search, "…" and the avatar (step 1).
    let top = R::new(r.x, r.y, r.w, 26.0);
    cv.fill_rect(top, gfx::hex(0x141414, 1.0));
    teams_glyph(cv, R::new(r.x + 8.0, top.cy() - 7.0, 14.0, 14.0), icon);
    cv.text("Teams", R::new(r.x + 27.0, top.y, 60.0, top.h), 8.5, Weight::Semibold, ink(0.85), Align::Left);
    cv.fill_rrect(R::new(r.x + 120.0, top.y + 5.0, r.w - 240.0, 16.0), 5.0, ink(0.07));
    cv.text(tr("Поиск"), R::new(r.x + 130.0, top.y + 5.0, 80.0, 16.0), 8.5, Weight::Regular, ink(0.35), Align::Left);
    let av = (r.right() - 16.0, top.cy());
    cv.fill_circle(av.0, av.1, 7.5, gfx::hex(0x6264a7, 1.0));
    let dots = (av.0 - 22.0, top.cy());
    cv.fill_circle(dots.0, dots.1, 9.5, gfx::with_a(theme::ACCENT, 0.18 + 0.12 * pulse));
    for k in -1..=1 {
        cv.fill_circle(dots.0 + k as f32 * 3.6, dots.1, 1.2, ink(0.9));
    }
    step_badge(cv, dots.0 - 20.0, dots.1, 1);

    // App rail.
    let body_y = top.bottom();
    let rail = R::new(r.x, body_y, 24.0, r.bottom() - body_y);
    cv.fill_rect(rail, gfx::hex(0x181818, 1.0));
    for k in 0..5 {
        cv.stroke_rrect(R::new(rail.cx() - 5.0, rail.y + 12.0 + k as f32 * 22.0, 10.0, 10.0), 3.0, ink(0.28), 1.1);
    }

    // Settings list (step 2: "Устройства").
    let list = R::new(rail.right(), body_y, 128.0, rail.h);
    cv.text(tr("Параметры"), R::new(list.x + 10.0, list.y + 6.0, list.w, 18.0), 11.0, Weight::Bold, ink(0.95), Align::Left);
    cv.fill_rrect(R::new(list.x + 8.0, list.y + 28.0, list.w - 16.0, 15.0), 3.0, ink(0.07));
    cv.text(tr("Найти в параметрах"), R::new(list.x + 13.0, list.y + 28.0, list.w, 15.0), 7.5, Weight::Regular, ink(0.38), Align::Left);
    let items = ["Общая", "Оформление", "Уведомления и действия", "Конфиденциальность", "Устройства", "Звонки"];
    for (k, name) in items.iter().enumerate() {
        let ir = R::new(list.x + 6.0, list.y + 50.0 + k as f32 * 20.0, list.w - 12.0, 18.0);
        let sel = *name == "Устройства";
        if sel {
            cv.fill_rrect(ir, 4.0, ink(0.10));
            cv.stroke_rrect(ir.inset(-1.5, -1.5), 5.5, gfx::with_a(theme::ACCENT, 0.45 + 0.4 * pulse), 1.4);
            // Headset glyph.
            let (gx, gy) = (ir.x + 10.0, ir.cy() + 1.0);
            cv.arc(gx, gy, 4.2, 180.0, 360.0, gfx::hex(0x9ea2ff, 1.0), 1.2);
            cv.fill_rrect(R::new(gx - 5.0, gy - 0.5, 2.2, 4.0), 1.0, gfx::hex(0x9ea2ff, 1.0));
            cv.fill_rrect(R::new(gx + 2.8, gy - 0.5, 2.2, 4.0), 1.0, gfx::hex(0x9ea2ff, 1.0));
        } else {
            cv.stroke_rrect(R::new(ir.x + 6.0, ir.cy() - 3.5, 7.0, 7.0), 2.0, ink(0.45), 1.0);
        }
        let c = if sel { ink(0.95) } else { ink(0.72) };
        let wt = if sel { Weight::Semibold } else { Weight::Regular };
        cv.text(tr(name), R::new(ir.x + 20.0, ir.y, ir.w - 20.0, ir.h), 8.5, wt, c, Align::Left);
        if sel {
            step_badge(cv, ir.right() - 4.0, ir.cy(), 2);
        }
    }
    cv.fill_rect(R::new(list.right(), body_y, 0.75, rail.h), ink(0.08));

    // Devices page (step 3: the speaker box).
    let page = R::new(list.right() + 12.0, body_y, r.right() - list.right() - 24.0, rail.h);
    cv.text(tr("Устройства"), R::new(page.x, page.y + 6.0, page.w, 18.0), 11.0, Weight::Bold, ink(0.95), Align::Left);
    cv.fill_rect(R::new(list.right(), page.y + 30.0, r.right() - list.right(), 0.75), ink(0.08));
    cv.text(tr("Звук"), R::new(page.x, page.y + 36.0, page.w, 14.0), 8.5, Weight::Bold, ink(0.9), Align::Left);
    let box_ = R::new(page.x, page.y + 54.0, page.w, rail.h - 62.0);
    cv.fill_rrect(box_, 6.0, gfx::hex(0x292929, 1.0));
    cv.stroke_rrect(box_.inset(0.5, 0.5), 6.0, ink(0.10), 1.0);
    let bx = box_.x + 10.0;
    cv.text(tr("Параметры звука"), R::new(bx, box_.y + 6.0, box_.w, 14.0), 8.5, Weight::Regular, ink(0.9), Align::Left);
    cv.text(tr("Динамик"), R::new(bx, box_.y + 24.0, box_.w, 12.0), 8.0, Weight::Regular, ink(0.8), Align::Left);
    let dd_w = box_.w - 20.0;
    let speaker = R::new(bx, box_.y + 38.0, dd_w, 20.0);
    cv.fill_rrect(speaker, 4.0, gfx::hex(0x1f1f1f, 1.0));
    cv.stroke_rrect(speaker.inset(-2.0 - 1.5 * pulse, -2.0 - 1.5 * pulse), 6.0 + 1.5 * pulse, gfx::with_a(theme::ACCENT, 0.35 + 0.5 * pulse), 1.6);
    cv.stroke_rrect(speaker.inset(0.5, 0.5), 4.0, ink(0.22), 1.0);
    cv.text("CABLE Input (VB-Audio Virtual Cable)", R::new(speaker.x + 8.0, speaker.y, speaker.w - 26.0, speaker.h), 8.5, Weight::Semibold, ink(0.95), Align::Left);
    let (cx, cy) = (speaker.right() - 11.0, speaker.cy());
    cv.polyline(&[(cx - 3.5, cy - 1.8), (cx, cy + 1.8), (cx + 3.5, cy - 1.8)], ink(0.7), 1.1);
    step_badge(cv, speaker.right() + 1.0, speaker.y - 1.0, 3);
    cv.text(tr("Микрофон"), R::new(bx, speaker.bottom() + 8.0, box_.w, 12.0), 8.0, Weight::Regular, ink(0.55), Align::Left);
    let mic = R::new(bx, speaker.bottom() + 22.0, dd_w, 20.0);
    cv.stroke_rrect(mic.inset(0.5, 0.5), 4.0, ink(0.12), 1.0);
    cv.text(tr("Микрофон (твоя гарнитура)"), R::new(mic.x + 8.0, mic.y, mic.w - 26.0, mic.h), 8.5, Weight::Regular, ink(0.5), Align::Left);
    cv.pop_layer();
    cv.stroke_rrect(r.inset(0.5, 0.5), 13.5, ink(0.10), 1.0);
}

fn section(cv: &Canvas, title: &str, x: f32, y: f32, w: f32, right: Option<&str>) {
    cv.text(title, R::new(x + 14.0, y, w - 28.0, 18.0), 12.0, Weight::Semibold, theme::TEXT3, Align::Left);
    if let Some(r) = right {
        cv.text(r, R::new(x + 14.0, y, w - 28.0, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Right);
    }
}

// ------------------------------------------------------------ tray pins --

/// Spring of a pin row opening / collapsing (response, damping).
const PIN_VIS: (f32, f32) = (0.34, 0.92);

/// Room right of a row's text for the switch and the pin button.
const PIN_ROOM: f32 = 16.0 + 6.0 + 28.0 + 6.0;

/// The "pin to tray" button just left of a row's switch.
#[allow(clippy::too_many_arguments)]
fn pin_btn(cv: &Canvas, ix: &mut Interact<Hit>, row: R, row_hit: Hit, p: Pin, state: &UiState, vp: R, live: bool) {
    let h = Hit::PinBtn(p);
    let pinned = state.pins.contains(&p);
    // Over the row or the button itself: the two hovers hand over smoothly.
    let near = (ix.hover_v(row_hit) + ix.hover_v(h)).min(1.0);
    let r = pins::pin_button(cv, row.right() - SWITCH_W - 16.0 - 6.0, row.cy(), pinned, ix.hover_v(h), ix.press_v(h), near);
    if live {
        ix.hit(r.inset(-3.0, -3.0).intersect(&vp), h);
    }
}

/// What the tray menu editor draws: the draft, each pin's slot, the
/// dragged row (pin, top y) and each switch's value (by `Pin::index`).
struct EdArgs<'a> {
    draft: &'a [Pin],
    pos: &'a HashMap<Pin, f32>,
    drag: Option<(Pin, f32)>,
    vals: &'a HashMap<Pin, f32>,
    /// Each pin's presence 0..1 (missing: 1 if in the draft, else 0).
    vis: &'a HashMap<Pin, f32>,
    /// Unpinned rows still collapsing.
    leaving: &'a [Pin],
}

impl EdArgs<'_> {
    fn vis(&self, p: Pin) -> f32 {
        self.vis.get(&p).copied().unwrap_or(if self.draft.contains(&p) { 1.0 } else { 0.0 }).clamp(0.0, 1.0)
    }

    /// Rows the pins take up right now (fractional while one opens or closes).
    fn count(&self) -> f32 {
        self.draft.iter().chain(self.leaving).map(|p| self.vis(*p)).sum()
    }
}

#[allow(clippy::too_many_arguments)]
fn edit(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, ed: &EdArgs, x: f32, y: f32, rh: f32, fresh: Option<Pin>, live: bool) -> (f32, EditLayout) {
    let pos = |p: Pin| ed.pos.get(&p).copied().unwrap_or(0.0);
    let vals = |p: Pin| ed.vals.get(&p).copied().unwrap_or(if p.value(state) { 1.0 } else { 0.0 });
    let vis = |p: Pin| ed.vis(p);
    let rows = pins::EditRows { pins: ed.draft, leaving: ed.leaving, pos: &pos, vis: &vis, count: ed.count() };
    pins::editor(cv, ix, Hit::Edit, live, x, y, rh, &rows, ed.drag, fresh, &vals, state)
}

/// Subtitle of the "Pinned" row.
fn pins_summary(state: &UiState) -> String {
    let pins = &state.pins;
    match pins.len() {
        0 => tr("Ничего не закреплено").into(),
        1 => pins[0].label(state),
        n => tf!("{} и ещё {}", pins[0].label(state), n - 1),
    }
}

/// The "Tray menu" page from `y0`: the menu as it is (drag to reorder, ⊖
/// to unpin), then the switches that can still be pinned.
#[allow(clippy::too_many_arguments)]
fn tray_page(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, ed: &EdArgs, x: f32, y0: f32, w: f32, vp: R, live: bool) -> (f32, EditLayout) {
    let mut y = y0;
    cv.text(tr("Меню в трее"), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
    y += 46.0;
    let intro = tr("Что открывается по клику на значок в трее.");
    let (_, ih) = cv.g.measure(intro, 13.5, Weight::Regular, w);
    cv.para(intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
    y += ih + 18.0;
    section(cv, tr("ЗАКРЕПЛЕНО"), x, y, w, None);
    y += 26.0;
    let (eh, layout) = edit(cv, ix, state, ed, x + (w - pins::POP_W) * 0.5, y, pins::POP_ROW, None, live);
    y += eh + 10.0;
    let foot = tr("Перетащи строку, чтобы поменять порядок.");
    let (_, fh) = cv.g.measure(foot, 12.0, Weight::Regular, w - 24.0);
    cv.para(foot, R::new(x + 12.0, y, w - 24.0, fh + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
    y += fh + 26.0;

    section(cv, tr("МОЖНО ЗАКРЕПИТЬ"), x, y, w, None);
    y += 26.0;
    // The fixed switches and, with several screens, each monitor's veil.
    // Apps are pinned from their own rows (there are too many to list).
    let mut rest: Vec<Pin> = Pin::STATIC.into_iter().filter(|p| p.shown(state)).collect();
    if state.monitors.len() >= 2 {
        rest.extend(state.monitors.iter().map(|m| Pin::mon(&m.id)));
    }
    // Load and temperatures, the charge of each device that reports one.
    rest.extend(crate::sysstats::Stat::ALL.into_iter().map(Pin::stat));
    rest.extend(state.devices.iter().filter(|d| d.battery.is_some()).map(|d| Pin::bat(&d.id)));
    // Mice that keep their settings in their own memory.
    rest.extend(state.devices.iter().filter(|d| d.onboard).map(|d| Pin::mem(&d.id)));
    // Each row is as tall as the pin is absent from the menu: pinning one
    // collapses it here while it opens up there, and back.
    let slots: Vec<(Pin, f32)> = rest.iter().map(|p| (*p, 1.0 - ed.vis(*p))).filter(|(_, k)| *k > 0.002).collect();
    let total: f32 = slots.iter().map(|(_, k)| k).sum();
    let grp = R::new(x, y, w, ROW * total.max(1.0));
    cv.fill_rrect(grp, 16.0, theme::CELL);
    let empty = (1.0 - total).clamp(0.0, 1.0);
    if empty > 0.01 {
        cv.push_layer(empty, None);
        cv.text(tr("Всё уже закреплено"), grp, 14.0, Weight::Regular, theme::TEXT2, Align::Center);
        cv.pop_layer();
    }
    let mut sy = y;
    for (p, k) in slots {
        let slot = R::new(x, sy, w, ROW * k);
        sy += slot.h;
        // The row stays full size, centred in its shrinking slot, and fades
        // and shrinks a little as it goes.
        let rr = R::new(x, slot.cy() - ROW * 0.5, w, ROW);
        let fade = ramp(k, 0.25, 1.0);
        let h = Hit::PinAdd(p);
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        cv.push_layer(1.0, Some((slot.intersect(&grp), 0.0)));
        if hv + pv > 0.001 {
            cv.push_layer(fade, Some((grp, 16.0)));
            cv.fill_rect(rr, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
            cv.pop_layer();
        }
        if slot.y > grp.y + 0.5 {
            cv.push_layer(k.clamp(0.0, 1.0), None);
            row_sep(cv, slot);
            cv.pop_layer();
        }
        cv.push_layer(fade, None);
        cv.push_transform(gfx::scale_around(lerp(0.94, 1.0, k), rr.cx(), rr.cy(), 0.0, 0.0));
        p.draw_icon(cv, R::new(rr.x + widgets::ICON_X, rr.cy() - 14.0, 28.0, 28.0), state);
        let tx = rr.x + TEXT_X;
        let tw = rr.right() - 56.0 - tx;
        let label = p.label(state);
        if p.available(state) {
            cv.text(&label, R::new(tx, rr.y, tw, rr.h), 15.0, Weight::Regular, theme::TEXT, Align::Left);
        } else {
            cv.text(&label, R::new(tx, rr.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
            cv.text(p.why_not(), R::new(tx, rr.y + 31.0, tw, 18.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
        }
        // Green "+" (iOS: add to Control Center).
        let (cx, cy) = (rr.right() - 16.0 - 11.0, rr.cy());
        cv.push_transform(gfx::scale_around(1.0 - 0.08 * pv, cx, cy, 0.0, 0.0));
        cv.fill_circle(cx, cy, 11.0, gfx::mix(gfx::hex(0x30d158, 1.0), gfx::hex(0x4ade6f, 1.0), hv));
        cv.line(cx - 5.0, cy, cx + 5.0, cy, theme::WHITE, 2.0);
        cv.line(cx, cy - 5.0, cx, cy + 5.0, theme::WHITE, 2.0);
        cv.pop_transform();
        cv.pop_transform();
        cv.pop_layer();
        cv.pop_layer();
        // Only rows that are staying take clicks.
        if live && !ed.draft.contains(&p) {
            ix.hit(slot.intersect(&vp), h);
        }
    }
    y += grp.h + 10.0;
    let foot = tr("Приложения закрепляются кнопкой в их строке.");
    let (_, fh) = cv.g.measure(foot, 12.0, Weight::Regular, w - 24.0);
    cv.para(foot, R::new(x + 12.0, y, w - 24.0, fh + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
    (y + fh + 4.0, layout)
}

/// The pin sheet over the dimmed window: the tray menu as it would be with
/// `p`, editable, then cancel / pin. `t` 0..1.
#[allow(clippy::too_many_arguments)]
fn pin_sheet(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, ed: &EdArgs, card: R, t: f32, live: bool, p: Pin, new: bool) -> EditLayout {
    cv.fill_rect(card, rgba(0.0, 0.0, 0.0, 0.55 * t));
    let w = card.w - 2.0 * 20.0;
    let pad = 20.0;
    let tw = w - 2.0 * pad;
    let title = tr(if new { "Закрепить в трее?" } else { "Меню в трее" });
    let body = tr(if new { "Так будет в меню трея. Строки можно перетаскивать." } else { "Перетащи строку, чтобы поменять порядок." });
    let (_, th) = cv.g.measure(title, 17.0, Weight::Semibold, tw);
    let (_, bh) = cv.g.measure(body, 13.0, Weight::Regular, tw);
    // Rows shrink a little when the window is short.
    let rows = ed.count() + 2.0;
    let fixed = pad + th + 6.0 + bh + 16.0 + 24.0 + 18.0 + 40.0 + pad;
    let rh = ((card.h - 32.0 - fixed) / rows).clamp(34.0, pins::POP_ROW);
    let h = fixed + rh * rows;
    let r = R::new(card.x + 20.0, (card.cy() - h * 0.5).max(card.y + 16.0), w, h);
    if live {
        ix.hit(card, Hit::Card); // nothing under the sheet takes clicks
        ix.hit(r, Hit::Card);
    }
    let bounds = R::new(r.x - 26.0, r.y - 26.0, r.w + 52.0, r.h + 60.0); // + shadow
    cv.begin_anim(bounds, lerp(0.96, 1.0, t), r.cx(), r.cy(), 0.0, (1.0 - t) * 24.0, t);
    cv.shadow(r, 22.0, 24.0, 8.0, 0.6);
    cv.fill_rrect(r, 22.0, theme::BG);
    cv.stroke_rrect(r.inset(0.5, 0.5), 21.5, theme::HAIRLINE, 1.0);
    let mut y = r.y + pad;
    cv.para(title, R::new(r.x + pad, y, tw, th + 4.0), 17.0, Weight::Semibold, theme::TEXT, Align::Left);
    y += th + 6.0;
    cv.para(body, R::new(r.x + pad, y, tw, bh + 4.0), 13.0, Weight::Regular, theme::TEXT2, Align::Left);
    y += bh + 16.0;
    let (eh, layout) = edit(cv, ix, state, ed, r.cx() - pins::POP_W * 0.5, y, rh, Some(p), live);
    y += eh + 18.0;
    let bh2 = 40.0;
    let half = (tw - 10.0) * 0.5;
    let no = R::new(r.x + pad, y, half, bh2);
    let yes = R::new(no.right() + 10.0, y, half, bh2);
    let (nh, np) = (ix.hover_v(Hit::SheetCancel), ix.press_v(Hit::SheetCancel).max(0.0));
    cv.begin_anim(no.inset(-2.0, -2.0), 1.0 - 0.04 * np, no.cx(), no.cy(), 0.0, 0.0, 1.0);
    cv.fill_rrect(no, bh2 * 0.5, rgba(1.0, 1.0, 1.0, lerp(0.08, 0.14, nh)));
    cv.text(tr("Отмена"), no, 14.0, Weight::Regular, theme::TEXT, Align::Center);
    cv.end_anim();
    let (yh, yp) = (ix.hover_v(Hit::SheetOk), ix.press_v(Hit::SheetOk).max(0.0));
    cv.begin_anim(yes.inset(-2.0, -2.0), 1.0 - 0.04 * yp, yes.cx(), yes.cy(), 0.0, 0.0, 1.0);
    cv.fill_rrect_accent(yes, bh2 * 0.5, 1.0);
    cv.fill_rrect(yes, bh2 * 0.5, rgba(1.0, 1.0, 1.0, 0.10 * yh));
    cv.text(tr(if new { "Закрепить" } else { "Готово" }), yes, 14.0, Weight::Semibold, theme::WHITE, Align::Center);
    cv.end_anim();
    cv.end_anim();
    if live {
        ix.hit(no, Hit::SheetCancel);
        ix.hit(yes, Hit::SheetOk);
    }
    layout
}
