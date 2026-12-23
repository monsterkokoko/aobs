use std::collections::HashSet;
use std::path::PathBuf;
use std::time::SystemTime;

use aobs_spoiler::Palette;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    /// Master switch (tray left-click).
    pub enabled: bool,
    /// Interface language: "ru" | "en" | "uk"; "" = Windows' own. A config
    /// from before the languages has none: it was Russian, it stays so.
    #[serde(default = "lang_before_languages")]
    pub lang: String,
    // There is no "mode" any more: aobs always sleeps until a call or stream
    // is detected (nobody watches otherwise). An old "mode" key is ignored.
    /// Executable names to hide, e.g. "telegram.exe".
    pub targets: Vec<String>,
    /// exe name → full path (for app icons in the settings UI).
    pub paths: std::collections::BTreeMap<String, String>,
    /// Running any of these counts as streaming/recording.
    pub stream_apps: Vec<String>,
    /// Apps that keep the mic open permanently; their mic use doesn't count as a call.
    pub mic_ignore: Vec<String>,
    /// "graphite" | "mist" | "lavender"
    pub palette: String,
    /// During a call aobs handles Alt+Tab itself, without Windows' grid of
    /// live previews (those can't be veiled). Off: the usual Alt+Tab.
    pub alttab_no_grid: bool,
    /// The notch over hidden windows: "eye" (dark tab with an eye),
    /// "compact" (thin sliver) or "off" (none: windows can't be shown on the
    /// stream one by one).
    pub notch: String,
    /// During a call, route these apps' sound through aobs so the screen
    /// share hears it (see `audio`). Needs VB-CABLE (installed on demand).
    pub teams_audio: bool,
    /// Executables whose sound goes on the stream (their child processes too).
    pub teams_audio_apps: Vec<String>,
    /// Output to route them through (name substring); "" = VB-CABLE.
    pub teams_audio_device: String,
    /// Where aobs plays the relayed sound for the user (MMDevice id); "" =
    /// whatever Windows' default output is. Windows hops to a newly plugged
    /// monitor's HDMI sound; a fixed pick keeps Teams in the headset.
    pub teams_audio_out: String,
    /// Its name, to show it while it's unplugged.
    pub teams_audio_out_name: String,
    /// Performance mode: a flat black veil drawn once (no live mist, no GPU
    /// work per frame) and no interface animations.
    pub performance: bool,
    /// Monitors (`monitors::Display::id`) where hidden apps' windows are
    /// NOT veiled: a window lying only on these shows on the stream as is.
    pub free_monitors: Vec<String>,
    /// This PC has had two monitors or more at some point: the "Несколько
    /// мониторов" page shows from then on (also while one is unplugged).
    pub monitors_seen: bool,
    /// The cursor crosses monitors at the same real height (`cursor`).
    pub cursor_physical: bool,
    /// The edge between monitors holds the cursor: it crosses only when
    /// pushed past it (`cursor`).
    pub cursor_edge: bool,
    /// How far to push past the edge to cross, mm.
    pub cursor_edge_mm: f32,
    /// Moving this fast crosses without a stop, mm/s on the screen; 0 = never.
    pub cursor_edge_fast: f32,
    /// Where each monitor really stands, from the ruler alignment: id →
    /// [x, y] mm. Missing ones are worked out from Windows' arrangement.
    pub monitor_layout: std::collections::BTreeMap<String, [f32; 2]>,
    /// Switches pinned to the tray popup, in order (`ui::pins::Pin::id`):
    /// "alttab", "performance", "teams_audio", "cursor", "autostart".
    pub tray_pins: Vec<String>,
    /// Numbers standing in the tray as icons of their own, in order (pin
    /// ids: "stat:cpu", "stat:cpu_temp", "battery:<device>").
    pub tray_icons: Vec<String>,
    /// Old switch: the Mute key (volume-knob press) plays/pauses. Moved into
    /// the first profile's knob press on load (see `migrate`).
    #[serde(skip_serializing)]
    pub mute_play_pause: bool,
    /// Keyboards, mice, headsets: profiles and how the active one shows.
    pub devices: DevicesCfg,
    /// The microphone page: noise suppression, voice, bad connection.
    pub mic: MicCfg,
    /// The taskbar's look (see `taskbar`): what TranslucentTB does.
    pub taskbar: TaskbarCfg,
    /// AI agents in the agent notch (see `agents`).
    pub agents: AgentsCfg,
}

