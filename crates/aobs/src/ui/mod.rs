//! aobs' own interface: springs, Direct2D drawing, composition windows, and
//! the `Ui` hub that main.rs talks to.
//!
//! Integration (main loop):
//!   * tray click            → `ui.tray_clicked(rect, &state)`
//!   * every loop iteration  → `for a in ui.tick(&state, &notches) { … }`
//!   * wake-up time          → `ui.next_frame()` (None = nothing to animate)
//!
//! `UiState` is a snapshot of the app the UI shows; `UiAction` is what the
//! user asked for. The UI never touches config or cloaks itself.

pub mod anim;
pub mod gfx;
pub mod interact;
pub mod pins;
pub mod ipc;
pub mod snapshot;
pub mod veil_preview;
pub mod widgets;
pub mod window;

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::align::Align;
use crate::notch::Notch;
use crate::popup::Popup;
use crate::settings::Settings;
use crate::win::{self, Hwnd};

/// What the UI shows. Built by main.rs each tick (cheap).
#[derive(Clone, Debug, Default)]
pub struct UiState {
    /// Protection on.
    pub enabled: bool,
    /// Windows currently under a veil.
    pub hidden: usize,
    /// Lower-case exe names chosen by the user.
    pub targets: HashSet<String>,
    /// Remembered full paths for chosen exes (for icons when not running).
    pub paths: HashMap<String, String>,
    /// "graphite" | "mist" | "lavender".
    pub palette: String,
    /// Only hide while a call / stream is detected (always, except with the
    /// `--always` testing flag).
    pub auto: bool,
    /// Alt+Tab without the preview grid during calls (config `alttab_no_grid`).
    pub alttab_no_grid: bool,
    /// Performance mode (config `performance`): black veil, no animations.
    pub performance: bool,
    /// Notch style (config `notch`): "eye" | "compact" | "off".
    pub notch: String,
    /// Teams sound on the stream (config `teams_audio`).
    pub teams_audio: bool,
    /// What the audio relay is doing.
    pub audio: Option<crate::audio::Status>,
    /// VB-CABLE installed (None = not checked yet).
    pub cable: Option<bool>,
    /// Teams plays past the cable (its own speaker choice in Teams).
    pub teams_bypass: bool,
    /// The VB-CABLE setup is open to remove the driver.
    pub removing: bool,
    /// Where the user hears Teams (config `teams_audio_out`, "" = Windows
    /// default) and that device's remembered name.
    pub audio_out: String,
    pub audio_out_name: String,
    /// Outputs to pick from and the Windows default.
    pub outputs: crate::audio::Outputs,
    /// Veils are up right now (enabled and, in auto mode, a call is on).
    pub protecting: bool,
    /// Connected monitors, left to right.
    pub monitors: Vec<MonitorRow>,
    /// The cursor crosses monitors at the same real height (config
    /// `cursor_physical`).
    pub cursor_physical: bool,
    /// The edge between monitors holds the cursor (config `cursor_edge`).
    pub cursor_edge: bool,
    /// Starts with Windows.
    pub autostart: bool,
    /// Switches pinned to the tray popup, in order (config `tray_pins`).
    pub pins: Vec<pins::Pin>,
}

/// One monitor on the "Несколько мониторов" page.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorRow {
    pub id: String,
    pub name: String,
    /// Physical px, desktop coordinates (for the little map).
    pub rect: win::Rect,
    pub primary: bool,
    /// Hidden apps' windows on it are veiled (false: shown as is).
    pub veiled: bool,
    /// Where it really is: x, y, w, h in mm (see `monitors::Placed`).
    pub mm: [f32; 4],
    /// Where it would be without the ruler alignment (x, y mm).
    pub default_mm: [f32; 2],
    /// The size came from the monitor itself (else guessed from its DPI).
    pub mm_known: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiAction {
    SetEnabled(bool),
    SetTarget { exe: String, path: Option<String>, on: bool },
    SetPalette(String),
    SetAltTabNoGrid(bool),
    SetPerformance(bool),
    /// Notch style: "eye" | "compact" | "off".
    SetNotch(String),
    SetTeamsAudio(bool),
    /// Run the bundled VB-CABLE installer, then switch the sound on.
    InstallAudioDriver,
    /// Switch the sound off and open the VB-CABLE setup to remove it.
    RemoveAudioDriver,
    /// Play Teams to this output (id, name); "" = the Windows default.
    SetAudioOut { id: String, name: String },
    /// Veil hidden apps on this monitor (`MonitorRow::id`) or show them as is.
    SetMonitorVeil { id: String, on: bool },
    SetCursorPhysical(bool),
    SetCursorEdge(bool),
    /// Start with Windows.
    SetAutostart(bool),
    /// The tray popup's pinned switches, in order (`pins::Pin::id`).
    SetPins(Vec<String>),
    /// Remember where an app's exe is (its icon for a pinned app).
    RememberPath { exe: String, path: String },
    /// Open the ruler alignment over every monitor.
    StartAlign,
    /// Ruler alignment closed: save these positions (id, x, y mm) or, with
    /// None, keep the old ones.
    EndAlign(Option<Vec<(String, [f32; 2])>>),
    /// Make this monitor (`MonitorRow::id`) the primary one.
    SetPrimary(String),
    /// Show / hide this one window on the stream (eye in the notch).
    Reveal { target: Hwnd, on: bool },
    Quit,
}

