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
use crate::i18n::tr;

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
    /// Start as admin (keys reach admin windows).
    Admin,
    Audio,
    Cursor,
    /// Hold the cursor at the edge between monitors.
    Edge,
    /// Open the ruler alignment (a button, not a switch).
    Align,
    /// Switch to the next device profile (a button showing the current one).
    Profile,
    /// Profiles switch with the app in front.
    AutoProfile,
    /// Save the profile to a file / add one from a file (buttons).
    ExportProfile,
    ImportProfile,
    /// Hide this app (lower-case exe).
    App(Sym),
    /// Veil on this monitor (`MonitorRow::id`).
    Mon(Sym),
    /// A device's charge, shown not switched (`Device::id`).
    Bat(Sym),
    /// A mouse keeps its settings in its own memory (`Device::id`).
    Mem(Sym),
    /// Microphone effects on/off, noise suppression, voice (pitch at its
    /// last value or off), bad connection, hear yourself.
    MicFx,
    Denoise,
    Pitch,
    Glitch,
    Listen,
    /// aobs paints the taskbar.
    Taskbar,
    /// A taskbar situation has its own look (`taskbar::STATES` index).
    TbState(u8),
    /// That situation's "show desktop" sliver (10) / top line (11).
    TbPeek(u8),
    TbLine(u8),
    /// An AI agent's hooks (questions and answers in the agent notch).
    AgentClaude,
    AgentCodex,
    /// Agents' questions are answered in the notch.
    AgentAnswer,
    /// A key that flips a switch shows it in the notch.
    BindIsland,
    /// A key that flips a mic effect plays its sound.
    BindSound,
    /// The agent notch hides until the cursor comes to the top edge.
    AgentHover,
    /// The agent notch shows agents while they work.
    AgentWork,
    /// The interface language (a button showing the current one).
    Lang,
    /// Free memory (a button; the popup stays and shows how much).
    PurgeRam,
    /// A number from the sensors page (`sysstats::Stat` index), shown not
    /// switched.
    Stat(u8),
}

/// Config names of the taskbar situations (`taskbar::STATES` order).
const TB_KEYS: [&str; 7] = ["desktop", "visible", "maximized", "start", "search", "task_view", "battery"];

fn tb_key(i: u8) -> &'static str {
    TB_KEYS[i as usize % TB_KEYS.len()]
}

fn tb_index(key: &str) -> Option<u8> {
    TB_KEYS.iter().position(|k| *k == key).map(|i| i as u8)
}

impl Pin {
    /// The switches that always exist.
    pub const STATIC: [Pin; 27] = [
        Pin::AltTab,
        Pin::Perf,
        Pin::Audio,
        Pin::Cursor,
        Pin::Edge,
        Pin::Align,
        Pin::Profile,
        Pin::AutoProfile,
        Pin::BindIsland,
        Pin::BindSound,
        Pin::ExportProfile,
        Pin::ImportProfile,
        Pin::MicFx,
        Pin::Denoise,
        Pin::Pitch,
        Pin::Glitch,
        Pin::Listen,
        Pin::Taskbar,
        Pin::AgentClaude,
        Pin::AgentCodex,
        Pin::AgentAnswer,
        Pin::AgentHover,
        Pin::AgentWork,
        Pin::PurgeRam,
        Pin::Autostart,
        Pin::Admin,
        Pin::Lang,
    ];

    /// Opens something instead of switching (no switch, a chevron).
    pub fn is_button(self) -> bool {
        matches!(self, Pin::Align | Pin::Profile | Pin::ExportProfile | Pin::ImportProfile | Pin::Lang | Pin::PurgeRam)
    }

    /// Only shows something (no switch, no click).
    pub fn is_info(self) -> bool {
        matches!(self, Pin::Bat(_) | Pin::Stat(_))
    }

    pub fn stat(s: crate::sysstats::Stat) -> Pin {
        Pin::Stat(s.index())
    }

    /// The sensor it shows, for `Pin::Stat`.
    pub fn sensor(self) -> Option<crate::sysstats::Stat> {
        match self {
            Pin::Stat(i) => Some(crate::sysstats::Stat::from_index(i)),
            _ => None,
        }
    }

    pub fn bat(dev_id: &str) -> Pin {
        Pin::Bat(Sym::new(dev_id))
    }

