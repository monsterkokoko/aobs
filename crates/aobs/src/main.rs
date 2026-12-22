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
//!   --list-devices         print the keyboards / mice found (see `devices`)
//!   --render-devart <dir>  the device drawings alone, big, as PNGs
//!   --render-agents <dir>  the agent notch and the "ИИ-агенты" page, as PNGs
//!   --render-sensors <dir> the "Датчики" page and the popup with sensors pinned
//!   --render-trayicons <dir>  sensor / charge tray icons, blown up
//!   --stats                print what `sysstats` reads on this PC
//!   --agent claude|codex   run as an AI agent's hook (see `agents`)
//!   --say <text>           put a message in the agent notch

#[macro_use]
mod i18n;
mod actions;
mod admin;
mod activity;
mod align;
mod alttab;
mod audio;
mod bench;
mod chime;
mod apps;
mod applog;
mod autostart;
mod clickguard;
mod cloak;
mod config;
mod cursor;
mod devices;
mod gpu;
mod headset;
mod hooks;
mod icon;
mod llhooks;
mod mediakeys;
mod memclean;
mod micfx;
mod monitors;
mod agent_island;
mod agents;
mod claude_spark;
mod codex_mark;
mod island;
mod notch;
mod overlay;
mod popup;
mod previews;
mod settings;
mod shape;
mod shots;
mod stat_tray;
mod sysstats;
mod taskbar;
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
    /// Keyboards / mice changed (see `devices`).
    Devices,
    /// The volume knob asked for something (see `mediakeys`).
    Key(mediakeys::KeyEvent),
    /// «Run as admin» was switched: whether the task is there now.
    Admin(bool),
}

