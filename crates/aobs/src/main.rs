#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! aobs — lives in the tray and hides chosen apps from screen sharing behind
//! an animated spoiler. You keep seeing them normally; your own screenshots
//! still see them too.
//!
//! It sleeps (no overlays, no GPU, ~0 CPU) until a call or stream is detected
//! — see `activity` — unless the mode is "always".
//!
//! Debug helpers:
//!   --target notepad.exe   cover this exe instead of the config list (repeatable)
//!   --always               don't wait for a call/stream
//!   AOBS_SHOW_MIRROR=1     don't exclude the mirror from capture (alignment check)
//!   --bench-veil <dir> [old.hlsl]  time a 1080p veil frame on the GPU, save PNGs

mod activity;
mod align;
mod alttab;
mod audio;
mod bench;
mod apps;
mod autostart;
mod clickguard;
mod cloak;
mod config;
mod cursor;
mod gpu;
mod hooks;
mod icon;
mod llhooks;
mod monitors;
mod notch;
mod overlay;
mod popup;
mod previews;
mod settings;
mod shape;
mod shots;
mod ui;
mod win;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime};

use aobs_spoiler::{Palette, Spring};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::WindowId;

use cloak::{Cloak, Patch, Shell, REVEAL_OMEGA};
use gpu::Gpu;
use hooks::{Hooks, WinEv};
use win::Hwnd;

pub enum UserEvent {
    /// (event, window, OS tick-count time of the event in ms)
    Win(WinEv, Hwnd, u32),
    Tray(TrayIconEvent),
    Shot(shots::Shot),
    /// Some app started or stopped using the microphone.
    MicChanged,
    /// The taskbar preview popup changed (see `previews`).
    Previews(previews::Scan),
}

const FRAME_ANIM: Duration = Duration::from_micros(16_667); // 60 fps while animating
const FRAME_IDLE: Duration = Duration::from_micros(33_333); // 30 fps is plenty for capture
const POLL: Duration = Duration::from_millis(1000);
/// While a covered window is minimized: how often to check whether it is
/// being restored (one IsIconic per window — cheap).
const RESTORE_POLL: Duration = Duration::from_millis(4);
/// Stay armed this long after the call/stream signal disappears.
const DISARM_AFTER: Duration = Duration::from_secs(4);
/// Warm, ready-to-use overlay shells kept while protecting.
const POOL_SIZE: usize = 2;
const EYE_ANIM_SECS: f32 = 0.28;

struct App {
    proxy: EventLoopProxy<UserEvent>,
    cfg: config::Config,
    cfg_mtime: Option<SystemTime>,
    targets: HashSet<String>,
    targets_from_cli: bool,
    force_always: bool,
    show_mirror_in_capture: bool,
    /// 1 ms system timer held (while watching a minimized target).
    fine_timer: bool,
    trace: bool,
    palette: Palette,
    stream_apps: HashSet<String>,
    mic_ignore: HashSet<String>,
    own_pid: u32,

    /// An app (not on the ignore list) is using the microphone right now.
    mic_active: bool,
    /// A call or stream is going on (or was until a few seconds ago).
    armed: bool,
    last_signal: Option<Instant>,
    /// Overlays are (being) put up.
    protecting: bool,

    gpu: Option<Gpu>,
    pool: Vec<Shell>,
    cloaks: HashMap<Hwnd, Cloak>,
    hooks: Option<Hooks>,
    stream_pid_cache: HashMap<u32, bool>,
    /// Keyboard + mouse LL hooks on their own thread (see `llhooks`).
    _ll_hooks: Option<llhooks::LowLevelHooks>,
    /// Hears a second launch (desktop shortcut) asking to open the window.
    _ipc: Option<ui::ipc::Listener>,
    pid_cache: HashMap<u32, bool>,
    /// Covered windows that moved since the last loop pass.
    moved: HashSet<Hwnd>,
    /// Reads the taskbar preview popup (only while protecting).
    preview_watch: Option<previews::Watcher>,
    /// Veils over hidden apps' cards in that popup.
    patches: Vec<Patch>,
    /// pid -> lower-case FileDescription, for matching taskbar buttons.
    display_names: HashMap<u32, Option<String>>,

    shot_replay_at: Option<Instant>,
    shot_restore_at: Option<Instant>,
    shot_wait_snip: bool,
    /// Our UI windows are hidden from capture (see `ui::window::apply_capture`).
    ui_capture_hidden: bool,

    tray: Option<TrayIcon>,
    /// Tray popup, settings window and the notches over hidden windows.
    ui: ui::Ui,
    /// Windows the user chose to show on the stream (eye in the notch).
    revealed: HashSet<Hwnd>,
    /// pid -> friendly app name, for the notches.
    app_names: HashMap<u32, String>,
    /// Connected monitors (refreshed every poll).
    displays: Vec<monitors::Display>,
    /// Starts with Windows (HKCU Run entry; cached, the registry is the truth).
    autostart: bool,
    /// Physical cursor crossing (config `cursor_physical`, 2+ monitors).
    cursor_hook: Option<cursor::CursorHook>,
    /// The monitors as they really stand (mm), last handed to the hook.
    placed: Vec<monitors::Placed>,
    /// Covered windows lying only on monitors whose veil is off: their veil
    /// is blown away (like the eye does) until they move onto a veiled one.
    screen_free: HashSet<Hwnd>,
    /// Teams sound → the stream (see `audio`), with the
    /// (apps, device) it was started for.
    relay: Option<(audio::Relay, (Vec<String>, String))>,
    /// "Install driver" was pressed: switch the sound on once the cable shows.
    audio_after_install: bool,
    next_sweep: Instant,
    icon_size: u32,
    /// (openness, vividness)
    eye_from: (f32, f32),
    eye_to: (f32, f32),
    eye_now: (f32, f32),
    eye_t0: Instant,

    start: Instant,
    last_tick: Instant,
    next_tick: Instant,
    next_poll: Instant,
    next_cache_flush: Instant,
}

impl App {
    fn new(proxy: EventLoopProxy<UserEvent>, cfg: config::Config, cli_targets: Vec<String>, force_always: bool) -> Self {
        let now = Instant::now();
        let eye = (1.0, if cfg.enabled { 1.0 } else { 0.3 });
        let targets_from_cli = !cli_targets.is_empty();
        let targets = if targets_from_cli { cli_targets.into_iter().collect() } else { cfg.target_set() };
        Self {
            proxy,
            palette: cfg.palette(),
            stream_apps: cfg.stream_set(),
            mic_ignore: cfg.mic_ignore_set(),
            cfg_mtime: config::modified(),
            cfg,
            targets,
            targets_from_cli,
            force_always,
            show_mirror_in_capture: std::env::var_os("AOBS_SHOW_MIRROR").is_some(),
            fine_timer: false,
            trace: std::env::var_os("AOBS_TRACE").is_some(),
            own_pid: std::process::id(),
            mic_active: false,
            armed: false,
            last_signal: None,
            protecting: false,
            gpu: None,
            pool: Vec::new(),
            cloaks: HashMap::new(),
            hooks: None,
            stream_pid_cache: HashMap::new(),
            _ll_hooks: None,
            _ipc: None,
            pid_cache: HashMap::new(),
            moved: HashSet::new(),
            preview_watch: None,
            patches: Vec::new(),
            display_names: HashMap::new(),
            shot_replay_at: None,
            shot_restore_at: None,
            shot_wait_snip: false,
            ui_capture_hidden: false,
            tray: None,
            ui: ui::Ui::new(),
            revealed: HashSet::new(),
            app_names: HashMap::new(),
            displays: monitors::list(),
            screen_free: HashSet::new(),
            cursor_hook: None,
            autostart: autostart::is_on(),
            placed: Vec::new(),
            relay: None,
            audio_after_install: false,
            next_sweep: now,
            icon_size: tray_icon_size(),
            eye_from: eye,
            eye_to: eye,
            eye_now: eye,
            eye_t0: now,
            start: now,
            last_tick: now,
            next_tick: now,
            next_poll: now,
            next_cache_flush: now + Duration::from_secs(10),
        }
    }

    fn time(&self) -> f32 {
        self.start.elapsed().as_secs_f32()
    }