/// The agent notch: what it does with the agents' questions.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AgentsCfg {
    /// Permission requests are answered in the notch (else it only shows
    /// that the agent waits, and the answer is given in its window).
    pub answer: bool,
    /// Seconds a question waits in the notch before the agent asks in its
    /// own window.
    pub wait: f32,
    /// Seconds the notch stays open before folding into the eye.
    pub hold: f32,
    /// The agent is listened to. Its hooks stay in place when off (taking
    /// them out wouldn't reach sessions already running): aobs ignores it.
    pub claude: bool,
    pub codex: bool,
    /// The folded tab is hidden until the cursor comes to the top edge,
    /// agents at work or not (a new question or a finished turn still
    /// opens it).
    pub hover: bool,
    /// A working agent shows in the tab (its spark moving); off, the notch
    /// comes out only for questions and results.
    pub work: bool,
}

impl Default for AgentsCfg {
    fn default() -> Self {
        Self { answer: true, wait: 60.0, hold: 5.0, claude: true, codex: true, hover: false, work: true }
    }
}

impl AgentsCfg {
    pub fn listens(&self, a: crate::agents::Agent) -> bool {
        match a {
            crate::agents::Agent::Claude => self.claude,
            crate::agents::Agent::Codex => self.codex,
            crate::agents::Agent::Other => true,
        }
    }
}

/// How the taskbar looks in one situation (or for one app's windows).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct TbLook {
    /// This situation has its own look (the desktop's always does).
    pub on: bool,
    /// "normal" (as Windows has it) | "opaque" | "clear" | "blur" | "acrylic".
    pub accent: String,
    /// "#RRGGBBAA".
    pub color: String,
    /// The "show desktop" sliver at the right end (Windows 10).
    pub peek: bool,
    /// The line along the taskbar's edge (Windows 11).
    pub line: bool,
    /// Windows of these apps get their own look (visible / maximized).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<TbRule>,
}

impl TbLook {
    pub fn new(on: bool, accent: &str, peek: bool, line: bool) -> Self {
        Self { on, accent: accent.into(), color: "#00000000".into(), peek, line, rules: Vec::new() }
    }
}

impl Default for TbLook {
    fn default() -> Self {
        Self::new(true, "clear", true, false)
    }
}

/// A window that gets its own look: by exe (lower-case), class (exact) or
/// title (part of it). One of the three is set.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct TbRule {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub app: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub class: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub look: TbLook,
}

/// The taskbar's look per situation, as TranslucentTB has them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct TaskbarCfg {
    /// aobs paints the taskbar (off: Windows' own look, untouched).
    pub on: bool,
    pub desktop: TbLook,
    pub visible: TbLook,
    pub maximized: TbLook,
    pub start: TbLook,
    pub search: TbLook,
    pub task_view: TbLook,
    pub battery: TbLook,
    /// Windows that don't count as windows: by exe, class, part of title.
    pub ignore_apps: Vec<String>,
    pub ignore_classes: Vec<String>,
    pub ignore_titles: Vec<String>,
}

impl Default for TaskbarCfg {
    fn default() -> Self {
        Self {
            on: true,
            desktop: TbLook::new(true, "clear", false, false),
            visible: TbLook::new(false, "clear", true, false),
            maximized: TbLook::new(true, "blur", true, true),
            start: TbLook::new(true, "normal", true, true),
            search: TbLook::new(true, "normal", true, true),
            task_view: TbLook::new(true, "normal", false, true),
            battery: TbLook { color: "#00000000".into(), ..TbLook::new(false, "opaque", true, false) },
            ignore_apps: Vec::new(),
            ignore_classes: Vec::new(),
            ignore_titles: Vec::new(),
        }
    }
}

impl TaskbarCfg {
    /// Situations in the order of `taskbar::STATES`.
    pub fn look(&self, i: usize) -> &TbLook {
        match i {
            1 => &self.visible,
            2 => &self.maximized,
            3 => &self.start,
            4 => &self.search,
            5 => &self.task_view,
            6 => &self.battery,
            _ => &self.desktop,
        }
    }