const FRAME_ANIM: Duration = Duration::from_micros(16_667); // 60 fps while animating
const FRAME_IDLE: Duration = Duration::from_micros(33_333); // 30 fps is plenty for capture
const POLL: Duration = Duration::from_millis(1000);
/// Put the key hook back this often (see `rearm_key_hook`).
const KEY_HOOK_REARM: Duration = Duration::from_secs(5 * 60);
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
    /// What the AI agents told (see `agents`) and whether their hooks are
    /// in (None = that agent isn't installed), checked now and then.
    agent_hub: agents::Hub,
    agent_hooks: (Option<bool>, Option<bool>, bool),
    next_agent_check: Instant,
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
    /// Sensors and charges standing in the tray as icons of their own.
    stat_tray: stat_tray::StatTray,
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
    /// Starts as admin (the task is there; see `admin`).
    run_as_admin: bool,
    /// Making / dropping that task (UAC may be waiting).
    admin_busy: bool,
    /// Physical cursor crossing (config `cursor_physical`, 2+ monitors).
    cursor_hook: Option<cursor::CursorHook>,
    /// Knob and remapped keys of the active profile (see `mediakeys`).
    key_hook: Option<mediakeys::KeyHook>,
    /// The hook above also catches mouse buttons.
    key_hook_mouse: bool,
    /// The hook was last set up with settings reading a combination.
    key_capture_hook: bool,
    /// When that hook went in: Windows may drop it silently (a slow
    /// answer, sleep), so it's put back every few minutes.
    key_hook_at: Instant,
    /// The last poll: a long gap means the PC slept.
    last_poll_at: Instant,
    /// "DPI shift" is held: mice run at their shift DPI.
    dpi_shift: bool,
    /// Keyboards, mice, headsets (see `devices`) and their last list.
    devices: Option<devices::Devices>,
    dev_list: Vec<devices::Device>,
    /// A profile switched on because its app is in front (else the one
    /// chosen by hand, `cfg.devices.active`).
    auto_profile: Option<usize>,
    /// The profile just changed: show the island on the next UI tick.
    show_profile: bool,
    /// What a key asked the UI to do (a switch it flips), run with the
    /// next tick's own actions.
    key_actions: Vec<ui::UiAction>,
    /// …and the switch the island shows then (where it went, or why not).
    show_pin: Option<(ui::pins::Pin, bool, Option<&'static str>)>,
    /// Devices told of their low battery (see `devices::newly_low`).
    low_told: std::collections::HashSet<String>,
    /// The exe in front at the last check (auto profiles switch on change).
    fg_exe: String,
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
    /// The microphone effect: watching it fall back, "hear yourself", and
    /// when its view (registry, mic list) was last refreshed.
    mic_watch: micfx::Watch,
    listen: Option<audio::Listen>,
    next_mic_refresh: Instant,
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
            agent_hub: agents::Hub::default(),
            agent_hooks: (None, None, false),
            next_agent_check: Instant::now(),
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
            stat_tray: Default::default(),
            ui: ui::Ui::new(),
            revealed: HashSet::new(),
            app_names: HashMap::new(),
            displays: monitors::list(),
            screen_free: HashSet::new(),
            cursor_hook: None,
            key_hook: None,
            key_hook_mouse: false,
            key_capture_hook: false,
            key_hook_at: now,
            last_poll_at: now,
            dpi_shift: false,
            devices: None,
            dev_list: Vec::new(),
            auto_profile: None,
            show_profile: false,
            key_actions: Vec::new(),
            show_pin: None,
            low_told: Default::default(),
            fg_exe: String::new(),
            autostart: autostart::is_on(),
            run_as_admin: admin::is_on(),
            admin_busy: false,
            placed: Vec::new(),
            relay: None,
            audio_after_install: false,
            mic_watch: micfx::Watch::default(),
            listen: None,
            next_mic_refresh: now,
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
            (false, _) => i18n::tr("aobs — выключено"),
            (true, true) if self.always() => i18n::tr("aobs — скрываю на демонстрации"),
            (true, true) => i18n::tr("aobs — скрываю: идёт звонок или стрим"),
            (true, false) => i18n::tr("aobs — сплю, жду звонка или стрима"),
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
        agents::start_server(ui::ipc::wake);
        agents::repoint();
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
        let p = self.proxy.clone();
        self.devices = Some(devices::Devices::start(move || {
            let _ = p.send_event(UserEvent::Devices);
        }));
        let p = std::sync::Mutex::new(self.proxy.clone());
        mediakeys::set_sink(move |e| {
            if let Ok(p) = p.lock() {
                let _ = p.send_event(UserEvent::Key(e));
            }
        });
        headset::start();
        if self.cfg.migrate() {
            self.save_config();
        }
        self.apply_profile(false);
        let d = &self.cfg.devices;
        applog::line(&format!(
            "running: {} profile(s), active \"{}\", knob press \"{}\", turn \"{}\", {} pin(s); key hook {}",
            d.profiles.len(),
            d.profiles.get(self.profile_now()).map_or("", |p| p.name.as_str()),
            d.profiles.get(self.profile_now()).map_or("", |p| p.knob_press.as_str()),
            d.profiles.get(self.profile_now()).map_or("", |p| p.knob_turn.as_str()),
            self.cfg.tray_pins.len(),
            self.hook_state(),
        ));
        self.poll();
    }

    // ------------------------------------------------------- arming/sleep --

    /// Once a second: config changes, call/stream detection, missed windows.
    /// Mic state is cached and refreshed only when Windows reports a change.
    fn poll(&mut self) {
        let t0 = Instant::now();
        self.reload_config_if_changed();
        self.displays = monitors::list();
        if self.displays.len() >= 2 && !self.cfg.monitors_seen {
            self.cfg.monitors_seen = true;
            config::save(&self.cfg);
        }
        self.apply_cursor();
        self.auto_switch_profile();
        self.rearm_key_hook();
        self.poll_mic();
        self.sync_tray_icons();
        // The taskbar's look (also follows a hand-edited config).
        taskbar::push(&self.cfg.taskbar);
        taskbar::refresh_view();
        // Task Manager / other tools can drop the entry: keep the switch true.
        self.autostart = autostart::is_on();
        // Hooks can be edited by hand (or by the agent itself).
        if Instant::now() >= self.next_agent_check {
            self.agent_hooks = agents::hook_states();
            self.next_agent_check = Instant::now() + Duration::from_secs(5);
        }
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
        let devices_before = self.cfg.devices.clone();
        self.cfg = config::Config { enabled: self.cfg.enabled, ..fresh };
        if !i18n::forced() {
            i18n::apply(&self.cfg.lang);
        }
        self.cfg.devices.fix();
        self.apply_perf();
        if self.cfg.devices != devices_before {
            self.apply_profile(false);
        }
    }

    // ------------------------------------------------------------ devices --

    /// The profile in effect: an app's, or the one chosen by hand.
    fn profile_now(&self) -> usize {
        let n = self.cfg.devices.profiles.len();
        self.auto_profile.filter(|&i| i < n).unwrap_or(self.cfg.devices.active.min(n.saturating_sub(1)))
    }

    /// The key hook and its map for the profile in effect: in while the
    /// profile changes some key or settings reads a combination. Returns
    /// whether mouse buttons are bound.
    fn sync_key_hook(&mut self) -> bool {
        let i = self.profile_now();
        let Some(p) = self.cfg.devices.profiles.get(i) else { return false };
        let map = mediakeys::KeyMap::of(p, &self.cfg.devices);
        let capture = mediakeys::KEY_CAPTURE.load(std::sync::atomic::Ordering::Relaxed);
        self.key_capture_hook = capture;
        let plain = map.is_plain() && !capture;
        let mouse = map.needs_mouse();
        mediakeys::set_map(map);
        if plain != self.key_hook.is_none() || (!plain && mouse != self.key_hook_mouse) {
            self.key_hook = None; // unhook first
            self.key_hook = (!plain).then(|| mediakeys::KeyHook::start(mouse));
            self.key_hook_mouse = mouse;
            self.key_hook_at = Instant::now();
            applog::line(&format!("key hook: {}", self.hook_state()));
        }
        mouse
    }

    /// Bring the hook and the devices to the profile in effect; `indicate`:
    /// it just changed, show it on the keyboard.
    fn apply_profile(&mut self, indicate: bool) {
        let i = self.profile_now();
        let Some(p) = self.cfg.devices.profiles.get(i).cloned() else { return };
        let mouse = self.sync_key_hook();
        if !mouse {
            self.dpi_shift = false;
        }
        if let Some(d) = &self.devices {
            let mut dpi: std::collections::HashMap<String, u16> = p.dpi.iter().map(|(k, v)| (k.clone(), *v)).collect();
            if self.dpi_shift {
                for dev in self.dev_list.iter().filter(|d| d.dpi.is_some()) {
                    dpi.insert(dev.id.clone(), p.dpi_shift.get(&dev.id).copied().unwrap_or(devices::DPI_SHIFT));
                }
            }
            // Into the mouse's memory: the profile's own DPI (never the shift).
            let onboard = self
                .dev_list
                .iter()
                .filter(|dev| dev.onboard && self.cfg.devices.onboard.contains(&dev.id))
                .filter_map(|dev| {
                    let now = dev.dpi?.now;
                    Some((
                        dev.id.clone(),
                        devices::Onboard {
                            dpi: p.dpi.get(&dev.id).copied().unwrap_or(now),
                            levels: devices::dpi_stages(&p, dev),
                            rate: p.rate.get(&dev.id).copied().or(dev.rate),
                        },
                    ))
                })
                .collect();
            d.want(devices::Want {
                light: Some((p.light[0], p.light[1], p.light[2])),
                dpi,
                rate: p.rate.iter().map(|(k, v)| (k.clone(), *v)).collect(),
                onboard,
            });
            if indicate {
                d.blink(i + 1, &self.cfg.devices.indicate);
            }
        }
        if indicate && self.cfg.devices.indicate_screen {
            self.show_profile = true;
        }
    }

    /// A key flips one of the app's switches (a tray pin), as its tray row
    /// would; the island shows where it went, a mic effect also sounds.
    fn flip_pin(&mut self, pin: ui::pins::Pin) {
        applog::line(&format!("key: switch {}", pin.id()));
        if pin.is_info() {
            return;
        }
        let state = self.ui_state();
        let was = pin.value(&state);
        let avail = pin.available(&state);
        let (on, note) = if avail {
            let on = !was;
            if let Some(a) = pin.action(on, &state) {
                self.key_actions.push(a);
            }
            (on, None)
        } else {
            (was, Some(pin.why_not()).filter(|w| !w.is_empty()))
        };
        if self.cfg.devices.bind_sound {
            if let Some(s) = chime_of(pin, on, avail) {
                chime::play(s);
            }
        }
        if self.cfg.devices.indicate_binds && !pin.is_button() {
            self.show_pin = Some((pin, on, note));
        }
    }

    /// A device just ran down to its notice level: the island says so.
    /// Keep the sensors and charges the user put in the tray there (and
    /// the sensors sampled while anything shows them).
    fn sync_tray_icons(&mut self) {
        use ui::pins::Pin;
        let icons = ui::pins::parse(&self.cfg.tray_icons);
        let pinned = ui::pins::parse(&self.cfg.tray_pins);
        if icons.iter().chain(&pinned).any(|p| p.sensor().is_some()) {
            sysstats::touch();
        }
        let stats = sysstats::get();
        let grey = ui::gfx::rgba(0.55, 0.55, 0.58, 1.0);
        let mut wanted = Vec::new();
        for p in icons {
            if let Some(s) = p.sensor() {
                let text = stats.short(s);
                let detail = stats.detail(s).unwrap_or_else(|| i18n::tr("нет данных").into());
                let name = match s {
                    sysstats::Stat::Cpu | sysstats::Stat::CpuTemp if !stats.cpu_name.is_empty() => format!("
{}", stats.cpu_name),
                    sysstats::Stat::Gpu | sysstats::Stat::GpuTemp if !stats.gpu_name.is_empty() => format!("
{}", stats.gpu_name),
                    _ => String::new(),
                };
                let (frame, hot) = stat_tray::Frame::of(s);
                wanted.push(stat_tray::Want {
                    id: p.id(),
                    look: stat_tray::Look {
                        frame,
                        hot,
                        dim: text.is_none(),
                        text: text.unwrap_or_else(|| "—".into()),
                        level: Some(stats.level(s).unwrap_or(0.0)),
                        color: ui::pins::stat_color(s, &stats),
                    },
                    tip: format!("{} · {detail}{name}", s.label()),
                });
            } else if let Pin::Bat(sym) = p {
                let id = sym.get();
                let dev = self.dev_list.iter().find(|d| d.id == id);
                let name = dev.map_or_else(|| i18n::tr("Девайс").to_string(), |d| d.name.clone());
                let bat = dev.filter(|d| d.online).and_then(|d| d.battery);
                let look = match bat {
                    Some(b) => stat_tray::Look {
                        text: b.pct.to_string(),
                        level: Some(b.pct as f32 / 100.0),
                        color: if b.pct <= 15 {
                            ui::gfx::hex(0xff453a, 1.0)
                        } else if b.pct <= 30 && !b.charging {
                            ui::gfx::hex(0xff9f0a, 1.0)
                        } else {
                            ui::gfx::hex(0x34c759, 1.0)
                        },
                        dim: false,
                        frame: stat_tray::Frame::Battery,
                        hot: false,
                    },
                    None => stat_tray::Look {
                        text: "—".into(),
                        level: Some(0.0),
                        color: grey,
                        dim: true,
                        frame: stat_tray::Frame::Battery,
                        hot: false,
                    },
                };
                let tip = match bat {
                    Some(b) if b.charging => tf!("{} · {}% · заряжается", name, b.pct),
                    Some(b) => format!("{name} · {}%", b.pct),
                    None => tf!("{} · не в сети", name),
                };
                wanted.push(stat_tray::Want { id: p.id(), look, tip });
            }
        }
        self.stat_tray.sync(wanted, self.icon_size);
    }

    fn tell_low_battery(&mut self) {
        let low: Vec<island::LowBattery> = devices::newly_low(&self.dev_list, &self.cfg.devices.battery_alert, &mut self.low_told)
            .into_iter()
            .map(|d| island::LowBattery { name: d.name.strip_prefix("Logitech ").unwrap_or(&d.name).to_string(), kind: d.kind, pct: d.battery.map_or(0, |b| b.pct) })
            .collect();
        for b in low {
            applog::line(&format!("low battery: {} {}%", b.name, b.pct));
            self.ui.show_battery(b);
        }
    }

    fn hook_state(&self) -> String {
        match &self.key_hook {
            None => "off (profile changes nothing)".into(),
            Some(h) if !h.ok() => "FAILED to install".into(),
            Some(_) if self.key_hook_mouse => "on (keys + mouse)".into(),
            Some(_) => "on (keys)".into(),
        }
    }

    /// Put the key hook back now and then, and after sleep: Windows drops
    /// a low-level hook silently, and the knob would just mute again.
    fn rearm_key_hook(&mut self) {
        let now = Instant::now();
        let slept = now - self.last_poll_at > Duration::from_secs(15);
        self.last_poll_at = now;
        let Some(h) = &self.key_hook else { return };
        let due = slept || !h.ok() || now - self.key_hook_at > KEY_HOOK_REARM;
        if !due || !mediakeys::idle() {
            return;
        }
        self.key_hook = None;
        self.key_hook = Some(mediakeys::KeyHook::start(self.key_hook_mouse));
        self.key_hook_at = now;
        if slept || self.key_hook.as_ref().is_some_and(|h| !h.ok()) {
            applog::line(&format!("key hook put back{}: {}", if slept { " after sleep" } else { "" }, self.hook_state()));
        }
    }

    /// Knob or tray: the next profile by hand (it wins over the app's
    /// until another app comes to the front).
    fn next_profile(&mut self) {
        let n = self.cfg.devices.profiles.len();
        if n < 2 {
            if let Some(d) = &self.devices {
                d.blink(1, &self.cfg.devices.indicate);
            }
            self.show_profile = self.cfg.devices.indicate_screen;
            return;
        }
        self.cfg.devices.active = (self.profile_now() + 1) % n;
        self.auto_profile = None;
        self.save_config();
        self.apply_profile(true);
    }

    /// Switch to a profile while one of its apps is in front.
    fn auto_switch_profile(&mut self) {
        let fg = win::foreground();
        let pid = win::window_pid(fg);
        if pid == 0 || pid == self.own_pid {
            return; // our own windows don't count
        }
        let exe = apps::process_path(pid).map(|p| apps::exe_of(&p).to_lowercase()).unwrap_or_default();
        if exe.is_empty() || exe == self.fg_exe {
            return;
        }
        self.fg_exe = exe.clone();
        let want = if self.cfg.devices.auto_apps {
            self.cfg.devices.profiles.iter().position(|p| p.apps.iter().any(|a| a.eq_ignore_ascii_case(&exe)))
        } else {
            None
        };
        if want != self.auto_profile {
            let before = self.profile_now();
            self.auto_profile = want;
            if self.profile_now() != before {
                self.apply_profile(true);
            }
        }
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
            monitors_seen: self.cfg.monitors_seen || self.displays.len() >= 2,
            cursor_edge: self.cfg.cursor_edge,
            autostart: self.autostart,
            run_as_admin: self.run_as_admin,
            pins: ui::pins::parse(&self.cfg.tray_pins),
            tray_icons: ui::pins::parse(&self.cfg.tray_icons),
            stats: sysstats::get(),
            devices: self.dev_list.clone(),
            dev_cfg: self.cfg.devices.clone(),
            profile_now: self.profile_now(),
            mic: self.cfg.mic.clone(),
            mic_view: {
                let mut v = micfx::view();
                micfx::live(&mut v);
                v
            },
            listening: self.listen.is_some(),
            taskbar: self.cfg.taskbar.clone(),
            tb_view: taskbar::view(),
            agents: agents::State {
                claude: self.agent_hooks.0,
                codex: self.agent_hooks.1,
                codex_review: self.agent_hooks.2,
                cfg: self.cfg.agents.clone(),
                view: self.agent_hub.view(),
            },
        }
    }

    /// The mic the effect is about: the chosen one or Windows' default.
    fn mic_id(&self) -> String {
        if !self.cfg.mic.device.is_empty() {
            return self.cfg.mic.device.clone();
        }
        micfx::view().mics.iter().find(|m| m.2).map(|m| m.0.clone()).unwrap_or_default()
    }

    /// Once a second: settings to the effect, the fallback watch, now and
    /// then the view (registry, mic list).
    fn poll_mic(&mut self) {
        micfx::push(&self.cfg.mic);
        let installed = micfx::view().slot.ours;
        let busy = self.mic_active || self.listen.is_some();
        if let Some(text) = self.mic_watch.check(installed, self.cfg.mic.on, busy) {
            applog::line(&format!("mic: {text}"));
            self.ui.show_mic(text);
        }
        if Instant::now() >= self.next_mic_refresh {
            micfx::refresh(self.cfg.mic.device.clone());
            self.next_mic_refresh = Instant::now() + Duration::from_secs(3);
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
                    .unwrap_or_else(|| "Приложение".into()) // translated where it is used
            });
            out.push(ui::NotchInfo {
                target,
                above: c.mirror_hwnd(),
                bounds,
                scale,
                app: i18n::tr(name).to_string(),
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
        if std::mem::take(&mut self.show_profile) {
            self.ui.show_profile(&state);
        }
        let mut actions = self.ui.tick(&state, &infos);
        actions.append(&mut self.key_actions);
        // Settings started / stopped reading a combination: the hook takes it.
        if mediakeys::KEY_CAPTURE.load(std::sync::atomic::Ordering::Relaxed) != self.key_capture_hook {
            self.sync_key_hook();
        }
        if let Some((p, on, note)) = self.show_pin.take() {
            self.ui.show_pin(p, on, note, &state);
        }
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
                ui::UiAction::SetMic { cfg, save } => {
                    let dev_changed = cfg.device != self.cfg.mic.device;
                    if cfg.on && !self.cfg.mic.on {
                        micfx::clear_fallback();
                    }
                    self.cfg.mic = cfg;
                    micfx::push(&self.cfg.mic);
                    if save {
                        self.save_config();
                    }
                    if dev_changed {
                        micfx::refresh(self.cfg.mic.device.clone());
                        if self.listen.is_some() {
                            self.listen = Some(audio::Listen::start(self.mic_id()));
                        }
                    }
                }
                ui::UiAction::MicInstall(id) => {
                    if let Some((_, name, _)) = micfx::view().mics.iter().find(|m| m.0 == id) {
                        self.cfg.mic.device_name = name.clone();
                    }
                    self.cfg.mic.device = id.clone();
                    self.save_config();
                    let again = id.clone();
                    micfx::install(id, move |ok| {
                        applog::line(&format!("mic effect install: {ok}"));
                        micfx::refresh(again);
                    });
                    micfx::refresh(self.cfg.mic.device.clone());
                }
                ui::UiAction::MicRemove => {
                    let id = self.mic_id();
                    let again = self.cfg.mic.device.clone();
                    micfx::remove(id, move |ok| {
                        applog::line(&format!("mic effect removed: {ok}"));
                        micfx::refresh(again);
                    });
                    micfx::refresh(self.cfg.mic.device.clone());
                }
                ui::UiAction::MicRetry => {
                    micfx::clear_fallback();
                    self.cfg.mic.on = true;
                    self.save_config();
                    micfx::push(&self.cfg.mic);
                }
                ui::UiAction::SetAgentHooks { agent, on } => {
                    // The hooks go in once and stay: running sessions keep
                    // what they read at start, so the switch is aobs
                    // listening to them or not (at once, everywhere).
                    if on && agents::installed(agent) != Some(true) {
                        agents::set_installed(agent, true);
                    }
                    match agent {
                        agents::Agent::Claude => self.cfg.agents.claude = on,
                        agents::Agent::Codex => self.cfg.agents.codex = on,
                        agents::Agent::Other => {}
                    }
                    self.save_config();
                    self.agent_hooks = agents::hook_states();
                }
                ui::UiAction::SetAgents(c) => {
                    self.cfg.agents = c;
                    self.save_config();
                }
                ui::UiAction::AgentAnswer { id, allow } => self.agent_hub.answer(id, allow),
                ui::UiAction::AgentFocus(id) => self.agent_hub.focus(id),
                ui::UiAction::AgentFocusWork(key) => self.agent_hub.focus_work(key),
                ui::UiAction::AgentSeen(ids) => self.agent_hub.seen(&ids),
                ui::UiAction::MicListen(on) => {
                    self.listen = if on { Some(audio::Listen::start(self.mic_id())) } else { None };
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
                ui::UiAction::SetRunAsAdmin(on) => self.set_run_as_admin(on),
                ui::UiAction::SetLang(code) => {
                    self.cfg.lang = code;
                    i18n::apply(&self.cfg.lang);
                    config::save(&self.cfg);
                    self.update_eye();
                }
                ui::UiAction::SetPins(ids) => {
                    self.cfg.tray_pins = ids;
                    self.save_config();
                    self.sync_tray_icons();
                }
                ui::UiAction::SetTrayIcons(ids) => {
                    self.cfg.tray_icons = ids;
                    self.save_config();
                    self.sync_tray_icons();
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
                ui::UiAction::PurgeRam => memclean::start(),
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
                ui::UiAction::SetDevices(mut d) => {
                    d.fix();
                    // A notice level just set: weighed afresh (already under
                    // it: shown now).
                    let alerts_before = self.cfg.devices.battery_alert.clone();
                    for (id, v) in &d.battery_alert {
                        if alerts_before.get(id) != Some(v) {
                            self.low_told.remove(id);
                        }
                    }
                    let chose = d.active != self.cfg.devices.active || d.profiles.len() != self.cfg.devices.profiles.len();
                    let before = self.profile_now();
                    self.cfg.devices = d;
                    if chose {
                        // Picked by hand: it wins until another app is in front.
                        self.auto_profile = None;
                    }
                    if !self.cfg.devices.auto_apps {
                        self.auto_profile = None;
                    }
                    self.save_config();
                    self.apply_profile(self.profile_now() != before);
                    self.tell_low_battery();
                }
                ui::UiAction::NextProfile => self.next_profile(),
                ui::UiAction::ExportProfile => {
                    if let Some(text) = self.cfg.devices.export_all() {
                        if let Some(path) = actions::save_file(self.ui.settings_hwnd(), i18n::tr("Сохранить профили и настройки устройств"), i18n::tr("Профили aobs.aobs-profiles"), &file_types(PROFILE_SAVE)) {
                            let _ = std::fs::write(path, text);
                        }
                    }
                }
                ui::UiAction::ImportProfile => {
                    let path = actions::open_file(self.ui.settings_hwnd(), i18n::tr("Загрузить профили"), &file_types(PROFILE_OPEN));
                    let mut d = self.cfg.devices.clone();
                    let got = path.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| d.import_file(&s, config::MAX_PROFILES));
                    if let Some(got) = got {
                        if let config::Imported::Profile(i) = got {
                            d.active = i;
                        }
                        d.fix();
                        self.cfg.devices = d;
                        self.auto_profile = None;
                        self.save_config();
                        self.apply_profile(true);
                    }
                }
                ui::UiAction::Relight => {
                    if let Some(d) = &self.devices {
                        d.relight();
                    }
                }
                ui::UiAction::PreviewIndicate(how) => {
                    if how == "screen" {
                        let state = self.ui_state();
                        self.ui.show_profile(&state);
                    } else if let Some(d) = &self.devices {
                        d.blink(self.profile_now() + 1, &how);
                    }
                }
                ui::UiAction::SetTaskbar { cfg, save } => {
                    self.cfg.taskbar = cfg;
                    taskbar::push(&self.cfg.taskbar);
                    if save {
                        self.save_config();
                    }
                }
                ui::UiAction::TaskbarPreview(p) => taskbar::preview(p),
                ui::UiAction::TaskbarCloseTtb => taskbar::close_ttb(),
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

    /// Make or drop the admin task (UAC may ask: off the UI thread).
    fn set_run_as_admin(&mut self, on: bool) {
        if self.admin_busy || on == self.run_as_admin {
            return;
        }
        self.admin_busy = true;
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = p.send_event(UserEvent::Admin(admin::set(on)));
        });
    }

    /// The task changed: the copy that runs now moves over to match it
    /// (to admin through the task, back to plain through Explorer's rights).
    fn on_admin_switched(&mut self, el: &ActiveEventLoop, on: bool) {
        self.admin_busy = false;
        let was = self.run_as_admin;
        self.run_as_admin = on;
        self.next_tick = Instant::now();
        if on == was || on == admin::elevated() {
            return;
        }
        release_instance();
        let started = if on {
            admin::start_task()
        } else {
            std::env::current_exe().is_ok_and(|e| admin::spawn_plain(&admin::command_line(&[e.display().to_string()]), e.parent()))
        };
        applog::line(&format!("run as admin {}: {}", if on { "on" } else { "off" }, if started { "restarting" } else { "restart failed, staying" }));
        if started {
            self.quit(el);
        } else {
            keep_instance();
        }
    }

    fn quit(&mut self, el: &ActiveEventLoop) {
        applog::line("quit");
        taskbar::stop(); // Windows' own look back
        if let Some(d) = self.devices.take() {
            d.stop(); // mice back on their saved profiles
        }
        self.relay = None; // puts Teams back on its own output
        self.ui = ui::Ui::new();
        self.cloaks.clear();
        self.pool.clear();
        cloak::clear_spare_under();
        self.tray = None;
        self.stat_tray = Default::default();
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
            UserEvent::Admin(on) => self.on_admin_switched(_el, on),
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
                id,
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
                // A click on a sensor or a charge of its own: its card
                // (with «remove»); on the eye it opens the menu.
                let stat = self.stat_tray.has(id.as_ref())
                    .then(|| ui::pins::parse(&[id.as_ref().to_string()]).into_iter().next())
                    .flatten();
                match stat {
                    Some(pin) => self.ui.stat_clicked(icon, pin, &state),
                    None => self.ui.tray_clicked(icon, &state),
                }
            }
            // Cursor reached the icon: build the popup's GPU device in the
            // background so the click opens it instantly.
            UserEvent::Tray(TrayIconEvent::Enter { .. } | TrayIconEvent::Move { .. }) => self.ui.prewarm(),
            UserEvent::Tray(_) => {}
            UserEvent::Previews(scan) => self.on_previews(scan),
            UserEvent::Devices => {
                if let Some(d) = &self.devices {
                    let mem = |l: &[devices::Device]| l.iter().filter(|d| d.onboard && d.dpi.is_some()).map(|d| d.id.clone()).collect::<Vec<_>>();
                    let before = mem(&self.dev_list);
                    self.dev_list = d.list();
                    // A mouse with memory came: tell the devices what to keep there.
                    if mem(&self.dev_list) != before && !self.cfg.devices.onboard.is_empty() {
                        self.apply_profile(false);
                    }
                    self.tell_low_battery();
                    self.sync_tray_icons();
                }
            }
            UserEvent::Key(mediakeys::KeyEvent::NextProfile) => {
                applog::line("key: next profile");
                self.next_profile();
            }
            UserEvent::Key(mediakeys::KeyEvent::Profile(i)) => {
                let i = i as usize;
                if i < self.cfg.devices.profiles.len() && (i != self.profile_now() || self.auto_profile.is_some()) {
                    self.cfg.devices.active = i;
                    self.auto_profile = None;
                    self.save_config();
                    self.apply_profile(true);
                }
            }
            UserEvent::Key(mediakeys::KeyEvent::Dpi(step)) => {
                let i = self.profile_now();
                let mice: Vec<devices::Device> = self.dev_list.iter().filter(|d| d.online && d.dpi.is_some()).cloned().collect();
                if let Some(p) = self.cfg.devices.profiles.get_mut(i) {
                    for dev in &mice {
                        let dpi = dev.dpi.unwrap();
                        let stages = devices::dpi_stages(p, dev);
                        let now = p.dpi.get(&dev.id).copied().unwrap_or(dpi.now);
                        let at = stages.iter().position(|&s| s >= now).unwrap_or(stages.len() - 1);
                        let next = match step {
                            0 if stages.get(at) == Some(&now) => stages[(at + 1) % stages.len()],
                            0 => stages[at],
                            1 => stages.iter().copied().find(|&s| s > now).unwrap_or(now),
                            _ => stages.iter().rev().copied().find(|&s| s < now).unwrap_or(now),
                        };
                        p.dpi.insert(dev.id.clone(), next);
                    }
                }
                self.save_config();
                self.apply_profile(false);
            }
            UserEvent::Key(mediakeys::KeyEvent::DpiShift(on)) => {
                if self.dpi_shift != on {
                    self.dpi_shift = on;
                    self.apply_profile(false);
                }
            }
            UserEvent::Key(mediakeys::KeyEvent::Light(d)) => {
                let i = self.profile_now();
                if let Some(p) = self.cfg.devices.profiles.get_mut(i) {
                    let b = (p.light[1] as i32 + d as i32).clamp(0, 4) as u8;
                    if b != p.light[1] {
                        p.light[1] = b;
                        self.save_config();
                        self.apply_profile(false);
                    } else if let Some(d) = &self.devices {
                        // At the end already, but Fn keys may have changed the board.
                        d.relight();
                    }
                }
            }
            UserEvent::Key(mediakeys::KeyEvent::LightMode(d)) => {
                let i = self.profile_now();
                if let Some(p) = self.cfg.devices.profiles.get_mut(i) {
                    p.light[0] = devices::aula::step_mode(p.light[0], d);
                    applog::line(&format!("key: light {}", devices::aula::mode_name(p.light[0])));
                    self.save_config();
                    self.apply_profile(false);
                }
            }
            UserEvent::MicChanged => {
                self.mic_active = activity::mic_in_use(&self.mic_ignore);
                if self.mic_active {
                    self.poll(); // arm right now, not at the next tick
                }
            }
            UserEvent::Key(mediakeys::KeyEvent::Pin(i)) => {
                if let Some(pin) = mediakeys::pin_id(i).and_then(|id| ui::pins::Pin::from_id(&id)) {
                    self.flip_pin(pin);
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
        self.agent_hub.poll(&self.cfg.agents);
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
        if let Some(t) = self.agent_hub.wake_at() {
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

/// `aobs --render-devart <dir>`: the device drawings alone, big, into PNGs
/// (for comparing them with photos of the real things).
fn render_devart(dir: std::path::PathBuf) {
    use ui::{devart, gfx};
    ui::snapshot::HEADLESS.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = std::fs::create_dir_all(&dir);
    let Some(g) = gfx::Gfx::new() else { return eprintln!("no gfx") };
    let none = |_: u32| 0.0;
    let r = |w: f32, h: f32| gfx::R::new(40.0, 40.0, w - 80.0, h - 80.0);
    let kb = |light: (u8, u8, u8)| {
        move |cv: &gfx::Canvas| {
            devart::keyboard(cv, r(1600.0, 720.0), &devart::KbLook { light, t: 1.3, detail: true, key_hl: &none, bound: &[], knob_hl: 0.0, accent: gfx::theme::ACCENT });
        }
    };
    ui::snapshot::render(&g, 1600, 720, 1.0, kb((20, 0, 0)), &dir.join("kb-off.png"));
    ui::snapshot::render(&g, 1600, 720, 1.0, kb((0, 4, 2)), &dir.join("kb-lit.png"));
    // Every light effect at speed 3, a few moments apart (to set side by
    // side with films of the board). AOBS_RENDER_MODES may be "step,count".
    if let Some(v) = std::env::var_os("AOBS_RENDER_MODES") {
        let v = v.to_string_lossy();
        let mut it = v.split(',').map(|x| x.trim().parse::<f32>().ok());
        let step = it.next().flatten().unwrap_or(0.27);
        let count = it.next().flatten().map_or(8, |n| n as usize);
        for &(mode, _) in devices::aula::MODES.iter() {
            for i in 0..count {
                let t = i as f32 * step;
                ui::snapshot::render(&g, 800, 360, 0.5, |cv| {
                    devart::keyboard(cv, r(1600.0, 720.0), &devart::KbLook { light: (mode, 4, 3), t, detail: false, key_hl: &none, bound: &[], knob_hl: 0.0, accent: gfx::theme::ACCENT });
                }, &dir.join(format!("mode-{mode:02}-{i}.png")));
            }
        }
    }
    ui::snapshot::render(&g, 800, 900, 1.0, |cv| {
        devart::mouse(cv, r(800.0, 900.0), &devart::MouseLook { detail: true, hl: &none, accent: gfx::theme::ACCENT, variant: 1 });
    }, &dir.join("mouse.png"));
    ui::snapshot::render(&g, 800, 900, 1.0, |cv| {
        devart::mouse(cv, r(800.0, 900.0), &devart::MouseLook { detail: true, hl: &|_| 1.0, accent: gfx::theme::ACCENT, variant: 1 });
    }, &dir.join("mouse-lit.png"));
    ui::snapshot::render(&g, 900, 860, 1.0, |cv| devart::headset(cv, r(900.0, 860.0)), &dir.join("headset.png"));
    // The faceless ones, for devices we don't know.
    ui::snapshot::render(&g, 1600, 560, 1.0, |cv| {
        devart::layout(cv, r(1600.0, 560.0), &devart::KbLook { light: (20, 0, 0), t: 0.0, detail: true, key_hl: &|vk| if vk == 0x4B { 1.0 } else { 0.0 }, bound: &[0x14], knob_hl: 0.0, accent: gfx::theme::ACCENT });
    }, &dir.join("kb-layout.png"));
    ui::snapshot::render(&g, 800, 900, 1.0, |cv| {
        devart::mouse_plain(cv, r(800.0, 900.0), &devart::MouseLook { detail: true, hl: &|vk| if vk == 2 { 1.0 } else { 0.0 }, accent: gfx::theme::ACCENT, variant: 0 });
    }, &dir.join("mouse-plain.png"));
    ui::snapshot::render(&g, 900, 860, 1.0, |cv| devart::headset_plain(cv, r(900.0, 860.0)), &dir.join("headset-plain.png"));
    ui::snapshot::render(&g, 900, 660, 1.0, |cv| devart::gadget(cv, r(900.0, 660.0)), &dir.join("gadget.png"));
    ui::snapshot::render(&g, 1000, 120, 1.0, |cv| {
        for (i, vk) in devart::MEDIA_KEYS.into_iter().enumerate() {
            devart::media_icon(cv, gfx::R::new(10.0 + i as f32 * 54.0, 30.0, 44.0, 44.0), vk, gfx::theme::TEXT);
        }
    }, &dir.join("media-icons.png"));
    // Small, as in the sidebar.
    ui::snapshot::render(&g, 700, 60, 1.0, |cv| {
        use devart::Art;
        for (i, a) in [Art::F75, Art::Layout, Art::ProX2(1), Art::Mouse, Art::G435, Art::Headset, Art::Gadget].into_iter().enumerate() {
            devart::any(cv, gfx::R::new(10.0 + i as f32 * 95.0, 7.0, 66.0, 46.0), a, 1.3, (0, 4, 2), false);
        }
    }, &dir.join("small.png"));
}

/// `aobs --render-mic <dir>`: the microphone page and its island notice,
/// offscreen into PNGs.
/// A device's name as Windows itself gives it in the render's language
/// (renders only: these are Windows' words, not ours).
fn demo_device(ru: &str, en: &str, uk: &str) -> String {
    match i18n::get() {
        i18n::Lang::En => en,
        i18n::Lang::Uk => uk,
        i18n::Lang::Ru => ru,
    }
    .to_string()
}

/// `aobs --render-sensors <dir>`: the "Датчики" page (with this PC's real
/// numbers), the main page's row and the tray popup with sensors pinned.
fn render_sensors(dir: std::path::PathBuf) {
    use ui::pins::Pin;
    use sysstats::Stat;
    ui::snapshot::HEADLESS.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = std::fs::create_dir_all(&dir);
    let Some(g) = ui::gfx::Gfx::new() else { return eprintln!("no gfx") };
    sysstats::touch();
    std::thread::sleep(Duration::from_millis(2500));
    let mouse = devices::Device {
        id: "logi-g305".into(),
        name: "Logitech G305".into(),
        kind: devices::Kind::Mouse,
        online: true,
        battery: Some(devices::Battery { pct: 64, charging: false }),
        ..Default::default()
    };
    let head = devices::Device {
        id: "logi-g435".into(),
        name: "G435 Headset".into(),
        kind: devices::Kind::Headset,
        online: false,
        battery: Some(devices::Battery { pct: 30, charging: false }),
        ..Default::default()
    };
    let state = ui::UiState {
        enabled: true,
        palette: "mist".into(),
        auto: true,
        pins: vec![Pin::AltTab, Pin::stat(Stat::Cpu), Pin::stat(Stat::CpuTemp), Pin::bat("logi-g305"), Pin::PurgeRam],
        tray_icons: vec![Pin::stat(Stat::CpuTemp), Pin::stat(Stat::Gpu), Pin::bat("logi-g305")],
        stats: sysstats::get(),
        devices: vec![mouse, head],
        ..Default::default()
    };
    for (name, scroll) in [("s1-page", 0.0), ("s2-page-bottom", 2000.0), ("s3-main", -1.0)] {
        let Some(mut s) = settings::Settings::open(&g, &state) else { continue };
        if scroll >= 0.0 {
            s.debug_sensors(scroll);
        } else {
            s.debug_scroll(560.0);
        }
        for _ in 0..90 {
            s.tick(&g, 1.0 / 60.0, &state);
        }
        let path = dir.join(format!("{name}.png"));
        s.debug_snapshot(&g, &state, path.clone());
        println!("{}", path.display());
    }
    if let Some(mut p) = popup::Popup::open(&g, win::Rect { x: 1700, y: 1060, w: 24, h: 24 }, &state) {
        for _ in 0..60 {
            p.tick(&g, 1.0 / 60.0, &state);
        }
        let path = dir.join("s4-popup.png");
        p.debug_snapshot(&g, &state, path.clone());
        println!("{}", path.display());
    }
    // A click on a sensor of its own in the tray (the memory's has the cleaning).
    for (name, pin) in [("s5-stat-card", state.tray_icons.first().copied()), ("s6-ram-card", Some(Pin::stat(Stat::Ram)))] {
        let Some(pin) = pin else { continue };
        if let Some(mut p) = popup::Popup::open_stat(&g, win::Rect { x: 1700, y: 1060, w: 24, h: 24 }, pin, &state) {
            for _ in 0..60 {
                p.tick(&g, 1.0 / 60.0, &state);
            }
            let path = dir.join(format!("{name}.png"));
            p.debug_snapshot(&g, &state, path.clone());
            println!("{}", path.display());
        }
    }
}

fn render_mic(dir: std::path::PathBuf) {
    use micfx::{Slot, Status, View};
    ui::snapshot::HEADLESS.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = std::fs::create_dir_all(&dir);
    let Some(g) = ui::gfx::Gfx::new() else { return eprintln!("no gfx") };
    let mics = vec![
        ("{0.0.1.00000000}.{8439e648-ef47-408b-86ef-43ff412c6a25}".to_string(), demo_device("Микрофон (G435 Wireless Gaming Headset)", "Microphone (G435 Wireless Gaming Headset)", "Мікрофон (G435 Wireless Gaming Headset)"), true), // no-i18n
        ("{0.0.1.00000000}.{68cfd8e4-b0d2-4a20-b119-c27643ac2ac7}".to_string(), "Microphone Array (Realtek(R) Audio)".to_string(), false),
    ];
    let base = ui::UiState { enabled: true, palette: "mist".into(), auto: true, pins: vec![ui::pins::Pin::AltTab, ui::pins::Pin::Denoise], ..Default::default() };
    let view = |status: Status, ours: bool| View {
        status,
        mics: mics.clone(),
        slot: Slot { ours, other: if ours { None } else { Some("Clownfish APO".into()) }, new_style: false },
        level_in: 0.4,
        level_out: 0.3,
        latency_ms: 49,
        ..Default::default()
    };
    let mut on = config::MicCfg { pitch: 5.0, glitch_on: true, ..Default::default() };
    on.device = mics[0].0.clone();
    let cases: Vec<(&str, f32, ui::UiState)> = vec![
        ("m1-absent", 0.0, ui::UiState { mic_view: view(Status::Absent, false), ..base.clone() }),
        ("m2-running", 0.0, ui::UiState { mic: on.clone(), mic_view: view(Status::Running, true), ..base.clone() }),
        ("m3-running-mid", 420.0, ui::UiState { mic: on.clone(), mic_view: view(Status::Running, true), ..base.clone() }),
        ("m4-running-bottom", 2000.0, ui::UiState { mic: on.clone(), mic_view: view(Status::Running, true), listening: true, ..base.clone() }),
        ("m5-fallback", 0.0, ui::UiState { mic: on.clone(), mic_view: view(Status::Fallback, true), ..base.clone() }),
        ("m6-giant", 420.0, ui::UiState { mic: config::MicCfg { pitch: -12.0, ..on.clone() }, mic_view: view(Status::Running, true), ..base.clone() }),
        ("m7-chipmunk", 420.0, ui::UiState { mic: config::MicCfg { pitch: 12.0, ..on.clone() }, mic_view: view(Status::Running, true), ..base.clone() }),
        ("m8-main", -1.0, ui::UiState { mic: on.clone(), mic_view: view(Status::Running, true), ..base.clone() }),
    ];
    for (name, scroll, state) in cases {
        let Some(mut s) = settings::Settings::open(&g, &state) else { continue };
        if scroll >= 0.0 {
            s.debug_mic(scroll);
        } else {
            s.debug_scroll(560.0);
        }
        for _ in 0..90 {
            s.tick(&g, 1.0 / 60.0, &state);
        }
        let path = dir.join(format!("{name}.png"));
        s.debug_snapshot(&g, &state, path.clone());
        println!("{}", path.display());
    }
    if let Some(mut i) = island::Island::new_mic(&g, i18n::tr("Без эффектов — голос как обычно")) {
        let path = dir.join("m9-island.png");
        i.debug_snapshot(&g, 1.0, path.clone());
        println!("{}", path.display());
    }
}

/// `aobs --render-agents <dir>`: the agent notch (tab, burst, list) and
/// the "ИИ-агенты" page, drawn offscreen into PNGs.
fn render_agents(dir: std::path::PathBuf) {
    ui::snapshot::HEADLESS.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = std::fs::create_dir_all(&dir);
    let Some(g) = ui::gfx::Gfx::new() else { return eprintln!("no gfx") };
    let mut hub = agents::Hub::default();
    hub.demo();
    let view = hub.view();
    let only = |k: usize| agents::View { items: vec![view.items[k].clone()], working: Vec::new() };
    let cases: Vec<(&str, agents::View, u8)> = vec![
        ("a1-burst-ask", only(0), 1),
        ("a1b-burst-opening", only(0), 3),
        ("a2-burst-done", only(1), 1),
        ("a3-burst-say", only(2), 1),
        ("a4-list", view.clone(), 2),
        ("a5-rest-asking", view.clone(), 0),
        ("a6-rest-unread", agents::View { items: vec![view.items[1].clone()], working: view.working.clone() }, 0),
        ("a7-rest-working", agents::View { items: Vec::new(), working: view.working.clone() }, 0),
    ];
    for (name, v, mode) in cases {
        let Some(mut a) = agent_island::AgentIsland::new(&g) else { continue };
        let path = dir.join(format!("{name}.png"));
        a.debug_snapshot(&g, &v, mode, path.clone());
        println!("{}", path.display());
    }
    // Claude's spark: every frame of every state, big.
    let spec = ui::window::Spec { title: "sheet", rect: win::Rect { x: 0, y: 0, w: 980, h: 520 }, topmost: false, no_activate: true, app_window: false, exclude_from_capture: false };
    if let Some(mut w) = ui::window::UiWindow::new(&g, &spec, 1.0) {
        let path = dir.join("a0-spark-sheet.png");
        w.snapshot = Some(path.clone());
        w.draw(&g, |cv| {
            cv.fill_rect(ui::gfx::R::new(0.0, 0.0, 980.0, 520.0), ui::gfx::rgba(0.06, 0.06, 0.07, 1.0));
            claude_spark::debug_sheet(cv, 10.0, 10.0, 44.0, agent_island::tint(agents::Agent::Claude));
        });
        println!("{}", path.display());
    }
    // Codex's sign: big, then a turn of its work.
    let spec = ui::window::Spec { title: "codex", rect: win::Rect { x: 0, y: 0, w: 720, h: 260 }, topmost: false, no_activate: true, app_window: false, exclude_from_capture: false };
    if let Some(mut w) = ui::window::UiWindow::new(&g, &spec, 1.0) {
        let path = dir.join("a0-codex-sheet.png");
        w.snapshot = Some(path.clone());
        w.draw(&g, |cv| {
            cv.fill_rect(ui::gfx::R::new(0.0, 0.0, 720.0, 260.0), ui::gfx::rgba(0.06, 0.06, 0.07, 1.0));
            codex_mark::debug_sheet(cv, 10.0, 10.0, 48.0, agent_island::tint(agents::Agent::Codex));
        });
        println!("{}", path.display());
    }
    let state = ui::UiState {
        enabled: true,
        palette: "mist".into(),
        auto: true,
        pins: vec![ui::pins::Pin::AgentAnswer],
        agents: agents::State { claude: Some(true), codex: Some(false), codex_review: false, cfg: Default::default(), view: Default::default() },
        ..Default::default()
    };
    for (name, page) in [("a8-page", true), ("a9-main", false)] {
        let Some(mut s) = settings::Settings::open(&g, &state) else { continue };
        // AOBS_RENDER_SCALE=1.25: as after a move onto a monitor at that scale.
        if let Some(k) = std::env::var("AOBS_RENDER_SCALE").ok().and_then(|v| v.parse::<f32>().ok()) {
            s.rescale(&g, k);
        }
        if page {
            // The main page scrolled to the agents row under it, as when
            // the page is opened from there.
            s.debug_scroll(560.0);
            s.debug_agents();
        } else {
            s.debug_scroll(560.0);
        }
        for _ in 0..90 {
            s.tick(&g, 1.0 / 60.0, &state);
        }
        let path = dir.join(format!("{name}.png"));
        s.debug_snapshot(&g, &state, path.clone());
        println!("{}", path.display());
    }
}

/// `aobs --render-taskbar <dir>`: the taskbar page and its editors, drawn
/// offscreen into PNGs (never shown, the taskbar itself is not touched).
fn render_taskbar(dir: std::path::PathBuf) {
    use taskbar::{Kind, View};
    ui::snapshot::HEADLESS.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = std::fs::create_dir_all(&dir);
    let Some(g) = ui::gfx::Gfx::new() else { return eprintln!("no gfx") };
    let mut tbc = config::TaskbarCfg { on: true, ..Default::default() };
    tbc.maximized.rules.push(config::TbRule { app: "chrome.exe".into(), look: config::TbLook { accent: "acrylic".into(), color: "#1C1C1E99".into(), ..Default::default() }, ..Default::default() });
    tbc.visible.on = true;
    tbc.visible.color = "#0A84FF40".into();
    tbc.ignore_apps.push("telegram.exe".into());
    let view = View { kind: Kind::Classic, win11: false, now: Some((2, None)), ttb_running: true };
    let base = ui::UiState {
        enabled: true,
        palette: "mist".into(),
        auto: true,
        pins: vec![ui::pins::Pin::AltTab, ui::pins::Pin::Taskbar],
        taskbar: tbc.clone(),
        tb_view: view.clone(),
        ..Default::default()
    };
    let off = ui::UiState { taskbar: config::TaskbarCfg { on: false, ..Default::default() }, tb_view: View { ttb_running: false, ..view.clone() }, ..base.clone() };
    let w11 = ui::UiState { tb_view: View { win11: true, kind: Kind::Mixed, ttb_running: false, ..view.clone() }, ..base.clone() };
    let x11 = ui::UiState { tb_view: View { win11: true, kind: Kind::Xaml, ttb_running: false, ..view.clone() }, ..base.clone() };
    // (name, state, page scroll, layers, layer scroll; -1: the main page)
    let cases: Vec<(&str, ui::UiState, f32, &str, f32)> = vec![
        ("t0-main", base.clone(), -1.0, "", 0.0),
        ("t1-page", base.clone(), 0.0, "", 0.0),
        ("t2-page-bottom", base.clone(), 2000.0, "", 0.0),
        ("t3-page-off", off.clone(), 0.0, "", 0.0),
        ("t4-edit-desktop", base.clone(), 0.0, "edit:0", 0.0),
        ("t5-edit-desktop-mid", base.clone(), 0.0, "edit:0", 360.0),
        ("t6-edit-max", base.clone(), 0.0, "edit:2", 0.0),
        ("t7-edit-max-bottom", base.clone(), 0.0, "edit:2", 2000.0),
        ("t8-rule", base.clone(), 0.0, "edit:2,rule:2:0", 2000.0),
        ("t9-pick", base.clone(), 0.0, "edit:2,pick:2", 0.0),
        ("t10-ignore", base.clone(), 0.0, "ignore", 0.0),
        ("t11-edit-start-off", ui::UiState { taskbar: config::TaskbarCfg { start: config::TbLook { on: false, ..tbc.start.clone() }, ..tbc.clone() }, ..base.clone() }, 0.0, "edit:3", 0.0),
        ("t12-win11-edit", w11.clone(), 0.0, "edit:1", 400.0),
        ("t13-win11-xaml", x11.clone(), 0.0, "", 0.0),
        ("t14-edit-opaque", ui::UiState { taskbar: config::TaskbarCfg { desktop: config::TbLook { accent: "opaque".into(), color: "#5E5CE6FF".into(), ..tbc.desktop.clone() }, ..tbc.clone() }, ..base.clone() }, 0.0, "edit:0", 300.0),
        ("t15-edit-acrylic", ui::UiState { taskbar: config::TaskbarCfg { desktop: config::TbLook { accent: "acrylic".into(), color: "#0A84FF66".into(), ..tbc.desktop.clone() }, ..tbc.clone() }, ..base.clone() }, 0.0, "edit:0", 300.0),
    ];
    for (name, state, scroll, over, lscroll) in cases {
        let Some(mut s) = settings::Settings::open(&g, &state) else { continue };
        if scroll >= 0.0 {
            s.debug_taskbar(scroll, over);
        } else {
            s.debug_scroll(560.0);
        }
        for _ in 0..90 {
            s.tick(&g, 1.0 / 60.0, &state);
        }
        if lscroll > 0.0 {
            s.debug_tb_scroll(lscroll);
            for _ in 0..30 {
                s.tick(&g, 1.0 / 60.0, &state);
            }
        }
        let path = dir.join(format!("{name}.png"));
        s.debug_snapshot(&g, &state, path.clone());
        println!("{}", path.display());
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
    // Devices: the page at the top / middle / bottom, a picker, a remap
    // being read, and the main page's entry.
    {
        use devices::{Battery, Device, Dpi, Kind};
        use ui::pins::Pin;
        let devs = vec![
            Device { id: devices::AULA_ID.into(), name: "AULA F75".into(), kind: Kind::Keyboard, online: true, light: true, ..Default::default() },
            Device {
                id: "logi:c54d:pro x 2".into(),
                name: "PRO X 2".into(),
                kind: Kind::Mouse,
                online: true,
                battery: Some(Battery { pct: 95, charging: false }),
                onboard: true,
                dpi: Some(Dpi { now: 1200, min: 100, max: 44000 }),
                rates: vec![125, 250, 500, 1000, 2000, 4000, 8000],
                rate: Some(1000),
                variant: 1,
                ..Default::default()
            },
            Device { id: "plain:0acb".into(), name: "Logitech G435".into(), kind: Kind::Headset, online: true, plain: true, battery: Some(Battery { pct: 12, charging: true }), ..Default::default() },
        ];
        let mut cfg = config::DevicesCfg::default();
        cfg.profiles[0].knob_press = "play".into();
        // The first profile's name is in the current language.
        let to_main = format!("profile:{}", cfg.profiles[0].name);
        cfg.profiles.push(config::Profile {
            icon: "music".into(),
            name: i18n::tr("Музыка").into(),
            knob_turn: "tracks".into(),
            apps: vec!["spotify.exe".into()],
            light: [2, 3, 2],
            ..Default::default()
        });
        cfg.profiles.push(config::Profile {
            icon: "games".into(),
            name: i18n::tr("Игры").into(),
            remaps: vec![
                config::Remap { from: 0x7C, to: 0x4D, mods: 3, ..Default::default() },
                config::Remap { from: 0x14, to: 0x1B, mods: 0, ..Default::default() },
                config::Remap { from: 0x05, to: 0x5A, mods: 1, ..Default::default() },
                config::Remap { from: 0x06, act: "dpi:shift".into(), ..Default::default() },
                config::Remap { from: 0x04, act: format!("macro:{}", tf!("Макрос {}", 1)), ..Default::default() },
                config::Remap { from: 0x7B, act: "url:youtube.com".into(), ..Default::default() },
                config::Remap { from: 0x7A, act: "run:C:\\Windows\\System32\\notepad.exe".into(), focused: "move".into(), ..Default::default() },
                config::Remap { from: 0x21, act: "pin:mic_denoise".into(), ..Default::default() },
                config::Remap { from: 0x02, act: "pin:mic_denoise".into(), ..Default::default() },
                config::Remap { from: 0x7D, act: to_main, ..Default::default() },
                config::Remap { from: mediakeys::combo_code(0x75, 1), act: "profile:next".into(), ..Default::default() },
                config::Remap { from: mediakeys::KNOB_PRESS, act: "profile:next".into(), ..Default::default() },
                config::Remap { from: headset::encode(&[1, 2]), act: "tap:179".into(), ..Default::default() },
                config::Remap { from: headset::encode(&[2, 2]), act: "tap:176".into(), ..Default::default() },
            ],
            light: [10, 4, 3],
            ..Default::default()
        });
        cfg.macros.push(config::Macro {
            name: tf!("Макрос {}", 1),
            steps: vec![(0x11, false, 0), (0x43, false, 60), (0x43, true, 40), (0x11, true, 30)],
            repeat: "hold".into(),
        });
        cfg.active = 2;
        let state = ui::UiState { devices: devs, dev_cfg: cfg, profile_now: 2, pins: vec![Pin::AltTab, Pin::Profile, Pin::bat("logi:c54d:pro x 2"), Pin::bat("plain:0acb")], ..st(true, A::Idle, Some(true)) };
        let empty = ui::UiState { devices: Vec::new(), ..state.clone() };
        // The mouse out of touch (charge unknown), with a notice set.
        let mut lost = state.clone();
        lost.devices[1].online = false;
        lost.dev_cfg.battery_alert.insert("logi:c54d:pro x 2".into(), 20);
        // The music profile: the knob switches tracks.
        let mut music = state.clone();
        music.dev_cfg.active = 1;
        music.profile_now = 1;
        // Set to start as admin: the corner button shows it.
        let admin = ui::UiState { run_as_admin: true, ..state.clone() };
        for (name, y, nav, tab, over, s0) in [
            ("d1-kb-light", 0.0, "kb", 0, "", &state),
            ("d1b-kb-light-bottom", 10_000.0, "kb", 0, "", &state),
            ("d2-kb-keys", 0.0, "kb", 1, "", &state),
            ("d2b-kb-keys-list", 10_000.0, "kb", 1, "", &state),
            ("d2c-kb-capture", 10_000.0, "kb", 1, "capture", &state),
            ("d3-kb-knob", 0.0, "kb", 2, "", &state),
            ("d3b-kb-knob-tracks", 0.0, "kb", 2, "", &music),
            ("d3c-pick-ticks", 0.0, "kb", 2, "ticks", &music),
            ("d3d-pick-press", 0.0, "kb", 2, "bind:3000000", &state),
            ("d3e-pick-press-end", 0.0, "kb", 2, "bindend:3000000", &state),
            ("d4-mouse-buttons", 0.0, "mouse", 0, "", &state),
            ("d4b-mouse-buttons-bottom", 10_000.0, "mouse", 0, "", &state),
            ("d5-mouse-dpi", 0.0, "mouse", 1, "", &state),
            ("d5b-mouse-dpi-bottom", 10_000.0, "mouse", 1, "", &state),
            ("d6-headset", 0.0, "headset", 0, "", &state),
            ("d6b-headset-rec", 0.0, "headset", 0, "hsrec", &state),
            ("d6c-pick-gesture", 0.0, "headset", 0, "bind:1200011", &state),
            ("d7-profiles", 0.0, "#profiles", 0, "", &state),
            ("d7b-profiles-bottom", 10_000.0, "#profiles", 0, "", &state),
            ("d7c-profiles-next-capture", 10_000.0, "#profiles", 0, "nextcap", &state),
            ("d7d-profiles-next-clash", 10_000.0, "#profiles", 0, "nextclash", &state),
            ("d8-pick-bind-mouse", 0.0, "mouse", 0, "bind:5", &state),
            ("d8b-pick-bind-combo", 0.0, "kb", 1, "combo:7b", &state),
            ("d9-pick-turn", 0.0, "kb", 2, "turn", &state),
            ("d9b-pick-apps", 0.0, "#profiles", 0, "apps", &state),
            ("d9c-pick-run", 0.0, "mouse", 0, "run", &state),
            ("d9d-pick-switches", 0.0, "mouse", 0, "bindsw:5", &state),
            ("d10-no-devices", 0.0, "kb", 0, "", &empty),
            ("d10b-no-devices-mouse", 0.0, "mouse", 0, "", &empty),
            ("d8c-pick-palette", 0.0, "kb", 1, "bind:14", &state),
            ("d12-menu", 0.0, "mouse", 0, "menu:1", &state),
            ("d12b-menu-bind", 0.0, "mouse", 0, "menucap:0", &state),
            ("d12c-menu-typing", 0.0, "#profiles", 0, "menutype:2", &state),
            ("d12d-pick-indicate", 0.0, "#profiles", 0, "indicate", &state),
            ("d13-pick-actions", 0.0, "mouse", 0, "bindend:4", &state),
            ("d15-admin-on", 0.0, "kb", 0, "", &admin),
            ("d13d-pick-copy", 0.0, "kb", 1, "copy:7a", &state),
            ("d13e-pick-focused", 0.0, "kb", 1, "focused:7a", &state),
            ("d13b-macro-rec", 0.0, "mouse", 0, "macrorec:5", &state),
            ("d13c-text-typing", 0.0, "mouse", 0, "texttype:5", &state),
            ("d14-bell", 0.0, "mouse", 0, "bell", &state),
            ("d14b-bell-typing", 0.0, "mouse", 0, "belltype", &state),
            ("d14c-bell-set", 0.0, "mouse", 0, "bell", &lost),
            ("d14d-mouse-lost", 0.0, "mouse", 0, "", &lost),
        ] {
            let Some(mut s) = settings::Settings::open(&g, s0) else { continue };
            s.debug_devices(s0, y, nav, tab, over);
            for _ in 0..90 {
                s.tick(&g, 1.0 / 60.0, s0);
            }
            if ["bindend:", "macrorec:", "texttype:"].iter().any(|p| over.starts_with(p)) {
                s.debug_pick_end();
                for _ in 0..90 {
                    s.tick(&g, 1.0 / 60.0, s0);
                }
            }
            let path = dir.join(format!("{name}.png"));
            s.debug_snapshot(&g, s0, path.clone());
            println!("{}", path.display());
        }
        // The card widening on the way in.
        if let Some(mut s) = settings::Settings::open(&g, &state) {
            s.debug_devices(&state, 0.0, "kb", 0, "");
            for _ in 0..30 {
                s.tick(&g, 1.0 / 60.0, &state);
            }
            s.debug_midway(0.5);
            let path = dir.join("d11-widening.png");
            s.debug_snapshot(&g, &state, path.clone());
            println!("{}", path.display());
        }
        if let Some(mut s) = settings::Settings::open(&g, &state) {
            for _ in 0..90 {
                s.tick(&g, 1.0 / 60.0, &state);
            }
            s.debug_scroll(10_000.0);
            for _ in 0..90 {
                s.tick(&g, 1.0 / 60.0, &state);
            }
            let path = dir.join("d0-main-entry.png");
            s.debug_snapshot(&g, &state, path.clone());
            println!("{}", path.display());
        }
        let icon = win::Rect { x: 1800, y: 1060, w: 24, h: 24 };
        if let Some(mut p) = popup::Popup::open(&g, icon, &state) {
            let path = dir.join("d10-popup.png");
            p.debug_snapshot(&g, &state, path.clone());
            println!("{}", path.display());
        }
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
    let headphones = demo_device("Наушники гарнитуры (G435 Wireless Gaming Headset)", "Headset Earphone (G435 Wireless Gaming Headset)", "Навушники гарнітури (G435 Wireless Gaming Headset)"); // no-i18n
    let outputs = audio::Outputs {
        list: vec![
            ("{mon}".into(), "MAG 255F E20 (NVIDIA High Definition Audio)".into()),
            ("{g435}".into(), headphones.clone()),
            ("{rtk}".into(), "Speaker (Realtek(R) Audio)".into()),
        ],
        default: "MAG 255F E20 (NVIDIA High Definition Audio)".into(),
    };
    let picked = ui::UiState {
        audio_out: "{g435}".into(),
        audio_out_name: headphones.clone(),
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
        let state = ui::UiState { monitors: mons.clone(), monitors_seen: mons.len() >= 2, cursor_edge: name.ends_with("scrolled"), pins: if name == "7b-monitors" { vec![ui::pins::Pin::Edge, ui::pins::Pin::Align] } else { Vec::new() }, ..st(true, A::Idle, Some(true)) };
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
    // The profile island, half out and open.
    {
        let mut cfg = config::DevicesCfg::default();
        cfg.profiles.push(config::Profile { icon: "music".into(), name: i18n::tr("Музыка").into(), ..Default::default() });
        cfg.profiles.push(config::Profile { icon: "games".into(), name: i18n::tr("Игры").into(), ..Default::default() });
        let state = ui::UiState { dev_cfg: cfg, profile_now: 1, ..Default::default() };
        for (name, t) in [("i1-island-open", 1.0), ("i2-island-half", 0.45)] {
            if let Some(mut i) = island::Island::new(&g, &state) {
                let path = dir.join(format!("{name}.png"));
                i.debug_snapshot(&g, t, path.clone());
                println!("{}", path.display());
            }
        }
        // A low battery.
        for (name, t, kind, dev, pct) in [
            ("i3-battery-mouse", 1.0, devices::Kind::Mouse, "PRO X Superlight 2", 15),
            ("i4-battery-headset", 1.0, devices::Kind::Headset, "G435", 9),
            ("i5-battery-half", 0.45, devices::Kind::Mouse, "PRO X Superlight 2", 15),
        ] {
            if let Some(mut i) = island::Island::new_battery(&g, island::LowBattery { name: dev.into(), kind, pct }) {
                let path = dir.join(format!("{name}.png"));
                i.debug_snapshot(&g, t, path.clone());
                println!("{}", path.display());
            }
        }
        // A key flipped a switch: on, off, and one that can't move.
        use ui::pins::Pin;
        for (name, pin, on, note) in [
            ("i6-pin-denoise-on", Pin::Denoise, true, None),
            ("i7-pin-taskbar-off", Pin::Taskbar, false, None),
            ("i8-pin-cant", Pin::Pitch, false, Some(Pin::Pitch.why_not())),
        ] {
            if let Some(mut i) = island::Island::new_pin(&g, pin, on, note, &state) {
                let path = dir.join(format!("{name}.png"));
                i.debug_snapshot(&g, 1.0, path.clone());
                println!("{}", path.display());
            }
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

/// Is some ancestor of this process a packaged (MSIX) app, e.g. a dev build
/// started from the Claude app? Such a tree has no package identity of its
/// own, yet a folder it creates in %APPDATA% lands in the package's private
/// cache and shadows the real one from then on.
fn under_packaged_app() -> bool {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let mut parent = std::collections::HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            parent.insert(e.th32ProcessID, e.th32ParentProcessID);
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    let mut pid = std::process::id();
    for _ in 0..12 {
        let Some(&p) = parent.get(&pid) else { return false };
        if p == 0 || p == pid {
            return false;
        }
        pid = p;
        let image = unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { continue };
            let mut buf = [0u16; 1024];
            let mut n = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
            let _ = CloseHandle(h);
            if !ok {
                continue;
            }
            String::from_utf16_lossy(&buf[..n as usize]).to_lowercase()
        };
        if image.contains("\\windowsapps\\") {
            return true;
        }
    }
    false
}

/// Started under a packaged app (a dev build launched from the Claude app):
/// its %APPDATA% writes can end up in that package's private cache, so the
/// profiles, binds and pins set there never reach the copy the shortcut and
/// the Start menu start. Hand the launch to WMI, which starts processes
/// outside that tree, and step aside. True if the outside copy was started.
fn relaunch_outside_package() -> bool {
    use std::os::windows::process::CommandExt;
    if !under_packaged_app() {
        return false;
    }
    // Deliberate scratch runs whose env vars WMI wouldn't carry over.
    if ["AOBS_ALLOW_MULTI", "AOBS_HOOK_INJECTED", "AOBS_STAY_IN_PACKAGE"].iter().any(|v| std::env::var_os(v).is_some()) {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let quote = |s: &str| format!("\"{s}\"").replace('\'', "''");
    let mut line = quote(&exe.display().to_string());
    for a in std::env::args().skip(1) {
        line.push(' ');
        line.push_str(&quote(&a));
    }
    let dir = exe.parent().map(|d| d.display().to_string()).unwrap_or_default().replace('\'', "''");
    let script = format!(
        "$r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{CommandLine='{line}'; CurrentDirectory='{dir}'}}; exit $r.ReturnValue"
    );
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let ok = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success());
    applog::line(&format!("started under a packaged app: relaunch through WMI {}", if ok { "done" } else { "failed, staying" }));
    ok
}

/// Only one aobs at a time: two copies each keep stacking their own overlays
/// right above the same window and fight over z-order every frame, which
/// churns the window manager hard enough to make the covered app stall
/// ("Not responding") while it's being dragged.
/// Returns the mutex handle (keep it alive), or None if another copy runs.
/// False if another copy runs. The mutex stays held in `INSTANCE`.
fn single_instance() -> bool {
    if std::env::var_os("AOBS_ALLOW_MULTI").is_some() {
        return true;
    }
    keep_instance()
}

/// The single-instance mutex while this copy holds it.
static INSTANCE: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Take the single-instance mutex; false if another copy holds it.
fn keep_instance() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    // An admin copy's mutex can't be opened by a plain one: that's "taken" too.
    let Ok(h) = (unsafe { CreateMutexW(None, true, w!("Local\\aobs-single-instance")) }) else { return false };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(h);
        }
        return false;
    }
    INSTANCE.store(h.0 as isize, std::sync::atomic::Ordering::Relaxed);
    true
}

/// Let go of the mutex so the copy taking over can start (this one quits).
fn release_instance() {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Threading::ReleaseMutex;
    let h = INSTANCE.swap(0, std::sync::atomic::Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = ReleaseMutex(HANDLE(h as *mut _));
            let _ = CloseHandle(HANDLE(h as *mut _));
        }
    }
}

/// Files every profile and device setting is saved to.
const PROFILE_SAVE: &[(&str, &str)] = &[("Профили aobs", "*.aobs-profiles")];
/// Files read back: the whole set, or one profile (older files).
const PROFILE_OPEN: &[(&str, &str)] = &[("Профили aobs", "*.aobs-profiles;*.aobs-profile"), ("Все файлы", "*.*")];

/// File types with their names in the current language.
fn file_types(t: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
    t.iter().map(|&(name, pat)| (i18n::tr(name), pat)).collect()
}

fn main() {
    // The elevated helper that puts the mic effect in / takes it out.
    if let Some(code) = micfx::setup_main(&std::env::args().collect::<Vec<_>>()) {
        std::process::exit(code);
    }
    // The scheduled task that frees memory (as admin).
    if let Some(code) = memclean::helper_main(&std::env::args().collect::<Vec<_>>()) {
        std::process::exit(code);
    }
    // The elevated helper that makes / drops the «run as admin» task.
    if let Some(code) = admin::helper_main(&std::env::args().collect::<Vec<_>>()) {
        std::process::exit(code);
    }
    i18n::init(&config::load().lang);
    // The installer's language pick: `--set-lang en|uk|ru` (or "" for
    // Windows' own) goes into the config; a running aobs picks it up.
    if let Some(code) = std::env::args().skip_while(|a| a != "--set-lang").nth(1) {
        // A config made here (first run) names its profile in this language.
        i18n::apply(&code);
        let (mut cfg, _) = config::load_from();
        cfg.lang = i18n::Lang::from_code(&code).map_or(String::new(), |l| l.code().into());
        config::save(&cfg);
        return;
    }
    if let Some(agent) = std::env::args().skip_while(|a| a != "--agent").nth(1) {
        std::process::exit(agents::hook_main(&agent));
    }
    if std::env::args().any(|a| a == "--say") {
        std::process::exit(agents::say_main(&std::env::args().collect::<Vec<_>>()));
    }
    if std::env::args().any(|a| a == "--micfx-status") {
        return micfx::print_status();
    }
    if let Some(id) = std::env::args().skip_while(|a| a != "--mic-open").nth(1) {
        println!("{:?}", audio::mic_opens(&id, 1500));
        return;
    }
    if std::env::args().any(|a| a == "--audio-probe") {
        return audio::probe();
    }
    if std::env::args().any(|a| a == "--headset-log") {
        return headset::debug_log();
    }
    if std::env::args().any(|a| a == "--onboard-probe") {
        let arg = |k: usize| std::env::args().skip_while(|a| a != "--onboard-probe").nth(k).and_then(|v| v.parse::<u64>().ok());
        print!("{}", devices::onboard_probe(arg(1).unwrap_or(900) as u16, arg(2).unwrap_or(0)));
        return;
    }
    if std::env::args().any(|a| a == "--onboard-reload") {
        print!("{}", devices::onboard_reload());
        return;
    }
    if std::env::args().any(|a| a == "--onboard-dump") {
        print!("{}", devices::onboard_dump());
        return;
    }
    if let Some(dir) = std::env::args().skip_while(|a| a != "--render-sensors").nth(1) {
        return render_sensors(dir.into());
    }
    if let Some(dir) = std::env::args().skip_while(|a| a != "--render-trayicons").nth(1) {
        return stat_tray::debug_render(std::path::Path::new(&dir));
    }
    if std::env::args().any(|a| a == "--stats") {
        return sysstats::debug_print();
    }
    if std::env::args().any(|a| a == "--list-devices") {
        for d in devices::debug_list() {
            println!("{d:?}");
        }
        return;
    }
    if let Some(dir) = std::env::args().skip_while(|a| a != "--render-taskbar").nth(1) {
        return render_taskbar(dir.into());
    }
    if let Some(dir) = std::env::args().skip_while(|a| a != "--render-agents").nth(1) {
        return render_agents(dir.into());
    }
    if let Some(dir) = std::env::args().skip_while(|a| a != "--render-mic").nth(1) {
        return render_mic(dir.into());
    }
    if let Some(dir) = std::env::args().skip_while(|a| a != "--render-settings").nth(1) {
        return render_settings(std::path::PathBuf::from(dir));
    }
    if let Some(dir) = std::env::args().skip_while(|a| a != "--render-devart").nth(1) {
        return render_devart(std::path::PathBuf::from(dir));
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
    let args: Vec<String> = std::env::args().collect();
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    if std::env::var_os("AOBS_HOOK_INJECTED").is_some() {
        mediakeys::TAKE_INJECTED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if relaunch_outside_package() {
        return;
    }
    // Set to run as admin: a plain start (shortcut, sign-in) hands over.
    if args.len() == 1 && admin::hand_over() {
        return;
    }
    if !single_instance() {
        // Already running (e.g. the desktop shortcut): bring its window up.
        applog::line(&format!("second launch ({exe} {}): asked the running one to open", args[1..].join(" ")));
        ui::ipc::ask_running_to_open();
        return;
    };
    autostart::repair();
    // As admin: a second start, Explorer coming back and the tray icon's
    // clicks (tray-icon's own message) still have to reach us.
    admin::let_messages_in(&[ui::ipc::MSG_OPEN, ui::ipc::MSG_AGENT, 6002]);
    let (mut cfg, from) = config::load_from();
    if !i18n::forced() {
        i18n::apply(&cfg.lang);
    }
    applog::line(&format!(
        "start: {exe} {} (pid {}{}); settings from {from}",
        args[1..].join(" "),
        std::process::id(),
        if admin::elevated() { ", admin" } else { "" }
    ));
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
    // winit asks for the keyboard's raw input, and while a process takes raw
    // input Windows skips its low-level key hook whenever its own window is
    // in front: the knob's press then went past the hook as a Mute too.
    event_loop.listen_device_events(winit::event_loop::DeviceEvents::Never);
    let proxy = event_loop.create_proxy();
    {
        let p = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e| {
            let _ = p.send_event(UserEvent::Tray(e));
        }));
    }
    config::set_perf(cfg.performance);
    // The mic effect follows aobs' heartbeat: without it the mic is untouched.
    micfx::start_heartbeat();
    micfx::push(&cfg.mic);
    micfx::refresh(cfg.mic.device.clone());
    let mut app = App::new(proxy, cfg, cli_targets, force_always);
    event_loop.run_app(&mut app).expect("run");
}

/// The sound a key's flip of `pin` makes (only the mic effects have one);
/// `done`: it did flip.
fn chime_of(pin: ui::pins::Pin, on: bool, done: bool) -> Option<chime::Sound> {
    use ui::pins::Pin;
    let s = match pin {
        Pin::Denoise => chime::Sound::Denoise(on),
        Pin::Pitch => chime::Sound::Pitch(on),
        Pin::Glitch => chime::Sound::Glitch(on),
        _ => return None,
    };
    Some(if done { s } else { chime::Sound::No })
}