    /// Hide all the time, not only during calls/streams. Only the `--always`
    /// flag (testing) does this: nobody sees the screen outside a call, so
    /// veiling then would just cost GPU time and hooks.
    fn always(&self) -> bool {
        self.force_always
    }

    fn should_protect(&self) -> bool {
        self.cfg.enabled && (self.armed || self.always())
    }

    // --------------------------------------------------------------- tray --

    fn tooltip(&self) -> &'static str {
        match (self.cfg.enabled, self.protecting) {
            (false, _) => "aobs — выключено",
            (true, true) if self.always() => "aobs — скрываю на демонстрации",
            (true, true) => "aobs — скрываю: идёт звонок или стрим",
            (true, false) => "aobs — сплю, жду звонка или стрима",
        }
    }

    fn eye_icon(&self, (openness, vivid): (f32, f32)) -> Option<Icon> {
        let s = self.icon_size;
        Icon::from_rgba(icon::eye_rgba(s, openness, vivid), s, s).ok()
    }

    /// Eye open = everything visible, closed = hidden; gray = switched off.
    fn update_eye(&mut self) {
        let to = (if self.protecting { 0.0 } else { 1.0 }, if self.cfg.enabled { 1.0 } else { 0.3 });
        if to != self.eye_to {
            self.eye_from = self.eye_now;
            self.eye_to = to;
            self.eye_t0 = Instant::now();
            self.next_tick = Instant::now();
        }
        if let Some(t) = &self.tray {
            let _ = t.set_tooltip(Some(self.tooltip()));
        }
    }

    fn eye_animating(&self) -> bool {
        self.eye_now != self.eye_to
    }

    fn init(&mut self) {
        self._ipc = ui::ipc::Listener::new();
        // No native menu: both clicks open our own popup (see `ui`).
        let mut builder = TrayIconBuilder::new().with_tooltip(self.tooltip());
        if let Some(icon) = self.eye_icon(self.eye_now) {
            builder = builder.with_icon(icon);
        }
        self.tray = builder.build().map_err(|e| eprintln!("aobs: tray: {e}")).ok();
        let p = self.proxy.clone();
        activity::watch_mic(move || {
            let _ = p.send_event(UserEvent::MicChanged);
        });
        self.mic_active = activity::mic_in_use(&self.mic_ignore);
        audio::check_cable(self.cfg.teams_audio_device.clone());
        self.poll();
    }

    // ------------------------------------------------------- arming/sleep --

    /// Once a second: config changes, call/stream detection, missed windows.
    /// Mic state is cached and refreshed only when Windows reports a change.
    fn poll(&mut self) {
        let t0 = Instant::now();
        self.reload_config_if_changed();
        self.displays = monitors::list();
        self.apply_cursor();
        // Task Manager / other tools can drop the entry: keep the switch true.
        self.autostart = autostart::is_on();
        let t1 = t0.elapsed();
        if self.cfg.enabled && !self.always() {
            let signal =
                self.mic_active || activity::any_app_running(&self.stream_apps, &mut self.stream_pid_cache);
            if self.trace {
                trace(&format!(
                    "poll: config {:.2} ms, total detect {:.2} ms",
                    t1.as_secs_f64() * 1000.0,
                    t0.elapsed().as_secs_f64() * 1000.0
                ));
            }
            if signal {
                self.last_signal = Some(Instant::now());
                self.armed = true;
            } else if self.last_signal.map_or(true, |t| t.elapsed() > DISARM_AFTER) {
                self.armed = false;
            }
        }
        self.apply(false);
        self.apply_audio();
        if self.protecting {
            self.rescan();
        }
    }

    /// Teams sound on the stream. On all the time while switched on (not just
    /// during calls): Teams has to be on the cable before a call opens its
    /// audio. The relay sleeps while Teams makes no sound.
    fn apply_audio(&mut self) {
        if self.audio_after_install && audio::status() != audio::Status::Installing {
            if audio::cable_present() == Some(true) {
                self.audio_after_install = false;
                self.cfg.teams_audio = true;
                self.save_config();
            } else if matches!(audio::status(), audio::Status::NoCable | audio::Status::NeedsReboot) {
                self.audio_after_install = false; // declined, failed or needs a reboot
            }
        }
        // Also follows a hand-edited config.
        audio::set_output(self.cfg.teams_audio_out.trim());
        let want = self.cfg.teams_audio;
        let mut apps: Vec<String> = self.cfg.teams_audio_set().into_iter().collect();
        apps.sort();
        let key = (apps, self.cfg.teams_audio_device.trim().to_string());
        if self.relay.as_ref().is_some_and(|(_, k)| !want || *k != key) {
            self.relay = None; // stops and undoes the routing
        }
        if want && self.relay.is_none() {
            let r = audio::Relay::start(key.0.iter().cloned().collect(), key.1.clone());
            self.relay = Some((r, key));
        }
        // Left routed by a crash, or the app was closed while relaying.
        if self.relay.is_none() && Instant::now() >= self.next_sweep {
            self.next_sweep = Instant::now() + Duration::from_secs(10);
            if audio::needs_sweep() {
                audio::sweep();
            }
        }
    }

    /// Bring overlays up or down to match the current state.
    /// `manual`: the user flipped a switch — animate the mist gathering.
    fn apply(&mut self, manual: bool) {
        let want = self.should_protect();
        if want && !self.protecting {
            self.protecting = true;
            // Window/keyboard/mouse hooks exist only while protecting: asleep,
            // nothing in the system wakes us up.
            if self.hooks.is_none() {
                self.hooks = Some(Hooks::install(self.proxy.clone()));
                self._ll_hooks = Some(llhooks::LowLevelHooks::start(self.proxy.clone()));
            }
            if self.gpu.is_none() {
                self.gpu = Gpu::new();
            }
            for c in self.cloaks.values_mut() {
                c.dying = false;
                c.reveal.set_target(0.0, 0.5);
            }
            self.revealed.clear();
            // Cover right away: a share may already be running.
            self.rescan_with(!manual);
        } else if !want && self.protecting {
            self.protecting = false;
            self.clear_patches();
            self.preview_watch = None;
            // Blow the mist away; the cloaks are dropped once revealed.
            for c in self.cloaks.values_mut() {
                c.dying = true;
                c.reveal.set_target(1.0, 1.3);
            }
        }
        self.update_eye();
    }

    fn reload_config_if_changed(&mut self) {
        let m = config::modified();
        if m == self.cfg_mtime {
            return;
        }
        self.cfg_mtime = m;
        // Mid-write or a typo by hand: keep what we have, try next second.
        let Some(fresh) = config::reload() else { return };
        self.palette = fresh.palette();
        self.stream_apps = fresh.stream_set();
        self.stream_pid_cache.clear();
        self.mic_ignore = fresh.mic_ignore_set();
        self.mic_active = activity::mic_in_use(&self.mic_ignore);
        if !self.targets_from_cli {
            self.targets = fresh.target_set();
            self.pid_cache.clear();
            let targets = &self.targets;
            for (&hw, c) in self.cloaks.iter_mut() {
                if !still_wanted(targets, hw, c.pid) {
                    c.dying = true;
                    c.reveal.set_target(1.0, 1.3);
                }
            }
        }
        self.cfg = config::Config { enabled: self.cfg.enabled, ..fresh };
        self.apply_perf();
    }

    /// Performance mode switched (or config loaded): veils go flat black
    /// (drawn once) or back to the live mist, UI springs jump or move.
    fn apply_perf(&mut self) {
        if config::perf() == self.cfg.performance {
            return;
        }
        config::set_perf(self.cfg.performance);
        // Warm shells hold a frame of the old look: make fresh ones.
        self.pool.clear();
        self.next_tick = Instant::now();
    }

    /// Keep the cursor hook and its picture of the monitors current.
    fn apply_cursor(&mut self) {
        let placed = monitors::physical(&self.displays, &self.cfg.monitor_layout);
        if placed != self.placed {
            cursor::set_layout(placed.clone());
            self.placed = placed;
        }
        let edge = if self.cfg.cursor_edge { self.cfg.cursor_edge_mm.max(0.5) } else { 0.0 };
        cursor::set_mode(self.cfg.cursor_physical, edge, self.cfg.cursor_edge_fast);
        let want = (self.cfg.cursor_physical || edge > 0.0) && self.displays.len() >= 2;
        if want != self.cursor_hook.is_some() {
            self.cursor_hook = want.then(cursor::CursorHook::start);
        }
    }

    fn set_enabled(&mut self, on: bool) {
        if self.cfg.enabled == on {
            return;
        }
        self.cfg.enabled = on;
        self.save_config();
        self.apply(true);
    }

    fn save_config(&mut self) {
        config::save(&self.cfg);
        self.cfg_mtime = config::modified();
    }

    // ----------------------------------------------------------------- ui --

    fn ui_state(&self) -> ui::UiState {
        ui::UiState {
            enabled: self.cfg.enabled,
            hidden: self.cloaks.values().filter(|c| !c.dying).count(),
            targets: self.targets.clone(),
            paths: self.cfg.paths.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            palette: self.cfg.palette.clone(),
            auto: !self.always(),
            alttab_no_grid: self.cfg.alttab_no_grid,
            performance: self.cfg.performance,
            notch: self.cfg.notch.clone(),
            teams_audio: self.cfg.teams_audio,
            audio: Some(audio::status()),
            cable: audio::cable_present(),
            teams_bypass: audio::bypass(),
            removing: audio::removing(),
            audio_out: self.cfg.teams_audio_out.clone(),
            audio_out_name: self.cfg.teams_audio_out_name.clone(),
            outputs: audio::outputs(),
            protecting: self.protecting,
            monitors: {
                let free = self.cfg.free_monitor_set();
                let placed = monitors::physical(&self.displays, &self.cfg.monitor_layout);
                let default = monitors::physical(&self.displays, &Default::default());
                self.displays
                    .iter()
                    .zip(placed.iter().zip(&default))
                    .map(|(d, (p, def))| ui::MonitorRow {
                        id: d.id.clone(),
                        name: d.name.clone(),
                        rect: d.rect,
                        primary: d.primary,
                        veiled: !free.contains(&d.id),
                        mm: p.mm,
                        default_mm: [def.mm[0], def.mm[1]],
                        mm_known: d.mm_known,
                    })
                    .collect()
            },
            cursor_physical: self.cfg.cursor_physical,
            cursor_edge: self.cfg.cursor_edge,
            autostart: self.autostart,
            pins: ui::pins::parse(&self.cfg.tray_pins),
        }
    }

    fn notch_infos(&mut self) -> Vec<ui::NotchInfo> {
        let mut out = Vec::with_capacity(self.cloaks.len());
        if self.cfg.notch == "off" {
            return out;
        }
        let compact = self.cfg.notch == "compact";
        for (&target, c) in &self.cloaks {
            let (bounds, scale) = c.bounds();
            // Menus, tooltips, tiny owned popups: still covered, but no eye.
            let tiny = (bounds.w as f32) < 240.0 * scale || (bounds.h as f32) < 100.0 * scale;
            if tiny || win::is_auxiliary(target) {
                continue;
            }
            let name = self.app_names.entry(c.pid).or_insert_with(|| {
                let path = apps::process_path(c.pid);
                path.as_deref()
                    .and_then(apps::display_name)
                    .or_else(|| path.as_deref().map(|p| apps::pretty_exe(&apps::exe_of(p))))
                    .unwrap_or_else(|| "Приложение".into())
            });
            out.push(ui::NotchInfo {
                target,
                above: c.mirror_hwnd(),
                bounds,
                scale,
                app: name.clone(),
                revealed: self.revealed.contains(&target),
                visible: self.protecting && !c.dying && c.is_shown() && !self.screen_free.contains(&target),
                compact,
            });
        }
        out
    }

    fn tick_ui(&mut self, el: &ActiveEventLoop) {
        let state = self.ui_state();
        let infos = self.notch_infos();
        let actions = self.ui.tick(&state, &infos);
        for (&t, c) in self.cloaks.iter_mut() {
            c.notch = self.ui.notch_hwnd(t);
        }
        for a in actions {
            match a {
                ui::UiAction::SetEnabled(on) => self.set_enabled(on),
                ui::UiAction::SetPerformance(on) => {
                    self.cfg.performance = on;
                    self.save_config();
                    self.apply_perf();
                }
                ui::UiAction::SetAltTabNoGrid(on) => {
                    self.cfg.alttab_no_grid = on;
                    self.save_config();
                }
                ui::UiAction::SetNotch(style) => {
                    // Without a notch there is no eye to hide a shown window
                    // again: cover them all.
                    if style == "off" {
                        for t in std::mem::take(&mut self.revealed) {
                            if let Some(c) = self.cloaks.get_mut(&t) {
                                c.set_user_revealed(false);
                            }
                        }
                        self.next_tick = Instant::now();
                    }
                    self.cfg.notch = style;
                    self.save_config();
                }
                ui::UiAction::SetTeamsAudio(on) => {
                    self.cfg.teams_audio = on;
                    self.save_config();
                    self.poll();
                }
                ui::UiAction::InstallAudioDriver => {
                    audio::ensure_cable(self.cfg.teams_audio_device.clone());
                    self.audio_after_install = true;
                }
                ui::UiAction::RemoveAudioDriver => {
                    // Relay off first: it puts Teams' routing back.
                    self.audio_after_install = false;
                    self.cfg.teams_audio = false;
                    self.save_config();
                    self.poll();
                    audio::uninstall_cable(self.cfg.teams_audio_device.clone());
                }
                ui::UiAction::SetAudioOut { id, name } => {
                    // The relay picks it up within a second, no restart.
                    audio::set_output(&id);
                    self.cfg.teams_audio_out = id;
                    self.cfg.teams_audio_out_name = name;
                    self.save_config();
                }
                ui::UiAction::SetPalette(p) => {
                    self.cfg.palette = p;
                    self.palette = self.cfg.palette();
                    self.save_config();
                    self.next_tick = Instant::now();
                }
                ui::UiAction::SetTarget { exe, path, on } => self.set_target(exe, path, on),
                ui::UiAction::SetAutostart(on) => self.autostart = autostart::set(on),
                ui::UiAction::SetPins(ids) => {
                    self.cfg.tray_pins = ids;
                    self.save_config();
                }
                ui::UiAction::RememberPath { exe, path } => {
                    if self.cfg.paths.get(&exe) != Some(&path) {
                        self.cfg.paths.insert(exe, path);
                        self.save_config();
                    }
                }
                ui::UiAction::SetCursorPhysical(on) => {
                    self.cfg.cursor_physical = on;
                    self.save_config();
                    self.apply_cursor();
                }
                ui::UiAction::SetCursorEdge(on) => {
                    self.cfg.cursor_edge = on;
                    self.save_config();
                    self.apply_cursor();
                }
                ui::UiAction::StartAlign => {
                    // Windows' own crossing while the rulers are up.
                    cursor::set_paused(true);
                    let st = self.ui_state();
                    self.ui.open_align(&st);
                }
                ui::UiAction::EndAlign(saved) => {
                    cursor::set_paused(false);
                    if let Some(list) = saved {
                        for (id, p) in list {
                            self.cfg.monitor_layout.insert(id, p);
                        }
                        // Aligning is what the smooth crossing is for.
                        self.cfg.cursor_physical = true;
                        self.save_config();
                        self.apply_cursor();
                    }
                }
                ui::UiAction::SetPrimary(id) => {
                    if !monitors::set_primary(&self.displays, &id) {
                        eprintln!("aobs: couldn't make {id} the primary monitor");
                    }
                    self.displays = monitors::list();
                    self.apply_cursor();
                }
                ui::UiAction::SetMonitorVeil { id, on } => {
                    self.cfg.free_monitors.retain(|m| !m.eq_ignore_ascii_case(&id));
                    if !on {
                        self.cfg.free_monitors.push(id);
                    }
                    self.save_config();
                    self.next_tick = Instant::now();
                }
                ui::UiAction::Reveal { target, on } => {
                    let free = self.screen_free.contains(&target);
                    if let Some(c) = self.cloaks.get_mut(&target) {
                        // On a monitor without the veil it stays shown.
                        c.set_user_revealed(on || free);
                        if on {
                            self.revealed.insert(target);
                        } else {
                            self.revealed.remove(&target);
                        }
                        self.next_tick = Instant::now();
                    }
                }
                ui::UiAction::Quit => self.quit(el),
            }
        }
    }

    /// Add / remove an app from the hide list (from the settings window).
    fn set_target(&mut self, exe: String, path: Option<String>, on: bool) {
        let exe = exe.to_lowercase();
        self.cfg.targets.retain(|t| t.trim().to_lowercase() != exe);
        if on {
            self.cfg.targets.push(exe.clone());
            if let Some(p) = path {
                self.cfg.paths.insert(exe.clone(), p);
            }
        }
        self.save_config();
        if self.targets_from_cli {
            return;
        }
        self.targets = self.cfg.target_set();
        self.pid_cache.clear();
        if on {
            if self.protecting {
                self.rescan_with(false);
            }
        } else {
            let targets = &self.targets;
            for (&hw, c) in self.cloaks.iter_mut() {
                if !still_wanted(targets, hw, c.pid) {
                    c.dying = true;
                    c.reveal.set_target(1.0, 1.3);
                }
            }
            self.next_tick = Instant::now();
        }
    }

    fn quit(&mut self, el: &ActiveEventLoop) {
        self.relay = None; // puts Teams back on its own output
        self.ui = ui::Ui::new();
        self.cloaks.clear();
        self.pool.clear();
        cloak::clear_spare_under();
        self.tray = None;
        el.exit();
    }

    // ------------------------------------------------------------ targets --

    fn is_target(&mut self, hwnd: Hwnd) -> bool {
        if !win::is_coverable(hwnd) {
            return false;
        }
        let pid = win::window_pid(hwnd);
        if pid == 0 || pid == self.own_pid {
            return false;
        }
        if self.targets.contains(EXPLORER) && win::is_file_dialog(hwnd) {
            return true;
        }
        let targets = &self.targets;
        *self
            .pid_cache
            .entry(pid)
            .or_insert_with(|| win::process_name(pid).is_some_and(|n| targets.contains(&n)))
    }

    /// The process is on the hide list (by exe name only).
    fn is_target_pid(&mut self, pid: u32) -> bool {
        if pid == 0 || pid == self.own_pid {
            return false;
        }
        let targets = &self.targets;
        *self
            .pid_cache
            .entry(pid)
            .or_insert_with(|| win::process_name(pid).is_some_and(|n| targets.contains(&n)))
    }

    // ----------------------------------------------------- taskbar previews --

    fn on_preview_popup_shown(&mut self, popup: Hwnd) {
        let proxy = self.proxy.clone();
        self.preview_watch.get_or_insert_with(|| previews::Watcher::start(proxy)).watch(popup);
    }

    fn clear_patches(&mut self) {
        for p in self.patches.drain(..) {
            let shell = p.detach();
            if self.protecting && self.pool.len() < POOL_SIZE {
                self.pool.push(shell);
            }
        }
    }

    /// Titles of every hidden app's top-level windows (minimized ones too:
    /// they still have a preview).
    fn target_titles(&mut self) -> HashSet<String> {
        let mut out = HashSet::new();
        for hwnd in win::top_level_windows() {
            if !win::is_visible(hwnd) {
                continue;
            }
            let pid = win::window_pid(hwnd);
            if self.is_target_pid(pid) || (self.targets.contains(EXPLORER) && win::is_file_dialog(hwnd)) {
                let t = win::window_text(hwnd);
                if !t.is_empty() {
                    out.insert(t);
                }
            }
        }
        out
    }

    /// Does this taskbar button ("Telegram Desktop - 1 running window")
    /// belong to a hidden app?
    fn button_is_target(&mut self, button: &str) -> bool {
        let button = button.to_lowercase();
        let mut pids: HashSet<u32> = HashSet::new();
        for hwnd in win::top_level_windows() {
            let pid = win::window_pid(hwnd);
            if !pids.contains(&pid) && win::is_visible(hwnd) && self.is_target_pid(pid) {
                pids.insert(pid);
            }
        }
        pids.into_iter().any(|pid| {
            let desc = self.display_names.entry(pid).or_insert_with(|| {
                apps::process_path(pid).as_deref().and_then(apps::display_name).map(|s| s.to_lowercase())
            });
            let stem = win::process_name(pid).map(|n| n.trim_end_matches(".exe").to_string());
            [desc.clone(), stem].into_iter().flatten().any(|n| !n.is_empty() && button.starts_with(&n))
        })
    }

    fn on_previews(&mut self, scan: previews::Scan) {
        if !self.protecting || !scan.visible {
            self.clear_patches();
            return;
        }
        let rects: Vec<win::Rect> = if !scan.cards.is_empty() {
            let titles = self.target_titles();
            scan.cards.iter().filter(|c| titles.contains(&c.title)).map(|c| c.rect).collect()
        } else if let Some(b) = scan.button.as_deref() {
            // Cards not loaded yet: go by the button the pointer is on.
            match scan.list {
                Some(list) if self.button_is_target(b) => vec![list],
                _ => Vec::new(),
            }
        } else {
            // Pointer already left the taskbar before the cards loaded: keep
            // whatever is covered now.
            return;
        };
        if self.gpu.is_none() {
            self.gpu = Gpu::new();
        }
        let Some(gpu) = self.gpu.as_ref() else { return };
        // Reuse patches in order; extra ones go back to the pool.
        while self.patches.len() > rects.len() {
            if let Some(p) = self.patches.pop() {
                let shell = p.detach();
                if self.pool.len() < POOL_SIZE {
                    self.pool.push(shell);
                }
            }
        }
        for (p, &r) in self.patches.iter_mut().zip(rects.iter()) {
            p.move_to(gpu, scan.popup_rect, r);
        }
        let t = self.time();
        for &r in rects.iter().skip(self.patches.len()) {
            let shell = match self.pool.pop() {
                Some(s) => s,
                None => match Shell::new(gpu, !self.show_mirror_in_capture, self.palette) {
                    Some(s) => s,
                    None => continue,
                },
            };
            if let Some(p) = Patch::attach(shell, gpu, scan.popup, scan.popup_rect, r, t, self.palette) {
                self.patches.push(p);
            }
        }
        self.next_tick = Instant::now();
    }

    /// `instant`: appear already covered (anything that pops up while we
    /// protect must never be seen, not even during an animation).
    fn cover(&mut self, hwnd: Hwnd, instant: bool) {
        if self.gpu.is_none() {
            self.gpu = Gpu::new();
        }
        let Some(gpu) = self.gpu.as_ref() else { return };
        let shell = match self.pool.pop() {
            Some(s) => s,
            None => match Shell::new(gpu, !self.show_mirror_in_capture, self.palette) {
                Some(s) => s,
                None => return,
            },
        };
        let free = win::visible_bounds(hwnd)
            .is_some_and(|b| monitors::only_on_free(b, &self.displays, &self.cfg.free_monitor_set()));
        // Performance mode has no gathering animation: covered at once.
        let reveal = if free {
            // On a monitor without the veil: shown as is from the start.
            Spring::new(1.0, REVEAL_OMEGA)
        } else if instant || config::perf() {
            Spring::new(0.0, REVEAL_OMEGA)
        } else {
            let mut s = Spring::new(1.0, REVEAL_OMEGA);
            s.set_target(0.0, 0.5);
            s
        };
        let t = self.time();
        let t0 = Instant::now();
        if let Some(c) = Cloak::attach(shell, gpu, hwnd, reveal, t, self.palette) {
            if self.trace {
                trace(&format!("  attach took {:.2} ms", t0.elapsed().as_secs_f64() * 1000.0));
            }
            self.cloaks.insert(hwnd, c);
            if free {
                self.screen_free.insert(hwnd);
            }
            self.watch_pids();
        }
    }

    fn uncover(&mut self, hwnd: Hwnd) {
        self.revealed.remove(&hwnd);
        self.screen_free.remove(&hwnd);
        if let Some(c) = self.cloaks.remove(&hwnd) {
            let pid = c.pid;
            if !self.cloaks.values().any(|o| o.pid == pid) {
                self.app_names.remove(&pid);
            }
            let shell = c.detach();
            if self.protecting && self.pool.len() < POOL_SIZE {
                self.pool.push(shell);
            }
        }
    }

    fn rescan(&mut self) {
        self.rescan_with(true);
    }

    fn rescan_with(&mut self, instant: bool) {
        if self.protecting {
            for hwnd in win::top_level_windows() {
                if !self.cloaks.contains_key(&hwnd) && self.is_target(hwnd) {
                    self.cover(hwnd, instant);
                }
            }
        }
        if let Some(gpu) = self.gpu.as_ref() {
            let gone: Vec<Hwnd> = self
                .cloaks
                .iter_mut()
                .filter_map(|(&h, c)| (!c.sync(gpu, clickguard::holding(h))).then_some(h))
                .collect();
            for h in gone {
                self.uncover(h);
            }
        }
        self.watch_pids();
    }

    fn watch_pids(&mut self) {
        let pids: HashSet<u32> = self.cloaks.values().map(|c| c.pid).collect();
        if let Some(h) = self.hooks.as_mut() {
            h.watch_pids(&pids);
        }
    }

    fn on_win_event(&mut self, ev: WinEv, hwnd: Hwnd) {
        if ev == WinEv::Shown && self.shot_wait_snip {
            let exe = win::process_name(win::window_pid(hwnd));
            if exe.as_deref().is_some_and(shots::is_snip_overlay) {
                // The overlay has frozen the screen; give it a moment, then re-hide.
                let soon = Instant::now() + Duration::from_millis(350);
                self.shot_restore_at = Some(self.shot_restore_at.map_or(soon, |t| t.min(soon)));
                self.shot_wait_snip = false;
            }
        }
        if self.protecting && ev == WinEv::Shown && win::class_name(hwnd) == alttab::SYSTEM_GRID_CLASS {
            alttab::dismiss_system_grid(hwnd, shots::INJECT_MARK);
            return;
        }
        if self.protecting && ev == WinEv::Shown && win::class_name(hwnd) == previews::POPUP_CLASS {
            self.on_preview_popup_shown(hwnd);
            return;
        }
        if ev == WinEv::Hidden && !self.patches.is_empty() && win::class_name(hwnd) == previews::POPUP_CLASS {
            self.clear_patches();
            return;
        }
        match ev {
            WinEv::Shown | WinEv::Restored => {
                if let Some(c) = self.cloaks.get_mut(&hwnd) {
                    if let Some(gpu) = self.gpu.as_ref() {
                        c.on_target_shown(gpu);
                    }
                } else if self.protecting && self.is_target(hwnd) {
                    self.cover(hwnd, true);
                }
                self.release_holds_for_popup(hwnd);
            }
            WinEv::Foreground => {
                // Restored from the taskbar: activation is the earliest sign
                // (measured: FOREGROUND as the window leaves iconic state;
                // first LOCATIONCHANGE ~80 ms and MINIMIZEEND ~110 ms later,
                // the window fully on stream in between). Cover it now; the
                // cloak then follows its growth frame by frame.
                if let (Some(c), Some(gpu)) = (self.cloaks.get_mut(&hwnd), self.gpu.as_ref()) {
                    c.watch(gpu);
                }
                // Any activation can reorder windows: restack everything now.
                for (&h, c) in self.cloaks.iter() {
                    c.restack(clickguard::holding(h));
                }
                if self.protecting && !self.cloaks.contains_key(&hwnd) && self.is_target(hwnd) {
                    self.cover(hwnd, true);
                }
            }
            WinEv::Hidden => {
                if let Some(c) = self.cloaks.get_mut(&hwnd) {
                    c.on_target_hidden();
                }
            }
            WinEv::Minimized => {
                if let Some(c) = self.cloaks.get_mut(&hwnd) {
                    c.on_target_minimized();
                }
            }
            WinEv::Destroyed => self.uncover(hwnd),
            WinEv::MoveEnd => {
                if self.cloaks.contains_key(&hwnd) {
                    self.moved.insert(hwnd); // settle on the final position
                }
            }
            WinEv::MoveStart => {}
            WinEv::Moved => {
                // A drag fires this up to ~1000×/s (gaming mice). Only flag it;
                // `flush_moves` follows the latest position once per loop pass.
                // Syncing per event queued work faster than it drained, and the
                // mirror trailed further and further behind the real window.
                if let Some(c) = self.cloaks.get_mut(&hwnd) {
                    if c.is_minimized() {
                        // Maybe being restored (see `Cloak::watch`).
                        if let Some(gpu) = self.gpu.as_ref() {
                            c.watch(gpu);
                        }
                    } else {
                        self.moved.insert(hwnd);
                    }
                }
            }
        }
    }

    /// A covered app just showed another window (a menu after a click): its
    /// main window's click-hold would keep that cover's mirror lifted above
    /// the new window, hiding it from the user. Drop the hold and put the
    /// cover back right above its own window, under the new one.
    fn release_holds_for_popup(&mut self, hwnd: Hwnd) {
        let Some(pid) = self.cloaks.get(&hwnd).map(|c| c.pid) else { return };
        for (&h, c) in self.cloaks.iter() {
            if h != hwnd && c.pid == pid && clickguard::release(h) {
                c.restack(false);
            }
        }
    }

    fn flush_moves(&mut self) {
        if self.moved.is_empty() {
            return;
        }
        let Some(gpu) = self.gpu.as_ref() else {
            self.moved.clear();
            return;
        };
        for h in self.moved.drain() {
            if let Some(c) = self.cloaks.get_mut(&h) {
                c.sync(gpu, clickguard::holding(h));
            }
        }
    }

    // ---------------------------------------------------------- screenshots --

    fn screenshot_timers(&mut self, now: Instant) {
        if self.shot_replay_at.is_some_and(|t| now >= t) {
            self.shot_replay_at = None;
            shots::replay_print_screen();
            if shots::print_screen_opens_snipping() {
                self.shot_wait_snip = true;
                self.shot_restore_at = Some(now + Duration::from_secs(3));
            } else {
                self.shot_restore_at = Some(now + Duration::from_millis(400));
            }
        }
        if self.shot_restore_at.is_some_and(|t| now >= t) {
            self.shot_restore_at = None;
            self.shot_wait_snip = false;
            shots::set_capture_visible(false);
        }
    }

    /// Windows moved onto / off a monitor whose veil is off: blow the veil
    /// away or gather it back (a window the user showed with the eye stays
    /// shown either way).
    fn follow_free_monitors(&mut self) {
        if self.cloaks.is_empty() {
            return;
        }
        let free = self.cfg.free_monitor_set();
        if free.is_empty() && self.screen_free.is_empty() {
            return;
        }
        for (&h, c) in self.cloaks.iter_mut() {
            if c.dying {
                continue;
            }
            let on_free = monitors::only_on_free(c.bounds().0, &self.displays, &free);
            if on_free == self.screen_free.contains(&h) {
                continue;
            }
            if on_free {
                self.screen_free.insert(h);
            } else {
                self.screen_free.remove(&h);
            }
            if !self.revealed.contains(&h) {
                c.set_user_revealed(on_free);
            }
        }
    }

    // ---------------------------------------------------------------- frame --

    fn tick(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.1);
        self.last_tick = now;

        if self.eye_animating() {
            let p = if config::perf() { 1.0 } else { ((now - self.eye_t0).as_secs_f32() / EYE_ANIM_SECS).min(1.0) };
            let e = p * p * (3.0 - 2.0 * p);
            let lerp = |a: f32, b: f32| a + (b - a) * e;
            self.eye_now = if p >= 1.0 {
                self.eye_to
            } else {
                (lerp(self.eye_from.0, self.eye_to.0), lerp(self.eye_from.1, self.eye_to.1))
            };
            if let (Some(t), Some(icon)) = (&self.tray, self.eye_icon(self.eye_now)) {
                let _ = t.set_icon(Some(icon));
            }
        }

        self.follow_free_monitors();
        if let Some(gpu) = self.gpu.as_ref() {
            let t = (now - self.start).as_secs_f32();
            for (&h, c) in self.cloaks.iter_mut() {
                if config::perf() {
                    // No blowing away / gathering: straight to the end.
                    c.reveal.value = c.reveal.target;
                    c.reveal.velocity = 0.0;
                } else {
                    c.reveal.step(dt);
                }
                c.render(gpu, t, self.palette, clickguard::holding(h));
            }
            for p in self.patches.iter_mut() {
                p.render(gpu, t, self.palette);
            }
        }
        let done: Vec<Hwnd> =
            self.cloaks.iter().filter(|(_, c)| c.dying && c.reveal.value >= 0.999).map(|(&h, _)| h).collect();
        for h in done {
            self.uncover(h);
        }
        if !self.protecting
            && self.cloaks.is_empty()
            && (self.gpu.is_some() || !self.pool.is_empty() || !self.patches.is_empty())
        {
            // Asleep: hand back every overlay, the GPU device and the hooks.
            self.clear_patches();
            self.preview_watch = None;
            self.pool.clear();
            cloak::clear_spare_under();
            self.gpu = None;
            self.hooks = None;
            self._ll_hooks = None;
            // The mirrors are gone; don't re-exclude our UI windows, which
            // stay visible to capture while asleep.
            shots::set_mirrors(std::iter::empty());
            self.shot_replay_at = None;
            self.shot_restore_at = None;
        }
    }
}