    pub fn look_mut(&mut self, i: usize) -> &mut TbLook {
        match i {
            1 => &mut self.visible,
            2 => &mut self.maximized,
            3 => &mut self.start,
            4 => &mut self.search,
            5 => &mut self.task_view,
            6 => &mut self.battery,
            _ => &mut self.desktop,
        }
    }

    /// A situation's look, or one of its app rules'.
    pub fn look_at(&self, i: usize, rule: Option<usize>) -> Option<&TbLook> {
        let l = self.look(i);
        match rule {
            None => Some(l),
            Some(r) => l.rules.get(r).map(|r| &r.look),
        }
    }

    pub fn look_at_mut(&mut self, i: usize, rule: Option<usize>) -> Option<&mut TbLook> {
        let l = self.look_mut(i);
        match rule {
            None => Some(l),
            Some(r) => l.rules.get_mut(r).map(|r| &mut r.look),
        }
    }
}

/// Microphone effects (see `micfx`): what the effect inside the mic does.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct MicCfg {
    /// Effects on (the effect stays in the mic either way; off = untouched).
    pub on: bool,
    /// Capture endpoint (MMDevice id) the effect was put into, and its name.
    pub device: String,
    pub device_name: String,
    pub denoise: bool,
    /// RNNoise (10 ms) instead of DeepFilterNet (30 ms).
    pub denoise_fast: bool,
    /// 0..1: how much noise to take away.
    pub strength: f32,
    /// Semitones, −12..12 (0 = own voice).
    pub pitch: f32,
    /// The last non-zero pitch (the pin switches between it and 0).
    pub pitch_last: f32,
    /// PSOLA (≈20 ms) instead of the spectral shifter (60 ms).
    pub pitch_fast: bool,
    /// Bad connection 0..1, and whether it's on.
    pub glitch: f32,
    pub glitch_on: bool,
}

impl Default for MicCfg {
    fn default() -> Self {
        Self {
            on: true,
            device: String::new(),
            device_name: String::new(),
            denoise: true,
            denoise_fast: false,
            strength: 0.85,
            pitch: 0.0,
            pitch_last: 5.0,
            pitch_fast: true,
            glitch: 0.35,
            glitch_on: false,
        }
    }
}

/// One profile: what the knob and keys do, the keyboard light, mouse DPI
/// and report rate, and the apps that switch to it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Profile {
    /// Look (`profiles::ICONS`): "main", "music", "games", …
    pub icon: String,
    pub name: String,
    /// Knob turn: "volume" | "tracks" | "scroll" | "zoom" | "tabs" | "undo" | "light".
    pub knob_turn: String,
    /// Knob press: "mute" | "play" | "next" | "profile" | "none".
    pub knob_press: String,
    /// Knob turned to "tracks": this many steps in quick succession switch
    /// one track (1..=5), so a stray step does nothing.
    pub knob_ticks: u8,
    /// Keys that do something else (any keyboard).
    pub remaps: Vec<Remap>,
    /// Keyboard light: mode (`devices::aula::MODES`), brightness 0..4, speed 0..4.
    pub light: [u8; 3],
    /// Device id → DPI / report rate (Hz); missing: as the device has it.
    pub dpi: std::collections::BTreeMap<String, u16>,
    pub rate: std::collections::BTreeMap<String, u16>,
    /// Device id → DPI levels a button cycles through (missing: the usual
    /// 400 / 800 / 1600 / 3200), and the DPI held by "DPI shift".
    pub dpi_stages: std::collections::BTreeMap<String, Vec<u16>>,
    pub dpi_shift: std::collections::BTreeMap<String, u16>,
    /// Lower-case exe names: in front, they switch to this profile.
    pub apps: Vec<String>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            icon: "main".into(),
            // Stored: the name it is first given stays, in any language.
            name: crate::i18n::tr("Основной").into(),
            knob_turn: "volume".into(),
            knob_press: "mute".into(),
            knob_ticks: 2,
            remaps: Vec::new(),
            light: [4, 4, 3],
            dpi: Default::default(),
            rate: Default::default(),
            dpi_stages: Default::default(),
            dpi_shift: Default::default(),
            apps: Vec::new(),
        }
    }
}