/// One covered window, as the notch needs to know it.
#[derive(Clone, Debug)]
pub struct NotchInfo {
    pub target: Hwnd,
    /// Our top-most overlay for this target (the mirror): the notch is kept
    /// directly above it.
    pub above: Hwnd,
    /// Visible bounds of the target, physical px.
    pub bounds: win::Rect,
    pub scale: f32,
    /// Friendly app name ("Telegram Desktop").
    pub app: String,
    /// Shown on the stream right now (user pressed the eye).
    pub revealed: bool,
    /// Target on screen and covered (not minimised, not fading away).
    pub visible: bool,
    /// Thin sliver at rest instead of the eye tab.
    pub compact: bool,
}

const FRAME: Duration = Duration::from_micros(16_667);
const POLL: Duration = Duration::from_millis(33);
/// Keep the GPU device this long after the last UI window closed.
const KEEP_WARM: Duration = Duration::from_secs(60);

pub struct Ui {
    // Field order = drop order: windows before the device.
    popup: Option<Popup>,
    settings: Option<Settings>,
    /// Ruler alignment over every monitor.
    align: Option<Align>,
    notches: HashMap<Hwnd, Notch>,
    popup_closed_at: Option<Instant>,
    gfx: Option<gfx::Gfx>,
    /// Device being created on a worker thread (see `prewarm`).
    warming: Option<mpsc::Receiver<Option<SendGfx>>>,
    idle_since: Option<Instant>,
    last: Instant,
    animating: bool,
}

impl Default for Ui {
    fn default() -> Self {
        Self::new()
    }
}

impl Ui {
    pub fn new() -> Self {
        Self {
            popup: None,
            settings: None,
            align: None,
            notches: HashMap::new(),
            popup_closed_at: None,
            gfx: None,
            warming: None,
            idle_since: None,
            last: Instant::now(),
            animating: false,
        }
    }

    fn gfx(&mut self) -> Option<&gfx::Gfx> {
        if self.gfx.is_none() {
            // A prewarm in flight is nearly done: waiting beats starting over.
            if let Some(rx) = self.warming.take() {
                if let Ok(Some(SendGfx(g))) = rx.recv() {
                    self.gfx = Some(g);
                }
            }
        }
        if self.gfx.is_none() {
            self.gfx = gfx::Gfx::new();
            if self.gfx.is_none() {
                eprintln!("aobs: ui: Direct2D unavailable");
            }
        }
        self.gfx.as_ref()
    }

    /// Create the GPU device ahead of time (cursor entered the tray icon),
    /// so the click opens the popup without a ~100 ms stall.
    ///
    /// Built on a worker thread: device creation plus Direct2D's shader
    /// warm-up take ~50 ms, and this thread also services the low-level
    /// mouse hook — any stall here makes the cursor stutter system-wide.
    pub fn prewarm(&mut self) {
        if self.gfx.is_some() {
            self.idle_since = Some(Instant::now());
            return;
        }
        if self.warming.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("aobs-gfx".into()).spawn(move || {
            let _ = tx.send(gfx::Gfx::new().map(SendGfx));
        });
        if spawned.is_ok() {
            self.warming = Some(rx);
        }
    }