/// Marking Explorer also hides every app's Open / Save As dialog.
const EXPLORER: &str = "explorer.exe";

/// Whether an already covered window still belongs to the hide list.
fn still_wanted(targets: &HashSet<String>, hwnd: Hwnd, pid: u32) -> bool {
    (targets.contains(EXPLORER) && win::is_file_dialog(hwnd))
        || win::process_name(pid).is_some_and(|n| targets.contains(&n))
}

/// AOBS_TRACE=1: append timing lines to %TEMP%\aobs_trace.log.
fn trace(line: &str) {
    use std::io::Write;
    let path = std::env::temp_dir().join("aobs_trace.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

fn tray_icon_size() -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
    let s = unsafe { GetSystemMetrics(SM_CXSMICON) };
    s.clamp(16, 64) as u32
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, _el: &ActiveEventLoop) {
        if self.tray.is_none() && self.hooks.is_none() {
            self.init();
        }
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, ev: UserEvent) {
        match ev {
            UserEvent::Win(kind, hwnd, at) => {
                let had = self.cloaks.contains_key(&hwnd);
                self.on_win_event(kind, hwnd);
                if self.trace && !had {
                    if let Some(shown) = self.cloaks.get(&hwnd).and_then(|c| c.shown_at) {
                        // How long the window was up before our overlays appeared.
                        let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
                        let since_show = shown.elapsed().as_millis() as u32;
                        trace(&format!("covered {:?} after {} ms", kind, now.wrapping_sub(at).saturating_sub(since_show)));
                    }
                }
            }
            UserEvent::Tray(TrayIconEvent::Click {
                button: MouseButton::Left | MouseButton::Right,
                button_state: MouseButtonState::Up,
                rect,
                ..
            }) => {
                let icon = win::Rect {
                    x: rect.position.x as i32,
                    y: rect.position.y as i32,
                    w: rect.size.width as i32,
                    h: rect.size.height as i32,
                };
                let state = self.ui_state();
                self.ui.tray_clicked(icon, &state);
            }
            // Cursor reached the icon: build the popup's GPU device in the
            // background so the click opens it instantly.
            UserEvent::Tray(TrayIconEvent::Enter { .. } | TrayIconEvent::Move { .. }) => self.ui.prewarm(),
            UserEvent::Tray(_) => {}
            UserEvent::Previews(scan) => self.on_previews(scan),
            UserEvent::MicChanged => {
                self.mic_active = activity::mic_in_use(&self.mic_ignore);
                if self.mic_active {
                    self.poll(); // arm right now, not at the next tick
                }
            }
            UserEvent::Shot(shots::Shot::PrintScreen) => {
                // One DWM frame or so for the affinity change to land.
                self.shot_replay_at = Some(Instant::now() + Duration::from_millis(60));
            }
            UserEvent::Shot(shots::Shot::Snip) => {
                self.shot_wait_snip = true;
                self.shot_restore_at = Some(Instant::now() + Duration::from_secs(3));
            }
        }
    }

    fn window_event(&mut self, _el: &ActiveEventLoop, _id: WindowId, _event: WindowEvent) {}

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        // First thing: follow moved windows (latest position only).
        self.flush_moves();
        // Minimized targets: catch the restore the moment it happens.
        let mut watching = false;
        if let Some(gpu) = self.gpu.as_ref() {
            for c in self.cloaks.values_mut() {
                watching |= c.watch(gpu);
            }
        }
        let now = Instant::now();
        if now >= self.next_cache_flush {
            self.pid_cache.clear();
            self.stream_pid_cache.clear();
            self.next_cache_flush = now + Duration::from_secs(10);
        }
        if now >= self.next_poll {
            self.poll();
            self.next_poll = now + POLL;
        }

        // Our own windows hide from capture only during a call/stream (or
        // while its veils are still fading out); otherwise they screenshot
        // like any app.
        let hide_ui = self.protecting || !self.cloaks.is_empty();
        if hide_ui != self.ui_capture_hidden {
            self.ui_capture_hidden = hide_ui;
            self.ui.set_capture_hidden(hide_ui);
        }

        // Grid-less Alt+Tab while protecting (its live previews can't be veiled).
        alttab::set_active(self.protecting && self.cfg.alttab_no_grid);
        // Hooks run on this thread and read these lists (asleep: nothing to do).
        if self.protecting || !self.cloaks.is_empty() {
            if self.show_mirror_in_capture {
                shots::set_mirrors(std::iter::empty());
            } else {
                // Notches too, so the user's own screenshots show them.
                let ui_windows = self.ui.hwnds();
                shots::set_mirrors(
                    self.cloaks
                        .values()
                        .map(|c| c.mirror_hwnd())
                        .chain(self.patches.iter().map(|p| p.mirror_hwnd()))
                        .chain(ui_windows),
                );
            }
            clickguard::set_targets(self.cloaks.iter().map(|(&t, c)| (t, c.veil_hwnd(), c.mirror_hwnd())));
            self.screenshot_timers(now);
        }

        // Keep warm shells ready (one per loop turn, so nothing stalls).
        if self.protecting && self.pool.len() < POOL_SIZE {
            if let Some(gpu) = self.gpu.as_ref() {
                if let Some(s) = Shell::new(gpu, !self.show_mirror_in_capture, self.palette) {
                    self.pool.push(s);
                }
            }
        }

        let animating = self.eye_animating() || self.cloaks.values().any(|c| !c.reveal.is_settled());
        let rendering = animating
            || !self.cloaks.is_empty()
            || !self.patches.is_empty()
            || (!self.protecting && self.gpu.is_some());
        if rendering && now >= self.next_tick {
            self.tick();
            self.next_tick = now + if animating { FRAME_ANIM } else { FRAME_IDLE };
        }
        // Tray popup, settings window, notches (input, springs, hover polling).
        // Desktop shortcut (or `--open`): show the settings window.
        if ui::ipc::take_open_request() {
            let state = self.ui_state();
            self.ui.open_settings(&state);
        }
        self.tick_ui(el);

        let mut wake = self.next_poll;
        if rendering {
            wake = wake.min(self.next_tick);
        }
        if let Some(t) = self.ui.next_frame() {
            wake = wake.min(t);
        }
        for t in [self.shot_replay_at, self.shot_restore_at].into_iter().flatten() {
            wake = wake.min(t);
        }
        if self.protecting && self.pool.len() < POOL_SIZE {
            wake = now;
        }
        if watching {
            wake = wake.min(now + RESTORE_POLL);
        }
        // A 4 ms wait only holds with a 1 ms system timer (default ~15.6 ms).
        if watching != self.fine_timer {
            win::fine_timer(watching);
            self.fine_timer = watching;
        }
        el.set_control_flow(ControlFlow::WaitUntil(wake));
    }
}