/// Key or mouse button `from` (virtual-key code: mouse buttons are
/// 2 right, 4 middle, 5 back, 6 forward) sends `to` with modifiers `mods`
/// (bit 0 Ctrl, 1 Shift, 2 Alt, 3 Win) — or, if `act` is set, does that
/// instead: "tap:<vk>" (a media key), "profile:next", "profile:<name>",
/// "dpi:cycle" | "dpi:up" | "dpi:down" | "dpi:shift",
/// "light:next" | "light:prev" | "light:up" | "light:down", "off",
/// "run:<path>" (start a program, open a file), "url:<address>",
/// "text:<text>" (types it), "macro:<name>" (`DevicesCfg::macros`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(default)]
pub struct Remap {
    pub from: u32,
    pub to: u32,
    pub mods: u8,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub act: String,
    /// A "run:" bind pressed while the program's window is already in
    /// front: "" nothing | "min" minimizes it | "close" closes it | "move" moves it to the next
    /// monitor.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub focused: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct DevicesCfg {
    pub profiles: Vec<Profile>,
    /// Index into `profiles` chosen by hand (knob, tray, settings).
    pub active: usize,
    /// Switch to a profile while one of its apps is in front.
    pub auto_apps: bool,
    /// How the keyboard shows a profile switch: "blink" (the light breathes
    /// as many times as its number) | "wave" (a band of light sweeps over
    /// the keys as many times) | "none".
    pub indicate: String,
    /// An island drops from the top of the screen with the new profile.
    pub indicate_screen: bool,
    /// …and when a key flips one of the app's switches (`pin:` binds).
    pub indicate_binds: bool,
    /// …and a mic effect flipped by a key sounds (`chime`).
    pub bind_sound: bool,
    /// Recorded macros, shared by every profile (a key runs one by name).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub macros: Vec<Macro>,
    /// Devices that keep the active profile's DPI and rate in their own
    /// memory (they work so without aobs, on any PC).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub onboard: Vec<String>,
    /// Device id → charge (%) at which a notice drops from the top of the
    /// screen. Missing: no notice.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub battery_alert: std::collections::BTreeMap<String, u8>,
}

/// The charge a low-battery notice starts at.
pub const BATTERY_ALERT: u8 = 20;

/// At most this many device profiles.
pub const MAX_PROFILES: usize = 8;

/// A profile as a file of its own (to share it, or take it to another PC).
#[derive(Serialize, Deserialize)]
struct ProfileFile {
    aobs_profile: u32,
    profile: Profile,
    #[serde(default)]
    macros: Vec<Macro>,
}

/// Everything about devices as one file: every profile, the macros, how a
/// switch shows, which mice keep settings in their own memory.
#[derive(Serialize, Deserialize)]
struct DevicesFile {
    aobs_devices: u32,
    devices: DevicesCfg,
}

/// What a file brought in.
#[derive(Debug, PartialEq, Eq)]
pub enum Imported {
    /// The whole set, in place of the one there was.
    All,
    /// One profile (an older file), added at this index.
    Profile(usize),
}

/// `base`, or "base 2", "base 3"… whichever isn't taken.
fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.into();
    }
    (2..).map(|k| format!("{base} {k}")).find(|n| !taken(n)).unwrap_or_else(|| base.into())
}

/// Keys that switch to other profiles mean nothing in another set of them.
fn drop_profile_keys(p: &mut Profile) {
    p.remaps.retain(|r| !r.act.starts_with("profile:") || r.act == "profile:next");
}

impl DevicesCfg {
    /// Every profile and device setting, as a file's text.
    pub fn export_all(&self) -> Option<String> {
        serde_json::to_string_pretty(&DevicesFile { aobs_devices: 1, devices: self.clone() }).ok()
    }