    fn poll_warming(&mut self) {
        let Some(rx) = &self.warming else { return };
        match rx.try_recv() {
            Ok(g) => {
                self.warming = None;
                if self.gfx.is_none() {
                    self.gfx = g.map(|SendGfx(g)| g);
                    self.idle_since = Some(Instant::now());
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => self.warming = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    /// Left or right click on the tray icon. `icon` = icon rect, physical px.
    pub fn tray_clicked(&mut self, icon: win::Rect, state: &UiState) {
        if self.popup.as_ref().is_some_and(|p| !p.is_closing()) {
            self.popup.as_mut().unwrap().close();
            return;
        }
        // The click that dismissed it (focus loss) also lands here: don't reopen.
        if self.popup_closed_at.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
            return;
        }
        let Some(g) = self.gfx() else { return };
        let p = Popup::open(g, icon, state);
        self.popup = p;
        self.last = Instant::now();
        self.animating = true;
    }

    pub fn open_settings(&mut self, state: &UiState) {
        if let Some(s) = self.settings.as_mut() {
            s.focus();
            return;
        }
        let Some(g) = self.gfx() else { return };
        self.settings = Settings::open(g, state);
        self.last = Instant::now();
        self.animating = true;
    }

    /// Rulers on every monitor, to line them up by eye.
    pub fn open_align(&mut self, state: &UiState) {
        if self.align.is_some() {
            return;
        }
        let Some(g) = self.gfx() else { return };
        self.align = Align::open(g, state);
        self.last = Instant::now();
        self.animating = true;
    }

    /// Debug (`--render-settings`): the rulers into PNGs, one per monitor.
    pub fn debug_align(&mut self, state: &UiState, dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let Some(g) = self.gfx() else { return Vec::new() };
        let Some(mut a) = Align::open(g, state) else { return Vec::new() };
        let g = self.gfx.as_ref().unwrap();
        for _ in 0..30 {
            a.tick(g, 1.0 / 60.0, state);
        }
        a.debug_snapshot(g, state, dir)
    }

    /// Process input, animate, paint. Call once per loop iteration.
    pub fn tick(&mut self, state: &UiState, notches: &[NotchInfo]) -> Vec<UiAction> {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.05);
        self.last = now;
        let mut out = Vec::new();
        let mut open_settings = false;
        self.poll_warming();

        // Keep a notch per covered window.
        let live: HashSet<Hwnd> = notches.iter().map(|n| n.target).collect();
        self.notches.retain(|t, _| live.contains(t));
        if !notches.is_empty() && self.gfx().is_some() {
            let g = self.gfx.as_ref().unwrap();
            for info in notches {
                if !self.notches.contains_key(&info.target) {
                    if let Some(n) = Notch::new(g, info) {
                        self.notches.insert(info.target, n);
                    }
                }
            }
        }

        let Some(g) = self.gfx.as_ref() else { return out };
        let mut animating = false;

        if let Some(p) = self.popup.as_mut() {
            let r = p.tick(g, dt, state);
            animating |= r.animating;
            out.extend(r.actions);
            open_settings |= r.open_settings;
            if r.done {
                self.popup = None;
                self.popup_closed_at = Some(now);
            }
        }
        if let Some(s) = self.settings.as_mut() {
            let r = s.tick(g, dt, state);
            animating |= r.animating;
            out.extend(r.actions);
            if r.done {
                self.settings = None;
            }
        }
        if let Some(a) = self.align.as_mut() {
            let r = a.tick(g, dt, state);
            animating |= r.animating;
            out.extend(r.actions);
            if r.done {
                self.align = None;
            }
        }
        for info in notches {
            if let Some(n) = self.notches.get_mut(&info.target) {
                let r = n.tick(g, dt, info);
                animating |= r.animating;
                out.extend(r.actions);
            }
        }
        if open_settings {
            self.open_settings(state);
            animating = true;
        }
        if out.contains(&UiAction::Quit) {
            self.popup = None;
            self.settings = None;
            self.align = None;
            self.notches.clear();
        }
        self.animating = animating;

        // Nothing on screen for a while: hand the GPU memory back.
        if self.popup.is_none() && self.settings.is_none() && self.align.is_none() && self.notches.is_empty() {
            let since = *self.idle_since.get_or_insert(now);
            if now - since >= KEEP_WARM {
                self.gfx = None;
                self.idle_since = None;
            }
        } else {
            self.idle_since = None;
        }
        out
    }

    /// When the loop should wake next for the UI (None = no UI to service).
    pub fn next_frame(&self) -> Option<Instant> {
        if self.animating {
            return Some(self.last + FRAME);
        }
        // Hover polling (notches, click-through margins).
        if self.popup.is_some() || self.settings.is_some() || !self.notches.is_empty() {
            return Some(self.last + POLL);
        }
        if self.warming.is_some() {
            return Some(self.last + POLL);
        }
        // Wake once more to release the warm device.
        self.idle_since.filter(|_| self.gfx.is_some()).map(|t| t + KEEP_WARM)
    }

    /// The notch window over `target`, if any.
    pub fn notch_hwnd(&self, target: Hwnd) -> Option<Hwnd> {
        self.notches.get(&target).map(|n| n.hwnd())
    }

    /// Our UI windows (to keep out of target detection, screenshots…).
    /// Hide every window of ours from capture (protecting) or show it.
    pub fn set_capture_hidden(&self, hide: bool) {
        window::set_capture_hidden(hide);
        for h in self.hwnds() {
            window::apply_capture(h);
        }
    }

    pub fn hwnds(&self) -> Vec<Hwnd> {
        let mut v: Vec<Hwnd> = self.notches.values().map(|n| n.hwnd()).collect();
        v.extend(self.popup.as_ref().map(|p| p.hwnd()));
        v.extend(self.settings.as_ref().map(|s| s.hwnd()));
        if let Some(a) = &self.align {
            v.extend(a.hwnds());
        }
        v
    }
}

/// The device built by `prewarm`'s worker. Direct2D/D3D11 objects here are
/// created single-threaded but only ever used by one thread at a time: built
/// there, then handed over whole and used only on the UI thread.
struct SendGfx(gfx::Gfx);
unsafe impl Send for SendGfx {}

/// What one component reports after a tick.
#[derive(Default)]
pub struct TickResult {
    pub actions: Vec<UiAction>,
    pub animating: bool,
    /// Finished closing; drop it.
    pub done: bool,
    pub open_settings: bool,
}