/// `aobs --render-settings <dir>`: the settings window, drawn offscreen
/// into PNGs (never shown on screen) for checking the design.
fn render_settings(dir: std::path::PathBuf) {
    use audio::Status as A;
    ui::snapshot::HEADLESS.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = std::fs::create_dir_all(&dir);
    let Some(g) = ui::gfx::Gfx::new() else { return eprintln!("no gfx") };
    let base = ui::UiState {
        enabled: true,
        targets: ["telegram.exe".to_string()].into_iter().collect(),
        palette: "mist".into(),
        auto: true,
        pins: vec![ui::pins::Pin::AltTab],
        ..Default::default()
    };
    let st = |teams: bool, audio: A, cable: Option<bool>| ui::UiState {
        teams_audio: teams,
        audio: Some(audio),
        cable,
        ..base.clone()
    };
    let cases = [
        ("1-main", false, st(true, A::Idle, Some(true))),
        ("1b-performance", false, ui::UiState { performance: true, ..st(true, A::Idle, Some(true)) }),
        ("2-demo-on", true, st(true, A::Running, Some(true))),
        ("3-demo-off", true, st(false, A::Idle, Some(true))),
        ("4-demo-no-driver", true, st(false, A::Idle, Some(false))),
        ("5-demo-installing", true, st(false, A::Installing, Some(false))),
        ("6-demo-reboot", true, st(false, A::NeedsReboot, Some(false))),
        ("6b-demo-bypass", true, ui::UiState { teams_bypass: true, ..st(true, A::Running, Some(true)) }),
        ("6c-demo-removing", true, ui::UiState { removing: true, ..st(false, A::Idle, Some(true)) }),
    ];
    // The tray popup, as if opened from an icon at the bottom right.
    let icon = win::Rect { x: 1800, y: 1060, w: 24, h: 24 };
    if let Some(mut p) = popup::Popup::open(&g, icon, &base) {
        let path = dir.join("popup.png");
        p.debug_snapshot(&g, &base, path.clone());
        println!("{}", path.display());
    }
    for (name, demo, state) in cases {
        let Some(mut s) = settings::Settings::open(&g, &state) else { continue };
        s.debug_page(demo);
        for _ in 0..90 {
            s.tick(&g, 1.0 / 60.0, &state);
        }
        let path = dir.join(format!("{name}.png"));
        s.debug_snapshot(&g, &state, path.clone());
        println!("{}", path.display());
    }
    // Tray pins: the sheet (adding, then a row lifted), the manager page,
    // the main page's bottom, and the popup itself.
    {
        use ui::pins::Pin;
        let two_mons = vec![
            ui::MonitorRow { id: "a".into(), name: "MAG 255F E20".into(), rect: win::Rect { x: 0, y: 0, w: 2560, h: 1440 }, primary: true, veiled: true, mm: [0.0, 0.0, 597.0, 336.0], default_mm: [0.0, 0.0], mm_known: true },
            ui::MonitorRow { id: "b".into(), name: "DELL P2419H".into(), rect: win::Rect { x: 2560, y: 180, w: 1920, h: 1080 }, primary: false, veiled: false, mm: [597.0, 40.0, 527.0, 296.0], default_mm: [597.0, 40.0], mm_known: true },
        ];
        let paths = config::load().paths.into_iter().collect();
        let state = ui::UiState {
            pins: vec![Pin::AltTab, Pin::app("telegram.exe"), Pin::mon("b")],
            monitors: two_mons.clone(),
            paths,
            ..st(true, A::Idle, Some(true))
        };
        for name in ["t1-main-bottom", "t2-sheet-new", "t2b-sheet-opening", "t3-sheet-drag", "t4-tray-page", "t5-tray-page-drag", "t6-main-top"] {
            let Some(mut s) = settings::Settings::open(&g, &state) else { continue };
            match name {
                "t2-sheet-new" | "t2b-sheet-opening" | "t3-sheet-drag" => s.debug_pin_sheet(Pin::Autostart, &state, false),
                "t4-tray-page" | "t5-tray-page-drag" => s.debug_tray_page(),
                _ => {}
            }
            for _ in 0..90 {
                s.tick(&g, 1.0 / 60.0, &state);
            }
            if name == "t1-main-bottom" {
                // After the app scan grew the list; settles at the end.
                s.debug_scroll(10_000.0);
                for _ in 0..90 {
                    s.tick(&g, 1.0 / 60.0, &state);
                }
            }
            if name == "t2b-sheet-opening" {
                s.debug_sheet_t(0.9);
            }
            if name.ends_with("drag") {
                s.debug_drag();
                for _ in 0..40 {
                    s.tick(&g, 1.0 / 60.0, &state);
                }
            }
            let path = dir.join(format!("{name}.png"));
            s.debug_snapshot(&g, &state, path.clone());
            println!("{}", path.display());
        }
        // Rows opening and collapsing on the tray page, mid-way.
        for (name, toggle, frames) in [("t8-unpin-mid", Pin::app("telegram.exe"), 7), ("t9-pin-mid", Pin::Perf, 7)] {
            let Some(mut s) = settings::Settings::open(&g, &state) else { continue };
            s.debug_tray_page();
            for _ in 0..90 {
                s.tick(&g, 1.0 / 60.0, &state);
            }
            s.debug_toggle_pin(toggle);
            let mut pins = state.pins.clone();
            if pins.contains(&toggle) {
                pins.retain(|q| *q != toggle);
            } else {
                pins.push(toggle);
            }
            let after = ui::UiState { pins, ..state.clone() };
            for _ in 0..frames {
                s.tick(&g, 1.0 / 60.0, &after);
            }
            let path = dir.join(format!("{name}.png"));
            s.debug_snapshot(&g, &after, path.clone());
            println!("{}", path.display());
        }
        let state = ui::UiState { pins: vec![Pin::AltTab, Pin::app("telegram.exe"), Pin::mon("b"), Pin::Audio, Pin::Edge, Pin::Align], cable: Some(false), ..state.clone() };
        if let Some(mut p) = popup::Popup::open(&g, win::Rect { x: 1700, y: 1060, w: 24, h: 24 }, &state) {
            for _ in 0..60 {
                p.tick(&g, 1.0 / 60.0, &state);
            }
            let path = dir.join("t7-popup.png");
            p.debug_snapshot(&g, &state, path.clone());
            println!("{}", path.display());
        }
    }
    // The Teams how-to page.
    let state = ui::UiState { teams_bypass: true, ..st(true, A::Running, Some(true)) };
    if let Some(mut s) = settings::Settings::open(&g, &state) {
        s.debug_howto();
        for _ in 0..90 {
            s.tick(&g, 1.0 / 60.0, &state);
        }
        let path = dir.join("6d-howto.png");
        s.debug_snapshot(&g, &state, path.clone());
        println!("{}", path.display());
    }
    // The output picker: headset picked, then the headset unplugged.
    let outputs = audio::Outputs {
        list: vec![
            ("{mon}".into(), "MAG 255F E20 (NVIDIA High Definition Audio)".into()),
            ("{g435}".into(), "Наушники гарнитуры (G435 Wireless Gaming Headset)".into()),
            ("{rtk}".into(), "Speaker (Realtek(R) Audio)".into()),
        ],
        default: "MAG 255F E20 (NVIDIA High Definition Audio)".into(),
    };
    let picked = ui::UiState {
        audio_out: "{g435}".into(),
        audio_out_name: "Наушники гарнитуры (G435 Wireless Gaming Headset)".into(),
        outputs: outputs.clone(),
        ..st(true, A::Running, Some(true))
    };
    let unplugged = ui::UiState {
        outputs: audio::Outputs { list: outputs.list[..1].to_vec(), ..outputs.clone() },
        ..picked.clone()
    };
    for (name, state, picker) in [
        ("6e-demo-out", &picked, false),
        ("6f-outs", &picked, true),
        ("6g-demo-out-unplugged", &unplugged, false),
        ("6h-outs-unplugged", &unplugged, true),
    ] {
        let Some(mut s) = settings::Settings::open(&g, state) else { continue };
        if picker {
            s.debug_outs();
        } else {
            s.debug_page(true);
        }
        for _ in 0..90 {
            s.tick(&g, 1.0 / 60.0, state);
        }
        let path = dir.join(format!("{name}.png"));
        s.debug_snapshot(&g, state, path.clone());
        println!("{}", path.display());
    }
    // Several monitors: main page row, then the page with two and three.
    // Pretend mm: a 27" 1440p, a 24" 1080p, a 27" 1440p turned upright.
    let mon = |id: &str, name: &str, x: i32, y: i32, w: i32, h: i32, primary: bool, veiled: bool| {
        let k = if w.max(h) == 2560 { 597.0 / 2560.0 } else { 527.0 / 1920.0 };
        ui::MonitorRow {
            id: id.into(),
            name: name.into(),
            rect: win::Rect { x, y, w, h },
            primary,
            veiled,
            mm: [x as f32 * k, y as f32 * k, w as f32 * k, h as f32 * k],
            default_mm: [x as f32 * k, y as f32 * k],
            mm_known: true,
        }
    };
    let two = vec![
        mon("a", "MAG 255F E20", 0, 0, 2560, 1440, true, true),
        mon("b", "DELL P2419H", 2560, 180, 1920, 1080, false, false),
    ];
    let three = vec![
        mon("c", "LG ULTRAGEAR", -1080, -240, 1080, 1920, false, true),
        mon("a", "MAG 255F E20", 0, 0, 2560, 1440, true, true),
        mon("b", "DELL P2419H", 2560, 180, 1920, 1080, false, false),
    ];
    // This PC's real monitors.
    let displays = monitors::list();
    let placed = monitors::physical(&displays, &config::load().monitor_layout);
    let real: Vec<ui::MonitorRow> = displays
        .into_iter()
        .zip(placed)
        .map(|(d, p)| ui::MonitorRow {
            id: d.id,
            name: d.name,
            rect: d.rect,
            primary: d.primary,
            veiled: true,
            mm: p.mm,
            default_mm: [p.mm[0], p.mm[1]],
            mm_known: d.mm_known,
        })
        .collect();
    for d in monitors::list() {
        println!("monitor {} '{}' {:?} {:.0}x{:.0} mm edid={} scale={}", d.gdi, d.name, d.rect, d.mm.0, d.mm.1, d.mm_known, d.scale);
    }
    for (name, mons, page) in [
        ("7a-main-monitors", &two, false),
        ("7b-monitors", &two, true),
        ("7c-monitors-3", &three, true),
        ("7d-monitors-this-pc", &real, true),
        ("7e-monitors-scrolled", &real, true),
        ("7f-ask-primary", &two, true),
    ] {
        let state = ui::UiState { monitors: mons.clone(), cursor_edge: name.ends_with("scrolled"), pins: if name == "7b-monitors" { vec![ui::pins::Pin::Edge, ui::pins::Pin::Align] } else { Vec::new() }, ..st(true, A::Idle, Some(true)) };
        let Some(mut s) = settings::Settings::open(&g, &state) else { continue };
        if page {
            s.debug_monitors();
            if name.ends_with("scrolled") {
                s.debug_sub_scroll(10_000.0);
            }
            if name.ends_with("ask-primary") {
                s.debug_sub_scroll(10_000.0);
                s.debug_ask_primary(1);
            }
        } else {
            s.debug_scroll(10_000.0);
        }
        for _ in 0..90 {
            s.tick(&g, 1.0 / 60.0, &state);
        }
        let path = dir.join(format!("{name}.png"));
        s.debug_snapshot(&g, &state, path.clone());
        println!("{}", path.display());
    }
    // The rulers over this PC's monitors.
    {
        let state = ui::UiState { monitors: real.clone(), ..st(true, A::Idle, Some(true)) };
        let mut hub = ui::Ui::new();
        for p in hub.debug_align(&state, &dir) {
            println!("{}", p.display());
        }
    }
    // Notch over a hidden window: at rest and open, hidden and shown.
    for (name, revealed, open, compact) in [
        ("n1-rest", false, false, false),
        ("n2-rest-shown", true, false, false),
        ("n3-open", false, true, false),
        ("n4-open-shown", true, true, false),
        ("n5-compact-rest", false, false, true),
        ("n6-compact-rest-shown", true, false, true),
        ("n7-compact-open", false, true, true),
    ] {
        let info = ui::NotchInfo {
            target: Default::default(),
            above: Default::default(),
            bounds: win::Rect { x: 0, y: 0, w: 1200, h: 800 },
            scale: 1.5,
            app: "Telegram Desktop".into(),
            revealed,
            visible: true,
            compact,
        };
        if let Some(mut n) = notch::Notch::new(&g, &info) {
            let path = dir.join(format!("{name}.png"));
            n.debug_snapshot(&g, &info, open, path.clone());
            println!("{}", path.display());
        }
    }
    // Veil picker: hover the middle thumbnail and let its mist play.
    gpu::bytecode();
    let state = st(true, A::Idle, Some(true));
    if let Some(mut s) = settings::Settings::open(&g, &state) {
        for _ in 0..30 {
            s.tick(&g, 1.0 / 60.0, &state);
        }
        s.debug_snapshot(&g, &state, dir.join("7-veil-rest.png"));
        // Notch previews: scrolled into view, then the eye one hovered.
        s.debug_scroll(230.0);
        s.tick(&g, 1.0 / 60.0, &state);
        s.debug_snapshot(&g, &state, dir.join("p1-notch-previews.png"));
        for (i, n) in [(0, "p2-notch-hover-eye"), (1, "p3-notch-hover-slim")] {
            s.debug_hover_notch(i);
            for _ in 0..40 {
                s.tick(&g, 1.0 / 60.0, &state);
            }
            s.debug_snapshot(&g, &state, dir.join(format!("{n}.png")));
        }
        s.debug_scroll(0.0);
        s.tick(&g, 1.0 / 60.0, &state);
        s.debug_hover_veil(1);
        for (n, frames) in [("8-veil-hover-a", 40), ("9-veil-hover-b", 60)] {
            for _ in 0..frames {
                s.tick(&g, 1.0 / 60.0, &state);
            }
            let path = dir.join(format!("{n}.png"));
            s.debug_snapshot(&g, &state, path.clone());
            println!("{}", path.display());
        }
    }
}