    /// A saved set replaces this one; a single profile is added to it.
    /// None if the text is neither, or there's no room for the profile.
    pub fn import_file(&mut self, text: &str, max: usize) -> Option<Imported> {
        let text = text.trim_start_matches('\u{feff}');
        if let Ok(f) = serde_json::from_str::<DevicesFile>(text) {
            if f.aobs_devices != 1 {
                return None;
            }
            let mut d = f.devices;
            d.profiles.truncate(max);
            d.fix();
            *self = d;
            return Some(Imported::All);
        }
        self.import_profile(text, max).map(Imported::Profile)
    }

    /// Profile `i` with the macros its keys run, as a file's text (the
    /// older one-profile files, still read by `import_file`).
    #[cfg(test)]
    pub fn export_profile(&self, i: usize) -> Option<String> {
        let mut p = self.profiles.get(i)?.clone();
        drop_profile_keys(&mut p);
        let macros = self.macros.iter().filter(|m| p.remaps.iter().any(|r| r.act.strip_prefix("macro:") == Some(&m.name))).cloned().collect();
        serde_json::to_string_pretty(&ProfileFile { aobs_profile: 1, profile: p, macros }).ok()
    }

    /// Add the profile in `text` as a new one (names that are taken get a
    /// number). Its index; None if it isn't a profile or there's no room.
    pub fn import_profile(&mut self, text: &str, max: usize) -> Option<usize> {
        let f: ProfileFile = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        if f.aobs_profile != 1 || self.profiles.len() >= max {
            return None;
        }
        let mut p = f.profile;
        drop_profile_keys(&mut p);
        let base = if p.name.trim().is_empty() { crate::i18n::tr("Профиль").to_string() } else { p.name.trim().to_string() };
        p.name = free_name(&base, |n| self.profiles.iter().any(|q| q.name == n));
        // Its keys follow their macros' new names.
        let runs: Vec<Option<usize>> = p.remaps.iter().map(|r| r.act.strip_prefix("macro:").and_then(|n| f.macros.iter().position(|m| m.name == n))).collect();
        let mut names = Vec::new();
        for mut m in f.macros {
            m.name = free_name(&m.name, |n| self.macros.iter().any(|q| q.name == n));
            names.push(m.name.clone());
            self.macros.push(m);
        }
        for (r, run) in p.remaps.iter_mut().zip(runs) {
            if let Some(k) = run {
                r.act = format!("macro:{}", names[k]);
            }
        }
        // One profile per app: those already taken stay where they are.
        p.apps.retain(|a| !self.profiles.iter().any(|q| q.apps.contains(a)));
        self.profiles.push(p);
        Some(self.profiles.len() - 1)
    }
}

/// Key presses and releases with the pauses between them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(default)]
pub struct Macro {
    pub name: String,
    /// (virtual key, released, ms after the previous step)
    pub steps: Vec<(u16, bool, u32)>,
    /// "once" | "hold" (again and again while held) | "toggle" (a press
    /// starts it going round, the next one stops it).
    pub repeat: String,
}

impl Default for DevicesCfg {
    fn default() -> Self {
        Self { profiles: vec![Profile::default()], active: 0, auto_apps: true, indicate: "blink".into(), indicate_screen: true, indicate_binds: true, bind_sound: true, macros: Vec::new(), onboard: Vec::new(), battery_alert: Default::default() }
    }
}

impl DevicesCfg {
    /// Never empty, `active` in range.
    pub fn fix(&mut self) {
        if self.profiles.is_empty() {
            self.profiles.push(Profile::default());
        }
        self.active = self.active.min(self.profiles.len() - 1);
        // Macros no key runs any more go.
        let used = |m: &Macro| {
            let act = format!("macro:{}", m.name);
            self.profiles.iter().any(|p| p.remaps.iter().any(|r| r.act == act))
        };
        let keep: Vec<bool> = self.macros.iter().map(used).collect();
        let mut k = keep.iter();
        self.macros.retain(|_| *k.next().unwrap_or(&true));
    }
}