    pub fn mem(dev_id: &str) -> Pin {
        Pin::Mem(Sym::new(dev_id))
    }

    fn device<'a>(self, state: &'a UiState) -> Option<&'a crate::devices::Device> {
        let (Pin::Bat(s) | Pin::Mem(s)) = self else { return None };
        let id = s.get();
        state.devices.iter().find(|d| d.id == id)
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
            Pin::Admin => "run_as_admin".into(),
            Pin::Lang => "lang".into(),
            Pin::PurgeRam => "purge_ram".into(),
            Pin::Audio => "teams_audio".into(),
            Pin::Cursor => "cursor".into(),
            Pin::Edge => "cursor_edge".into(),
            Pin::Align => "align".into(),
            Pin::Profile => "profile".into(),
            Pin::AutoProfile => "profile_apps".into(),
            Pin::BindIsland => "bind_island".into(),
            Pin::BindSound => "bind_sound".into(),
            Pin::ExportProfile => "profile_export".into(),
            Pin::ImportProfile => "profile_import".into(),
            Pin::MicFx => "mic".into(),
            Pin::Denoise => "mic_denoise".into(),
            Pin::Pitch => "mic_pitch".into(),
            Pin::Glitch => "mic_glitch".into(),
            Pin::Listen => "mic_listen".into(),
            Pin::Taskbar => "taskbar".into(),
            Pin::AgentClaude => "agent_claude".into(),
            Pin::AgentCodex => "agent_codex".into(),
            Pin::AgentAnswer => "agent_answer".into(),
            Pin::AgentHover => "agent_hover".into(),
            Pin::AgentWork => "agent_work".into(),
            Pin::TbState(i) => format!("taskbar_state:{}", tb_key(i)),
            Pin::TbPeek(i) => format!("taskbar_peek:{}", tb_key(i)),
            Pin::TbLine(i) => format!("taskbar_line:{}", tb_key(i)),
            Pin::App(s) => format!("app:{}", s.get()),
            Pin::Mon(s) => format!("monitor:{}", s.get()),
            Pin::Bat(s) => format!("battery:{}", s.get()),
            Pin::Mem(s) => format!("onboard:{}", s.get()),
            Pin::Stat(i) => format!("stat:{}", crate::sysstats::Stat::from_index(i).key()),
        }
    }

    pub fn from_id(id: &str) -> Option<Pin> {
        if let Some(exe) = id.strip_prefix("app:") {
            return (!exe.trim().is_empty()).then(|| Pin::app(exe.trim()));
        }
        if let Some(m) = id.strip_prefix("monitor:") {
            return (!m.is_empty()).then(|| Pin::mon(m));
        }
        if let Some(d) = id.strip_prefix("battery:") {
            return (!d.is_empty()).then(|| Pin::bat(d));
        }
        if let Some(k) = id.strip_prefix("stat:") {
            return crate::sysstats::Stat::from_key(k).map(Pin::stat);
        }
        if let Some(d) = id.strip_prefix("onboard:") {
            return (!d.is_empty()).then(|| Pin::mem(d));
        }
        for (pre, f) in [("taskbar_state:", Pin::TbState as fn(u8) -> Pin), ("taskbar_peek:", Pin::TbPeek), ("taskbar_line:", Pin::TbLine)] {
            if let Some(k) = id.strip_prefix(pre) {
                return tb_index(k).map(f);
            }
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
            Pin::AltTab => tr("Alt+Tab без превью").into(),
            Pin::Perf => tr("Режим производительности").into(),
            Pin::Autostart => tr("Запуск с Windows").into(),
            Pin::Admin => tr("Запускать от админа").into(),
            Pin::Lang => tf!("Язык · {}", crate::i18n::get().name()),
            Pin::PurgeRam => tr("Очистить память").into(),
            Pin::Audio => tr("Звук из всех источников").into(),
            Pin::Cursor => tr("Ровный переход курсора").into(),
            Pin::Edge => tr("Упор между экранами").into(),
            Pin::Align => tr("Выровнять по линейкам").into(),
            Pin::Profile => match state.dev_cfg.profiles.get(state.profile_now) {
                Some(p) => tf!("Профиль · {}", p.name),
                None => tr("Профиль").into(),
            },
            Pin::AutoProfile => tr("Профиль по приложению").into(),
            Pin::BindIsland => tr("Переключение в челке").into(),
            Pin::BindSound => tr("Звук переключения").into(),
            Pin::ExportProfile => tr("Сохранить профили в файл").into(),
            Pin::ImportProfile => tr("Загрузить профили из файла").into(),
            Pin::MicFx => tr("Эффекты микрофона").into(),
            Pin::Denoise => tr("Шумодав").into(),
            Pin::Pitch => tr("Войсченджер").into(),
            Pin::Glitch => tr("Плохая связь").into(),
            Pin::Listen => tr("Послушать себя").into(),
            Pin::Taskbar => tr("Таскбар").into(),
            Pin::AgentClaude => tr("Claude Code в челке").into(),
            Pin::AgentCodex => tr("Codex в челке").into(),
            Pin::AgentAnswer => tr("Разрешать агентам в челке").into(),
            Pin::AgentHover => tr("Прятать челку агентов").into(),
            Pin::AgentWork => tr("Работа агентов в челке").into(),
            Pin::Stat(i) => tr(crate::sysstats::Stat::from_index(i).label()).into(),
            Pin::TbState(i) => tf!("Таскбар · {}", tr(crate::taskbar::STATES[i as usize % 7]).to_lowercase()),
            Pin::TbPeek(i) => tf!("«Свернуть всё» · {}", tr(crate::taskbar::STATES[i as usize % 7]).to_lowercase()),
            Pin::TbLine(i) => tf!("Линия таскбара · {}", tr(crate::taskbar::STATES[i as usize % 7]).to_lowercase()),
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
                    None => NAMES.with(|m| m.borrow().get(&s.get()).cloned()).unwrap_or_else(|| tr("Монитор").into()),
                };
                tf!("Завеса · {}", name)
            }
            Pin::Bat(s) => match self.device(state) {
                Some(d) => {
                    remember_name(&d.id, &d.name);
                    d.name.clone()
                }
                None => NAMES.with(|m| m.borrow().get(&s.get()).cloned()).unwrap_or_else(|| tr("Девайс").into()),
            },
            Pin::Mem(s) => {
                let name = match self.device(state) {
                    Some(d) => {
                        remember_name(&d.id, &d.name);
                        d.name.clone()
                    }
                    None => NAMES.with(|m| m.borrow().get(&s.get()).cloned()).unwrap_or_else(|| tr("мышь").into()),
                };
                tf!("Сохранять в {}", name)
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
            Pin::Profile => {
                let icon = state.dev_cfg.profiles.get(state.profile_now).map_or("main", |p| p.icon.as_str());
                widgets::icon_well(cv, r.x, r.cy(), widgets::profile_tint(icon));
                widgets::glyph_profile(cv, r, icon);
            }
            Pin::Lang => {
                widgets::icon_well(cv, r.x, r.cy(), tint::LANG);
                widgets::glyph_globe(cv, r);
            }
            Pin::Admin => {
                widgets::icon_well(cv, r.x, r.cy(), tint::ADMIN);
                widgets::glyph_shield(cv, r);
            }
            Pin::PurgeRam => {
                widgets::icon_well(cv, r.x, r.cy(), tint::RAM);
                widgets::glyph_purge(cv, r);
            }
            Pin::AutoProfile => {
                widgets::icon_well(cv, r.x, r.cy(), tint::APPS);
                widgets::glyph_apps(cv, r);
            }
            Pin::BindIsland => {
                widgets::icon_well(cv, r.x, r.cy(), tint::ISLAND);
                widgets::glyph_island(cv, r);
            }
            Pin::BindSound => {
                widgets::icon_well(cv, r.x, r.cy(), tint::CHIME);
                widgets::glyph_chime(cv, r);
            }
            Pin::Mem(_) => {
                widgets::icon_well(cv, r.x, r.cy(), tint::MEMORY);
                widgets::glyph_chip(cv, r);
            }
            Pin::ExportProfile | Pin::ImportProfile => {
                widgets::icon_well(cv, r.x, r.cy(), tint::FILES);
                if self == Pin::ExportProfile {
                    widgets::glyph_export(cv, r);
                } else {
                    widgets::glyph_import(cv, r);
                }
            }
            Pin::Bat(s) => {
                use crate::devices::Kind;
                // Offline: guess the kind from the id it was pinned with.
                let kind = self.device(state).map(|d| d.kind).unwrap_or_else(|| {
                    let id = s.get();
                    if id == crate::devices::AULA_ID {
                        Kind::Keyboard
                    } else {
                        Kind::Other
                    }
                });
                match kind {
                    Kind::Keyboard => {
                        widgets::icon_well(cv, r.x, r.cy(), tint::KEYS);
                        widgets::glyph_keyboard(cv, r);
                    }
                    Kind::Mouse => {
                        widgets::icon_well(cv, r.x, r.cy(), tint::MOUSE);
                        widgets::glyph_mouse(cv, r);
                    }
                    _ => {
                        widgets::icon_well(cv, r.x, r.cy(), tint::HEADPHONES);
                        widgets::glyph_headphones(cv, r);
                    }
                }
            }
            Pin::MicFx | Pin::Denoise | Pin::Pitch | Pin::Glitch | Pin::Listen => {
                let c = match self {
                    Pin::MicFx => tint::MIC,
                    Pin::Denoise => tint::DENOISE,
                    Pin::Pitch => tint::PITCH,
                    Pin::Glitch => tint::GLITCH,
                    _ => tint::HEADPHONES,
                };
                widgets::icon_well(cv, r.x, r.cy(), c);
                match self {
                    Pin::MicFx => widgets::glyph_mic(cv, r),
                    Pin::Denoise => widgets::glyph_denoise(cv, r),
                    Pin::Pitch => widgets::glyph_pitch(cv, r),
                    Pin::Glitch => widgets::glyph_glitch(cv, r),
                    _ => widgets::glyph_headphones(cv, r),
                }
            }
            Pin::Taskbar | Pin::TbState(_) | Pin::TbPeek(_) | Pin::TbLine(_) => {
                let (c, g): (Color, fn(&Canvas, R)) = match self {
                    Pin::TbState(1) => (tint::WINDOW, widgets::glyph_window),
                    Pin::TbState(2) => (tint::MAXIMIZED, widgets::glyph_maximized),
                    Pin::TbState(3) => (tint::WINDOWS, widgets::glyph_windows),
                    Pin::TbState(4) => (tint::SEARCH, widgets::glyph_search),
                    Pin::TbState(5) => (tint::TASKVIEW, widgets::glyph_taskview),
                    Pin::TbState(6) => (tint::SAVER, widgets::glyph_saver),
                    Pin::TbState(_) => (tint::DESKTOP, widgets::glyph_desktop),
                    Pin::TbPeek(_) => (tint::PEEK, widgets::glyph_peek),
                    Pin::TbLine(_) => (tint::LINE, widgets::glyph_line),
                    _ => (tint::TASKBAR, widgets::glyph_taskbar),
                };
                widgets::icon_well(cv, r.x, r.cy(), c);
                g(cv, r);
            }
            Pin::AgentClaude | Pin::AgentCodex => {
                let a = if self == Pin::AgentClaude { crate::agents::Agent::Claude } else { crate::agents::Agent::Codex };
                let well = widgets::icon_well(cv, r.x, r.cy(), crate::agent_island::tint(a));
                crate::agent_island::logo(cv, well, a);
            }
            Pin::AgentAnswer => {
                widgets::icon_well(cv, r.x, r.cy(), tint::DEMO);
                crate::agent_island::glyph_answer(cv, r);
            }
            Pin::AgentHover => {
                widgets::icon_well(cv, r.x, r.cy(), tint::DEMO);
                crate::agent_island::glyph_hover(cv, r);
            }
            Pin::AgentWork => {
                widgets::icon_well(cv, r.x, r.cy(), tint::DEMO);
                crate::agent_island::glyph_work(cv, r);
            }
            Pin::Stat(i) => draw_stat_icon(cv, r, crate::sysstats::Stat::from_index(i), state),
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
            Pin::Admin => state.run_as_admin,
            Pin::Audio => state.teams_audio,
            Pin::Cursor => state.cursor_physical,
            Pin::Edge => state.cursor_edge,
            Pin::Align | Pin::Profile | Pin::ExportProfile | Pin::ImportProfile | Pin::Lang | Pin::PurgeRam | Pin::Bat(_) | Pin::Stat(_) => false,
            Pin::AutoProfile => state.dev_cfg.auto_apps,
            Pin::BindIsland => state.dev_cfg.indicate_binds,
            Pin::BindSound => state.dev_cfg.bind_sound,
            Pin::Mem(s) => state.dev_cfg.onboard.contains(&s.get()),
            Pin::App(s) => state.targets.contains(&s.get()),
            Pin::Mon(_) => self.monitor(state).is_none_or(|(_, m)| m.veiled),
            Pin::MicFx => state.mic.on,
            Pin::Denoise => state.mic.denoise,
            Pin::Pitch => state.mic.pitch.abs() > 0.05,
            Pin::Glitch => state.mic.glitch_on,
            Pin::Listen => state.listening,
            Pin::Taskbar => state.taskbar.on,
            Pin::TbState(i) => state.taskbar.look(i as usize).on,
            Pin::TbPeek(i) => state.taskbar.look(i as usize).peek,
            Pin::TbLine(i) => state.taskbar.look(i as usize).line,
            Pin::AgentClaude => state.agents.on(crate::agents::Agent::Claude),
            Pin::AgentCodex => state.agents.on(crate::agents::Agent::Codex),
            Pin::AgentAnswer => state.agents.cfg.answer,
            Pin::AgentHover => state.agents.cfg.hover,
            Pin::AgentWork => state.agents.cfg.work,
        }
    }

    /// Offered at all: the monitors' switches only on a PC that has had
    /// two monitors.
    pub fn shown(self, state: &UiState) -> bool {
        !matches!(self, Pin::Cursor | Pin::Edge | Pin::Align) || state.monitors_seen
    }

    /// Can be switched right now (else the row is dimmed).
    pub fn available(self, state: &UiState) -> bool {
        match self {
            Pin::Audio => state.cable == Some(true),
            Pin::Cursor | Pin::Edge | Pin::Align => state.monitors.len() >= 2,
            Pin::Mon(_) => self.monitor(state).is_some(),
            Pin::Bat(_) => self.charge(state).is_some(),
            Pin::Mem(_) => self.device(state).is_some_and(|d| d.online && d.onboard),
            Pin::MicFx | Pin::Denoise | Pin::Pitch | Pin::Glitch => state.mic_view.slot.ours,
            Pin::Taskbar => state.tb_view.kind != crate::taskbar::Kind::Xaml,
            Pin::TbState(_) => state.taskbar.on && state.tb_view.kind != crate::taskbar::Kind::Xaml,
            Pin::TbPeek(_) => state.taskbar.on && !state.tb_view.win11,
            Pin::TbLine(_) => state.taskbar.on && state.tb_view.win11,
            Pin::AgentClaude => state.agents.claude.is_some(),
            Pin::AgentCodex => state.agents.codex.is_some(),
            _ => true,
        }
    }

    /// Why it can't be switched (manager page subtitle).
    pub fn why_not(self) -> &'static str {
        tr(match self {
            Pin::Audio => "Нужен драйвер VB-CABLE",
            Pin::Cursor | Pin::Edge | Pin::Align => "Нужно два монитора и больше",
            Pin::Mon(_) => "Не подключён",
            Pin::Bat(_) | Pin::Mem(_) => "Не в сети",
            Pin::MicFx | Pin::Denoise | Pin::Pitch | Pin::Glitch => "Эффект не установлен в микрофон",
            Pin::Taskbar => "Эта Windows не даёт менять таскбар",
            Pin::TbState(_) | Pin::TbPeek(_) | Pin::TbLine(_) => "Оформление таскбара выключено",
            Pin::AgentClaude => "Claude Code не найден",
            Pin::AgentCodex => "Codex не найден",
            _ => "",
        })
    }

    /// A device's charge while it answers.
    pub fn charge(self, state: &UiState) -> Option<crate::devices::Battery> {
        self.device(state).filter(|d| d.online).and_then(|d| d.battery)
    }

    /// What switching it does (`None`: it only shows something).
    pub fn action(self, on: bool, state: &UiState) -> Option<UiAction> {
        Some(match self {
            Pin::AltTab => UiAction::SetAltTabNoGrid(on),
            Pin::Perf => UiAction::SetPerformance(on),
            Pin::Autostart => UiAction::SetAutostart(on),
            Pin::Admin => UiAction::SetRunAsAdmin(on),
            Pin::Audio => UiAction::SetTeamsAudio(on),
            Pin::Cursor => UiAction::SetCursorPhysical(on),
            Pin::Edge => UiAction::SetCursorEdge(on),
            Pin::Align => UiAction::StartAlign,
            Pin::PurgeRam => UiAction::PurgeRam,
            Pin::Profile => UiAction::NextProfile,
            Pin::Lang => {
                let all = crate::i18n::ALL;
                let i = all.iter().position(|l| *l == crate::i18n::get()).unwrap_or(0);
                UiAction::SetLang(all[(i + 1) % all.len()].code().into())
            }
            Pin::ExportProfile => UiAction::ExportProfile,
            Pin::ImportProfile => UiAction::ImportProfile,
            Pin::AutoProfile => UiAction::SetDevices(crate::config::DevicesCfg { auto_apps: on, ..state.dev_cfg.clone() }),
            Pin::BindIsland => UiAction::SetDevices(crate::config::DevicesCfg { indicate_binds: on, ..state.dev_cfg.clone() }),
            Pin::BindSound => UiAction::SetDevices(crate::config::DevicesCfg { bind_sound: on, ..state.dev_cfg.clone() }),
            Pin::App(s) => {
                let exe = s.get();
                UiAction::SetTarget { path: state.paths.get(&exe).cloned(), exe, on }
            }
            Pin::Mon(s) => UiAction::SetMonitorVeil { id: s.get(), on },
            Pin::Bat(_) | Pin::Stat(_) => return None,
            Pin::MicFx | Pin::Denoise | Pin::Pitch | Pin::Glitch => {
                let mut m = state.mic.clone();
                match self {
                    Pin::MicFx => m.on = on,
                    Pin::Denoise => m.denoise = on,
                    Pin::Glitch => m.glitch_on = on,
                    _ => {
                        if on {
                            m.pitch = if m.pitch_last.abs() > 0.05 { m.pitch_last } else { 5.0 };
                        } else {
                            if m.pitch.abs() > 0.05 {
                                m.pitch_last = m.pitch;
                            }
                            m.pitch = 0.0;
                        }
                    }
                }
                if on && self != Pin::MicFx {
                    m.on = true;
                }
                UiAction::SetMic { cfg: m, save: true }
            }
            Pin::Listen => UiAction::MicListen(on),
            Pin::AgentClaude => UiAction::SetAgentHooks { agent: crate::agents::Agent::Claude, on },
            Pin::AgentCodex => UiAction::SetAgentHooks { agent: crate::agents::Agent::Codex, on },
            Pin::AgentAnswer => UiAction::SetAgents(crate::config::AgentsCfg { answer: on, ..state.agents.cfg.clone() }),
            Pin::AgentHover => UiAction::SetAgents(crate::config::AgentsCfg { hover: on, ..state.agents.cfg.clone() }),
            Pin::AgentWork => UiAction::SetAgents(crate::config::AgentsCfg { work: on, ..state.agents.cfg.clone() }),
            Pin::Taskbar | Pin::TbState(_) | Pin::TbPeek(_) | Pin::TbLine(_) => {
                let mut c = state.taskbar.clone();
                match self {
                    Pin::Taskbar => c.on = on,
                    Pin::TbState(i) => c.look_mut(i as usize).on = on || i == 0,
                    Pin::TbPeek(i) => c.look_mut(i as usize).peek = on,
                    Pin::TbLine(i) => c.look_mut(i as usize).line = on,
                    _ => {}
                }
                UiAction::SetTaskbar { cfg: c, save: true }
            }
            Pin::Mem(s) => {
                let id = s.get();
                let mut d = state.dev_cfg.clone();
                d.onboard.retain(|x| *x != id);
                if on {
                    d.onboard.push(id);
                }
                UiAction::SetDevices(d)
            }
        })
    }
}