/// Only one aobs at a time: two copies each keep stacking their own overlays
/// right above the same window and fight over z-order every frame, which
/// churns the window manager hard enough to make the covered app stall
/// ("Not responding") while it's being dragged.
/// Returns the mutex handle (keep it alive), or None if another copy runs.
fn single_instance() -> Option<windows::Win32::Foundation::HANDLE> {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    if std::env::var_os("AOBS_ALLOW_MULTI").is_some() {
        return Some(Default::default());
    }
    let h = unsafe { CreateMutexW(None, true, w!("Local\\aobs-single-instance")) }.ok()?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return None;
    }
    Some(h)
}

fn main() {
    if std::env::args().any(|a| a == "--audio-probe") {
        return audio::probe();
    }
    if let Some(dir) = std::env::args().skip_while(|a| a != "--render-settings").nth(1) {
        return render_settings(std::path::PathBuf::from(dir));
    }
    if let Some(dir) = std::env::args().skip_while(|a| a != "--bench-veil").nth(1) {
        let base = std::env::args().skip_while(|a| a != "--bench-veil").nth(2);
        return bench::run(std::path::Path::new(&dir), base.as_deref().map(std::path::Path::new));
    }
    if std::env::args().any(|a| a == "--audio-sweep") {
        return audio::sweep_now();
    }
    if std::env::args().any(|a| a == "--audio-tone") {
        return audio::tone();
    }
    if std::env::args().any(|a| a == "--install-cable") {
        return audio::install_cable_now();
    }
    if std::env::args().any(|a| a == "--audio-relay-test") {
        return audio::relay_test();
    }
    let Some(_instance) = single_instance() else {
        // Already running (e.g. the desktop shortcut): bring its window up.
        ui::ipc::ask_running_to_open();
        return;
    };
    autostart::repair();
    let mut cfg = config::load();
    if !config::path().exists() {
        config::save(&cfg);
    }
    let mut cli_targets = Vec::new();
    let mut force_always = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--target" => {
                if let Some(t) = args.next() {
                    cli_targets.push(t.to_lowercase());
                }
            }
            "--always" => force_always = true,
            // Testing: protect even if switched off in the config (not saved).
            "--force-on" => cfg.enabled = true,
            "--open" => ui::ipc::request_open(),
            _ => {}
        }
    }

    let event_loop = EventLoop::<UserEvent>::with_user_event().build().expect("event loop");
    let proxy = event_loop.create_proxy();
    {
        let p = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e| {
            let _ = p.send_event(UserEvent::Tray(e));
        }));
    }
    config::set_perf(cfg.performance);
    let mut app = App::new(proxy, cfg, cli_targets, force_always);
    event_loop.run_app(&mut app).expect("run");
}