impl Default for Config {
    fn default() -> Self {
        let v = |items: &[&str]| items.iter().map(|s| s.to_string()).collect();
        Self {
            lang: String::new(),
            enabled: true,
            targets: v(&["telegram.exe"]),
            paths: Default::default(),
            stream_apps: v(&["obs64.exe", "obs32.exe", "streamlabs obs.exe", "xsplit.core.exe", "twitchstudio.exe"]),
            mic_ignore: v(&[
                "voicemoddesktop.exe",
                "voice-changer-native-client.exe",
                "soundpad.exe",
                "voicestudio.exe",
                "clownfishvoicechanger.exe",
                "nvidia broadcast.exe",
            ]),
            palette: "mist".into(),
            alttab_no_grid: true,
            notch: "eye".into(),
            teams_audio: false,
            teams_audio_apps: v(&["ms-teams.exe", "teams.exe"]),
            teams_audio_device: String::new(),
            teams_audio_out: String::new(),
            teams_audio_out_name: String::new(),
            performance: false,
            free_monitors: Vec::new(),
            monitors_seen: false,
            cursor_physical: false,
            cursor_edge: false,
            cursor_edge_mm: 15.0,
            cursor_edge_fast: 900.0,
            monitor_layout: Default::default(),
            tray_pins: v(&["alttab"]),
            tray_icons: Vec::new(),
            mute_play_pause: false,
            devices: DevicesCfg::default(),
            mic: MicCfg::default(),
            taskbar: TaskbarCfg::default(),
            agents: AgentsCfg::default(),
        }
    }
}

fn set(items: &[String]) -> HashSet<String> {
    items.iter().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect()
}

impl Config {
    pub fn palette(&self) -> Palette {
        match self.palette.as_str() {
            "graphite" => Palette::GRAPHITE,
            "lavender" => Palette::LAVENDER,
            _ => Palette::MIST,
        }
    }

    pub fn target_set(&self) -> HashSet<String> {
        set(&self.targets)
    }

    pub fn stream_set(&self) -> HashSet<String> {
        set(&self.stream_apps)
    }

    pub fn mic_ignore_set(&self) -> HashSet<String> {
        // aobs itself ("Послушать себя") is no call.
        let mut s = set(&self.mic_ignore);
        s.insert("aobs.exe".into());
        s
    }

    pub fn free_monitor_set(&self) -> HashSet<String> {
        self.free_monitors.iter().map(|m| m.to_lowercase()).collect()
    }

    pub fn teams_audio_set(&self) -> HashSet<String> {
        set(&self.teams_audio_apps)
    }

    /// Old settings into their new place. True if anything changed.
    pub fn migrate(&mut self) -> bool {
        let before = self.devices.clone();
        self.devices.fix();
        if std::mem::take(&mut self.mute_play_pause) {
            if let Some(p) = self.devices.profiles.first_mut() {
                p.knob_press = "play".into();
            }
        }
        before != self.devices
    }
}

/// Performance mode, readable from anywhere (UI springs, veils) without
/// threading the config through. Kept in sync by main.rs.
static PERF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn perf() -> bool {
    PERF.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_perf(on: bool) {
    PERF.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn lang_before_languages() -> String {
    "ru".into()
}

pub fn path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("aobs")
        .join("config.json")
}

fn parse(p: &std::path::Path) -> Option<Config> {
    // Notepad may save "UTF-8 with BOM"; serde_json rejects the BOM.
    let s = std::fs::read_to_string(p).ok()?;
    serde_json::from_str(s.trim_start_matches('\u{feff}')).ok()
}

fn backup_path() -> PathBuf {
    path().with_extension("json.bak")
}

/// The saved settings. A file that doesn't read (half-written, edited by
/// hand with a typo) falls back to the last good copy, never to defaults
/// that the next save would write over the user's rulers and switches.
pub fn load() -> Config {
    load_from().0
}

/// The saved settings and where they came from: "file", "backup" (the
/// file didn't read), "defaults" (neither did).
pub fn load_from() -> (Config, &'static str) {
    if let Some(c) = parse(&path()) {
        return (c, "file");
    }
    if path().exists() {
        // Keep the broken one for the user to look at.
        let _ = std::fs::copy(path(), path().with_extension("broken.json"));
    }
    match parse(&backup_path()) {
        Some(c) => (c, "backup"),
        None => (Config::default(), "defaults"),
    }
}

/// Reread after the file changed; None if it doesn't read right now (keep
/// what's in memory).
pub fn reload() -> Option<Config> {
    parse(&path())
}

pub fn save(c: &Config) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(s) = serde_json::to_string_pretty(c) else { return };
    // Write aside, then swap in: a crash or power cut mid-write can't leave
    // a half file behind. The previous good file becomes the backup.
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, &s).is_err() {
        let _ = std::fs::write(&p, s);
        return;
    }
    if parse(&p).is_some() {
        let _ = std::fs::copy(&p, backup_path());
    }
    if std::fs::rename(&tmp, &p).is_err() {
        let _ = std::fs::write(&p, s);
        let _ = std::fs::remove_file(&tmp);
    }
}