impl Pin {
    /// Its icon's colour (the island glows in it).
    pub fn tint(self) -> Color {
        match self {
            Pin::AltTab => tint::ALTTAB,
            Pin::Perf => tint::PERF,
            Pin::Autostart => tint::STARTUP,
            Pin::Audio => tint::SOUND,
            Pin::Cursor => tint::CURSOR,
            Pin::Edge => tint::EDGE,
            Pin::Align => tint::RULER,
            Pin::AutoProfile => tint::APPS,
            Pin::BindIsland => tint::ISLAND,
            Pin::BindSound => tint::CHIME,
            Pin::Mem(_) => tint::MEMORY,
            Pin::ExportProfile | Pin::ImportProfile => tint::FILES,
            Pin::MicFx => tint::MIC,
            Pin::Denoise => tint::DENOISE,
            Pin::Pitch => tint::PITCH,
            Pin::Glitch => tint::GLITCH,
            Pin::Listen | Pin::Bat(_) => tint::HEADPHONES,
            Pin::TbState(1) => tint::WINDOW,
            Pin::TbState(2) => tint::MAXIMIZED,
            Pin::TbState(3) => tint::WINDOWS,
            Pin::TbState(4) => tint::SEARCH,
            Pin::TbState(5) => tint::TASKVIEW,
            Pin::TbState(6) => tint::SAVER,
            Pin::TbState(_) => tint::DESKTOP,
            Pin::TbPeek(_) => tint::PEEK,
            Pin::TbLine(_) => tint::LINE,
            Pin::Taskbar => tint::TASKBAR,
            Pin::AgentClaude => crate::agent_island::tint(crate::agents::Agent::Claude),
            Pin::AgentCodex => crate::agent_island::tint(crate::agents::Agent::Codex),
            Pin::AgentAnswer | Pin::AgentHover | Pin::AgentWork => tint::DEMO,
            Pin::Stat(i) => stat_tint(crate::sysstats::Stat::from_index(i)),
            Pin::Mon(_) => tint::MONITORS,
            Pin::App(_) => tint::APPS,
            Pin::Profile => tint::BLINK,
            Pin::Lang => tint::LANG,
            Pin::Admin => tint::ADMIN,
            Pin::PurgeRam => tint::RAM,
        }
    }
}

