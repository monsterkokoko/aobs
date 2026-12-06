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
}

impl Default for Config {
    fn default() -> Self {
        let v = |items: &[&str]| items.iter().map(|s| s.to_string()).collect();
        Self {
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
            cursor_physical: false,
            cursor_edge: false,
            cursor_edge_mm: 15.0,
            cursor_edge_fast: 900.0,
            monitor_layout: Default::default(),
            tray_pins: v(&["alttab"]),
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
        set(&self.mic_ignore)
    }

    pub fn free_monitor_set(&self) -> HashSet<String> {
        self.free_monitors.iter().map(|m| m.to_lowercase()).collect()
    }

    pub fn teams_audio_set(&self) -> HashSet<String> {
        set(&self.teams_audio_apps)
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
    if let Some(c) = parse(&path()) {
        return c;
    }
    if path().exists() {
        // Keep the broken one for the user to look at.
        let _ = std::fs::copy(path(), path().with_extension("broken.json"));
    }
    parse(&backup_path()).unwrap_or_default()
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