pub fn modified() -> Option<SystemTime> {
    std::fs::metadata(path()).ok()?.modified().ok()
}

#[cfg(test)]
mod profile_file_tests {
    use super::*;

    #[test]
    fn export_import_round_trip() {
        let mut a = DevicesCfg::default();
        a.macros.push(Macro { name: "Макрос 1".into(), steps: vec![(0x41, false, 0), (0x41, true, 80)], repeat: "hold".into() }); // no-i18n
        a.profiles.push(Profile { name: "Игры".into(), ..Default::default() }); // no-i18n
        let p = &mut a.profiles[0];
        p.remaps.push(Remap { from: 5, act: "macro:Макрос 1".into(), ..Default::default() }); // no-i18n
        p.remaps.push(Remap { from: 6, act: "profile:Игры".into(), ..Default::default() }); // no-i18n
        p.remaps.push(Remap { from: 4, act: "url:ya.ru".into(), ..Default::default() });
        p.apps.push("game.exe".into());
        let text = a.export_profile(0).unwrap();

        // Into a set that already has the same names.
        let mut b = a.clone();
        let i = b.import_profile(&text, MAX_PROFILES).unwrap();
        let q = &b.profiles[i];
        assert_eq!(q.name, "Основной 2"); // no-i18n
        assert!(q.apps.is_empty(), "the app stays with its profile");
        assert!(!q.remaps.iter().any(|r| r.act.starts_with("profile:")));
        assert!(q.remaps.iter().any(|r| r.act == "macro:Макрос 1 2")); // no-i18n
        assert!(q.remaps.iter().any(|r| r.act == "url:ya.ru"));
        assert_eq!(b.macros.len(), 2);
        b.fix();
        assert_eq!(b.macros.len(), 2, "both macros are run by a key");

        assert_eq!(DevicesCfg::default().import_profile("{}", MAX_PROFILES), None);
        let mut full = DevicesCfg { profiles: vec![Profile::default(); MAX_PROFILES], ..Default::default() };
        assert_eq!(full.import_profile(&text, MAX_PROFILES), None);
    }

    #[test]
    fn whole_set_round_trip() {
        let mut a = DevicesCfg::default();
        a.profiles.push(Profile { name: "Игры".into(), apps: vec!["game.exe".into()], ..Default::default() }); // no-i18n
        a.profiles[0].remaps.push(Remap { from: 5, act: "macro:m".into(), ..Default::default() });
        a.profiles[0].dpi.insert("mouse-1".into(), 1600);
        a.macros.push(Macro { name: "m".into(), steps: vec![(0x41, false, 0)], repeat: "once".into() });
        a.onboard.push("mouse-1".into());
        a.active = 1;
        a.auto_apps = false;
        a.indicate = "wave".into();
        a.indicate_screen = false;
        let text = a.export_all().unwrap();

        let mut b = DevicesCfg::default();
        assert_eq!(b.import_file(&text, MAX_PROFILES), Some(Imported::All));
        assert_eq!(b, a);

        // An older one-profile file is still added as before.
        let one = a.export_profile(1).unwrap();
        assert_eq!(b.import_file(&one, MAX_PROFILES), Some(Imported::Profile(2)));
        assert_eq!(b.profiles[2].name, "Игры 2"); // no-i18n

        assert_eq!(b.import_file("{\"aobs_devices\": 2, \"devices\": {}}", MAX_PROFILES), None);
        assert_eq!(b.import_file("nonsense", MAX_PROFILES), None);
    }

    #[test]
    fn unused_macros_go() {
        let mut c = DevicesCfg::default();
        c.macros.push(Macro { name: "x".into(), ..Default::default() });
        c.fix();
        assert!(c.macros.is_empty());
    }
}