/// The switches a key can flip (a bind's "ПЕРЕКЛЮЧАТЕЛИ"): the usual
/// ones, each monitor's veil and whatever else is pinned to the tray.
pub fn bindable(state: &UiState) -> Vec<Pin> {
    const SKIP: [Pin; 6] = [Pin::Profile, Pin::ExportProfile, Pin::ImportProfile, Pin::Autostart, Pin::Admin, Pin::Lang];
    let first = [Pin::Denoise, Pin::MicFx, Pin::Pitch, Pin::Glitch, Pin::Listen];
    let mut v: Vec<Pin> = first.to_vec();
    v.extend(Pin::STATIC.into_iter().filter(|p| !SKIP.contains(p) && p.shown(state)));
    v.extend(state.monitors.iter().map(|m| Pin::mon(&m.id)));
    v.extend(state.pins.iter().copied());
    let mut out: Vec<Pin> = Vec::new();
    for p in v {
        if !p.is_info() && !SKIP.contains(&p) && !out.contains(&p) {
            out.push(p);
        }
    }
    out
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
    if let Some(s) = pin.sensor() {
        // The number, then a little meter at the right edge.
        let bx = row.right() - 14.0 - 25.0;
        let label = state.stats.text(s).unwrap_or_else(|| "—".into());
        let lw = cv.measure(&label, 14.0, Weight::Semibold);
        cv.text(&label, R::new(bx - 8.0 - lw, row.y, lw, row.h), 14.0, Weight::Semibold, theme::TEXT2, Align::Right);
        widgets::meter(cv, bx, row.cy(), state.stats.level(s).unwrap_or(0.0), stat_color(s, &state.stats));
    } else if pin.is_info() {
        // The charge: percent, then the battery at the right edge. Out of
        // touch (the device is still there): unknown, three dots.
        let b = pin.charge(state);
        let bx = row.right() - 14.0 - 25.0;
        let lost = b.is_none() && pin.device(state).is_some_and(|d| d.battery.is_some());
        if lost {
            widgets::dots_unknown(cv, bx - 8.0, row.cy() + 1.0, theme::TEXT3);
        } else {
            let label = b.map_or_else(|| "—".to_string(), |b| format!("{}%", b.pct));
            let lw = cv.measure(&label, 14.0, Weight::Semibold);
            cv.text(&label, R::new(bx - 8.0 - lw, row.y, lw, row.h), 14.0, Weight::Semibold, theme::TEXT2, Align::Right);
        }
        widgets::battery(cv, bx, row.cy(), b.map_or(0, |b| b.pct), b.is_some_and(|b| b.charging), theme::TEXT2);
    } else if pin == Pin::PurgeRam {
        // Cleans in place: how it went instead of a chevron.
        if let Some(b) = crate::memclean::badge() {
            let lw = cv.measure(&b, 14.0, Weight::Semibold);
            cv.text(&b, R::new(row.right() - 14.0 - lw, row.y, lw, row.h), 14.0, Weight::Semibold, theme::TEXT2, Align::Right);
        }
    } else if pin.is_button() {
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
    /// A number standing in the tray on its own: take it away.
    RemoveFromTray,
}

/// A fixed row of the popup group.
pub fn fixed_row(cv: &Canvas, row: R, f: Fixed) {
    let icon = R::new(row.x + 12.0, row.cy() - 14.0, 28.0, 28.0);
    let lx = icon.right() + 12.0;
    match f {
        Fixed::Settings => {
            widgets::icon_well(cv, icon.x, row.cy(), theme::ACCENT);
            widgets::glyph_gear(cv, icon);
            cv.text(tr("Настройки"), R::new(lx, row.y, 160.0, row.h), 14.5, Weight::Regular, theme::TEXT, Align::Left);
            gfx::draw_chevron(cv, row.right() - 22.0, row.cy(), theme::TEXT3);
        }
        Fixed::Quit => {
            widgets::icon_well(cv, icon.x, row.cy(), gfx::with_a(theme::RED, 0.85));
            widgets::glyph_power(cv, icon);
            cv.text(tr("Выйти из aobs"), R::new(lx, row.y, 200.0, row.h), 14.5, Weight::Regular, theme::RED, Align::Left);
        }
        Fixed::RemoveFromTray => {
            widgets::icon_well(cv, icon.x, row.cy(), gfx::with_a(theme::RED, 0.85));
            widgets::glyph_ignore(cv, icon);
            cv.text(tr("Убрать из трея"), R::new(lx, row.y, 200.0, row.h), 14.5, Weight::Regular, theme::RED, Align::Left);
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

/// A sensor's well colour.
pub fn stat_tint(s: crate::sysstats::Stat) -> Color {
    use crate::sysstats::Stat;
    match s {
        Stat::Cpu => tint::CPU,
        Stat::Ram => tint::RAM,
        Stat::Gpu => tint::GPU,
        Stat::Disk => tint::DISK,
        Stat::Net => tint::NET,
        Stat::CpuTemp | Stat::GpuTemp => tint::TEMP,
    }
}

/// The colour a sensor's meter takes now: its own, or for a temperature
/// green → amber → red as it heats up.
pub fn stat_color(s: crate::sysstats::Stat, st: &crate::sysstats::Stats) -> Color {
    if !s.is_temp() {
        return stat_tint(s);
    }
    let c = match s {
        crate::sysstats::Stat::CpuTemp => st.cpu_temp,
        _ => st.gpu_temp,
    }
    .unwrap_or(0.0);
    temp_color(c)
}

pub fn temp_color(c: f32) -> Color {
    let (green, amber, red) = (gfx::hex(0x34c759, 1.0), gfx::hex(0xff9f0a, 1.0), gfx::hex(0xff453a, 1.0));
    if c < 70.0 {
        gfx::mix(green, amber, ((c - 55.0) / 15.0).clamp(0.0, 1.0))
    } else {
        gfx::mix(amber, red, ((c - 75.0) / 12.0).clamp(0.0, 1.0))
    }
}

/// A sensor's 28 px icon: its well and glyph.
pub fn draw_stat_icon(cv: &Canvas, r: R, s: crate::sysstats::Stat, state: &UiState) {
    use crate::sysstats::Stat;
    widgets::icon_well(cv, r.x, r.cy(), stat_tint(s));
    match s {
        Stat::Cpu => widgets::glyph_chip(cv, r),
        Stat::Ram => widgets::glyph_ram(cv, r),
        Stat::Gpu => widgets::glyph_gpu(cv, r),
        Stat::Disk => widgets::glyph_disk(cv, r),
        Stat::Net => widgets::glyph_net(cv, r),
        Stat::CpuTemp | Stat::GpuTemp => widgets::glyph_thermo(cv, r, state.stats.level(s).unwrap_or(0.5)),
    }
}
