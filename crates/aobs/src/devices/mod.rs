//! Keyboards, mice and headsets aobs can set up itself (instead of their
//! vendors' apps): what is plugged in, battery, light, DPI, report rate.
//!
//! One background thread owns every device handle: it rescans every few
//! seconds, publishes a snapshot (`Devices::list`) and brings each device
//! to the wanted state (`Devices::want`) — on change, and again whenever a
//! device comes back (replugged, woke up).

pub mod aula;
pub mod hid;
pub mod logi;

use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    Keyboard,
    Mouse,
    Headset,
    #[default]
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub pct: u8,
    pub charging: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dpi {
    pub now: u16,
    pub min: u16,
    pub max: u16,
}

/// A device as the settings show it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    /// Stable across runs: profiles keep settings under it.
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Answering now (a wireless one may sleep or be off).
    pub online: bool,
    pub battery: Option<Battery>,
    /// Backlight modes (`aula::MODES`) can be set.
    pub light: bool,
    pub dpi: Option<Dpi>,
    /// Report rates it can do (Hz) and the current one.
    pub rates: Vec<u16>,
    pub rate: Option<u16>,
    /// Nothing to set up (shown so it's clear it was seen).
    pub plain: bool,
    /// Which variant of its model (Logitech's "extended model": the
    /// colour, 0 the base one).
    pub variant: u8,
    /// Has an onboard memory aobs can save DPI and rate into.
    pub onboard: bool,
}

/// Devices whose charge just fell to their notice level (`at`: id → %).
/// `told` keeps who was told, until it charges (on the cable, or a few
/// percent over the level). A device out of touch changes nothing.
pub fn newly_low<'a>(list: &'a [Device], at: &std::collections::BTreeMap<String, u8>, told: &mut std::collections::HashSet<String>) -> Vec<&'a Device> {
    let mut out = Vec::new();
    for d in list.iter().filter(|d| d.online) {
        let (Some(b), Some(&level)) = (d.battery, at.get(&d.id)) else {
            told.remove(&d.id);
            continue;
        };
        if b.charging || b.pct >= level.saturating_add(3) {
            told.remove(&d.id);
        } else if b.pct <= level && told.insert(d.id.clone()) {
            out.push(d);
        }
    }
    out
}

/// Id of the AULA F75 in profiles.
pub const AULA_ID: &str = "aula-f75";

/// DPI while "DPI shift" is held, unless the profile says otherwise.
pub const DPI_SHIFT: u16 = 400;

/// The DPI levels of `dev` in profile `p` (sorted, at least one). Until
/// they're set: the usual ones, with the DPI it runs at now among them.
pub fn dpi_stages(p: &crate::config::Profile, dev: &Device) -> Vec<u16> {
    let Some(d) = dev.dpi else { return vec![800] };
    let now = p.dpi.get(&dev.id).copied().unwrap_or(d.now);
    let mut v: Vec<u16> = match p.dpi_stages.get(&dev.id) {
        Some(s) if !s.is_empty() => s.clone(),
        _ => {
            let mut v: Vec<u16> = [400, 800, 1600, 3200].into_iter().filter(|&s| s >= d.min && s <= d.max).collect();
            if !v.contains(&now) {
                // Take the place of the nearest usual one.
                if v.len() >= 4 {
                    if let Some(i) = (0..v.len()).min_by_key(|&i| (v[i] as i32 - now as i32).abs()) {
                        v.remove(i);
                    }
                }
                v.push(now);
            }
            v
        }
    };
    if v.is_empty() {
        v.push(now);
    }
    v.sort_unstable();
    v.dedup();
    v
}

/// What the devices should be set to (the active profile).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Want {
    /// Keyboard light: (mode, brightness 0..4, speed 0..4).
    pub light: Option<(u8, u8, u8)>,
    /// Device id → DPI / report rate (missing: leave as is).
    pub dpi: HashMap<String, u16>,
    pub rate: HashMap<String, u16>,
    /// Device id → what to keep in its own memory (works without aobs).
    pub onboard: HashMap<String, Onboard>,
}

/// What a mouse keeps in its memory: the DPI it starts at, its other
/// levels, the report rate.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Onboard {
    pub dpi: u16,
    pub levels: Vec<u16>,
    pub rate: Option<u16>,
}

/// A line in `onboard.log` next to the config (what went into mice).
fn onboard_log(line: &str) {
    use std::io::Write;
    let p = crate::config::path().with_file_name("onboard.log");
    // Kept short: started afresh past 64 KB.
    let fresh = std::fs::metadata(&p).is_ok_and(|m| m.len() > 64 * 1024);
    let f = std::fs::OpenOptions::new().create(true).append(!fresh).write(true).truncate(fresh).open(&p);
    if let Ok(mut f) = f {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = writeln!(f, "{t} {line}");
    }
}

/// Quiet this long after a change before the mouse's memory is written
/// (clicking through DPI levels writes it once).
const ONBOARD_SETTLE: Duration = Duration::from_secs(3);

enum Cmd {
    Want(Want),
    /// Show a profile on the keyboard light: n breaths, or (`wave`) n
    /// passes of a band of light over the keys.
    Blink(usize, bool),
    Rescan,
    /// Send the keyboard light again even if it looks set: the board's own
    /// keys (Fn+\) change it without telling the PC.
    Relight,
    /// aobs quits: put the mice back (`Worker::stop`), then say so.
    Stop(Sender<()>),
}

pub struct Devices {
    tx: Sender<Cmd>,
    list: Arc<Mutex<Vec<Device>>>,
}

impl Devices {
    /// Starts the device thread; `changed` runs (on that thread) whenever
    /// the list changes.
    pub fn start(changed: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let list = Arc::new(Mutex::new(Vec::new()));
        let shared = list.clone();
        let _ = std::thread::Builder::new().name("aobs-devices".into()).spawn(move || {
            let mut w = Worker::default();
            let mut next_scan = Instant::now();
            loop {
                // While a profile is shown on the light only its steps are
                // timed: the slow work (scan, writing memory) waits, so
                // neither holds up a step nor the next change.
                let until = match w.indicate_at {
                    Some(t) => t,
                    None => w.onboard_due.map_or(next_scan, |t| t.min(next_scan)),
                };
                let wait = until.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(Cmd::Want(want)) => {
                        if want.onboard != w.want.onboard {
                            w.onboard_due = Some(Instant::now() + ONBOARD_SETTLE);
                        }
                        w.want = want;
                        w.apply();
                    }
                    Ok(Cmd::Blink(n, wave)) => w.blink(n, wave),
                    Ok(Cmd::Rescan) => next_scan = Instant::now(),
                    Ok(Cmd::Relight) => {
                        w.aula_sent = None;
                        w.apply_light();
                    }
                    Ok(Cmd::Stop(done)) => {
                        w.stop();
                        let _ = done.send(());
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) if w.indicate_at.is_some() => w.step_indicate(),
                    Err(RecvTimeoutError::Timeout) if w.onboard_due.is_some_and(|t| Instant::now() >= t) => {
                        w.onboard_due = None;
                        w.store_onboard();
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        w.scan();
                        w.apply();
                        next_scan = Instant::now() + Duration::from_secs(3);
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                let now = w.snapshot();
                let mut l = shared.lock().unwrap();
                if *l != now {
                    *l = now;
                    drop(l);
                    changed();
                }
            }
        });
        Self { tx, list }
    }

    pub fn list(&self) -> Vec<Device> {
        self.list.lock().map(|l| l.clone()).unwrap_or_default()
    }

    pub fn want(&self, w: Want) {
        let _ = self.tx.send(Cmd::Want(w));
    }

    /// Show profile number `n` the way `style` says (config `indicate`).
    pub fn blink(&self, n: usize, style: &str) {
        if style == "none" {
            return;
        }
        let _ = self.tx.send(Cmd::Blink(n, style == "wave"));
    }

    /// Before quitting: mice back on their saved profiles (a few seconds at
    /// most, then it goes on without).
    pub fn stop(&self) {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Cmd::Stop(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(4));
        }
    }

    #[allow(dead_code)]
    /// Put the wanted light on the keyboard again (see `Cmd::Relight`).
    pub fn relight(&self) {
        let _ = self.tx.send(Cmd::Relight);
    }

    pub fn rescan(&self) {
        let _ = self.tx.send(Cmd::Rescan);
    }
}

/// Debug (`--list-devices`): one scan, right here.
/// The onboard memory of every Logitech device, as text (reads only).
pub fn onboard_dump() -> String {
    let mut w = Worker::default();
    w.scan();
    let mut out = String::new();
    for lc in w.logi.values() {
        for slot in lc.slots.values() {
            out += &format!("== {} (idx {})\n", slot.dev.name, slot.idx);
            let Some(info) = lc.ch.onboard_info(slot) else {
                out += "no onboard memory\n";
                continue;
            };
            out += &format!("{info:?}\n");
            let size = info.sector_size;
            let mut sectors: Vec<u16> = (0..info.sectors.max(1) as u16).collect();
            // ROM copies of the factory profiles.
            sectors.extend((0..info.profiles as u16).map(|i| 0x0100 + i));
            for sec in sectors {
                match lc.ch.onboard_read(slot, sec, size) {
                    Some(b) => {
                        let n = b.len();
                        let crc_ok = n > 2 && logi::crc16(&b[..n - 2]) == u16::from_be_bytes([b[n - 2], b[n - 1]]);
                        out += &format!("-- sector {sec:#06x} crc {}\n", if crc_ok { "ok" } else { "bad" });
                        for (i, c) in b.chunks(16).enumerate() {
                            let hex: Vec<String> = c.iter().map(|x| format!("{x:02x}")).collect();
                            out += &format!("{:04x}: {}\n", i * 16, hex.join(" "));
                        }
                    }
                    None => out += &format!("-- sector {sec:#06x}: no answer\n"),
                }
            }
        }
    }
    out
}

/// Learn what the first bytes of a format-7 onboard profile mean: run it
/// as it is, then with marked values, and read what the mouse does. Puts
/// everything back after. Writes to the mouse.
pub fn onboard_probe(slow_dpi: u16, hold_ms: u64) -> String {
    let mut w = Worker::default();
    w.scan();
    let mut out = String::new();
    let wait = || std::thread::sleep(Duration::from_millis(400));
    for lc in w.logi.values() {
        for slot in lc.slots.values() {
            let ch = &lc.ch;
            let Some(info) = ch.onboard_info(slot) else { continue };
            out += &format!("== {} {info:?}\n", slot.dev.name);
            let Some(orig) = ch.onboard_read(slot, 1, info.sector_size) else {
                out += "sector 1: no answer\n";
                continue;
            };
            let _ = std::fs::write(std::env::temp_dir().join("aobs-onboard-sector1.bin"), &orig);
            let mut s = slot.clone();
            let look = |s: &mut logi::Slot, what: &str, out: &mut String| {
                s.dev.dpi = None;
                s.dev.rate = None;
                ch.read_settings(s);
                let idx = ch.onboard_dpi_index(s);
                let cur = ch.onboard_info(s).map(|i| (i.mode, i.current));
                *out += &format!("{what}: dpi {:?} rate {:?} dpi index {idx:?} mode/profile {cur:?}\n", s.dev.dpi.map(|d| d.now), s.dev.rate);
            };
            look(&mut s, "host mode, before", &mut out);
            let before = (s.dev.dpi.map(|d| d.now), s.dev.rate);
            out += &format!("onboard mode: {}\n", ch.set_onboard_mode(&s, 1));
            out += &format!("profile 1: {}\n", ch.set_onboard_profile(&s, 1));
            wait();
            look(&mut s, "onboard, as saved", &mut out);
            // Marked: byte 0 = 1 (250 Hz if it's a 0x8061 index, 1000 Hz if
            // it's ms), byte 1 = 1, byte 2 = 2, byte 3 = 3; levels 900..1700.
            let mut t = orig.clone();
            t[0] = 1;
            t[1] = 1;
            t[2] = 2;
            t[3] = 3;
            for (i, dpi) in [slow_dpi, 1100, 1300, 1500, 1700].iter().enumerate() {
                let o = 4 + i * 5;
                t[o..o + 2].copy_from_slice(&dpi.to_le_bytes());
                t[o + 2..o + 4].copy_from_slice(&dpi.to_le_bytes());
            }
            out += &format!("write marked: {}\n", ch.onboard_write(&s, 1, &t));
            out += &format!("profile 1 again: {}\n", ch.set_onboard_profile(&s, 1));
            wait();
            look(&mut s, "onboard, marked", &mut out);
            // Long enough to feel it in the hand.
            std::thread::sleep(Duration::from_millis(hold_ms));
            look(&mut s, "onboard, marked, later", &mut out);
            if let Some(back) = ch.onboard_read(&s, 1, info.sector_size) {
                out += &format!("read back = written: {}\n", back == {
                    let mut x = t.clone();
                    let n = x.len();
                    let crc = logi::crc16(&x[..n - 2]);
                    x[n - 2..].copy_from_slice(&crc.to_be_bytes());
                    x
                });
            }
            // Back as it was.
            out += &format!("restore: {}\n", ch.onboard_write(&s, 1, &orig));
            let _ = ch.set_onboard_profile(&s, 1);
            out += &format!("host mode: {}\n", ch.set_onboard_mode(&s, info.mode.max(1)));
            if let Some(d) = before.0 {
                ch.set_dpi(&mut s, d);
            }
            if let Some(r) = before.1 {
                ch.set_rate(&mut s, r);
            }
            wait();
            look(&mut s, "after restore", &mut out);
            out += &format!("sector 1 restored: {}\n", ch.onboard_read(&s, 1, info.sector_size).as_deref() == Some(&orig[..]));
        }
    }
    out
}

/// Make each mouse load its saved profile again, as when it's switched
/// on, and say what it runs then (no software setting it).
pub fn onboard_reload() -> String {
    let mut w = Worker::default();
    w.scan();
    let mut out = String::new();
    for lc in w.logi.values() {
        for slot in lc.slots.values() {
            let Some(info) = lc.ch.onboard_info(slot) else { continue };
            let n = if info.current > 0 { info.current } else { 1 };
            let ok = lc.ch.set_onboard_mode(slot, 1) && lc.ch.set_onboard_profile(slot, n);
            std::thread::sleep(Duration::from_millis(400));
            let mut s = slot.clone();
            s.dev.dpi = None;
            s.dev.rate = None;
            lc.ch.read_settings(&mut s);
            out += &format!("{}: reload profile {n}: {ok}; runs dpi {:?} rate {:?}\n", s.dev.name, s.dev.dpi.map(|d| d.now), s.dev.rate);
        }
    }
    out
}

pub fn debug_list() -> Vec<Device> {
    let mut w = Worker::default();
    w.scan();
    w.snapshot()
}

struct LogiChannel {
    ch: logi::Channel,
    pid: u16,
    slots: HashMap<u8, logi::Slot>,
    /// When to look again at an empty or silent slot.
    retry: HashMap<u8, Instant>,
    next_battery: Instant,
}

#[derive(Default)]
struct Worker {
    want: Want,
    aula: Option<(String, aula::Board)>,
    /// The light last sent to the keyboard (to put back after a blink).
    aula_sent: Option<(u8, u8, u8)>,
    logi: HashMap<String, LogiChannel>,
    /// Headsets that only show up (no settings over their dongle).
    plain: Vec<Device>,
    /// What was set on each device since it showed up: (dpi, rate).
    applied: HashMap<String, (Option<u16>, Option<u16>)>,
    /// What each mouse's memory holds (written or found there).
    stored: HashMap<String, Onboard>,
    /// When to write the mouse's memory (after `ONBOARD_SETTLE`).
    onboard_due: Option<Instant>,
    /// Mice aobs put into host mode so a change shows at once (running a
    /// saved profile they ignore it), with the profile each ran.
    hosted: HashMap<String, u8>,
    /// A profile being shown on the keyboard light: the changes left, and
    /// when the next is due.
    indicating: std::collections::VecDeque<((u8, u8, u8), f32)>,
    indicate_at: Option<Instant>,
}

/// Logitech headsets whose dongle exposes nothing we can talk to.
const PLAIN: [(u16, u16, &str, Kind); 1] = [(0x046D, 0x0ACB, "Logitech G435", Kind::Headset)];

impl Worker {
    fn scan(&mut self) {
        let all = hid::list(&["vid_1a2c", "vid_046d"]);
        // AULA F75.
        match aula::find(&all) {
            Some(info) if self.aula.as_ref().is_none_or(|(p, _)| *p != info.path) => {
                self.aula = aula::Board::open(info).map(|b| (info.path.clone(), b));
                self.aula_sent = None;
            }
            None if self.aula.is_some() => {
                self.aula = None;
                self.aula_sent = None;
            }
            _ => {}
        }
        // Logitech HID++ channels.
        let found = logi::find(&all);
        self.logi.retain(|p, _| found.iter().any(|i| i.path == *p));
        for info in found {
            if !self.logi.contains_key(&info.path) {
                if let Some(ch) = logi::Channel::open(info) {
                    self.logi.insert(
                        info.path.clone(),
                        LogiChannel { ch, pid: info.pid, slots: HashMap::new(), retry: HashMap::new(), next_battery: Instant::now() },
                    );
                }
            }
        }
        let now = Instant::now();
        // Empty receiver slots don't answer at all: each one waits out its
        // ping, so one per scan, and a short one (a device there answers
        // in a few ms).
        let mut empty_probed = false;
        for lc in self.logi.values_mut() {
            for idx in lc.ch.indices() {
                let known_online = lc.slots.get(&idx).is_some_and(|s| s.dev.online);
                if known_online || lc.retry.get(&idx).is_some_and(|t| now < *t) {
                    continue;
                }
                let seen = lc.slots.contains_key(&idx);
                if !seen && empty_probed {
                    continue;
                }
                empty_probed |= !seen;
                // The device that was here coming back half-read (signal
                // just back): not a new nameless one, the same one asleep.
                let probed = lc.ch.probe(idx, lc.pid, if seen { 350 } else { 150 }).filter(|s| {
                    lc.slots.get(&idx).is_none_or(|old| old.dev.id == s.dev.id || !logi::is_bare_name(&s.dev.name))
                });
                match probed {
                    Some(s) => {
                        self.applied.remove(&s.dev.id);
                        // Back (replugged, woke up): look at its memory again.
                        if self.stored.remove(&s.dev.id).is_some() || self.want.onboard.contains_key(&s.dev.id) {
                            self.onboard_due.get_or_insert(now + ONBOARD_SETTLE);
                        }
                        lc.slots.insert(idx, s);
                    }
                    None => {
                        // Asleep or an empty slot: look again in a while.
                        lc.retry.insert(idx, now + Duration::from_secs(if lc.slots.contains_key(&idx) { 8 } else { 20 }));
                    }
                }
            }
            if now >= lc.next_battery {
                lc.next_battery = now + Duration::from_secs(60);
                for s in lc.slots.values_mut().filter(|s| s.dev.online) {
                    // One lost answer isn't a lost device: ask once more.
                    if !lc.ch.refresh(s) && !lc.ch.refresh(s) {
                        s.dev.online = false;
                        lc.retry.insert(s.idx, now + Duration::from_secs(8));
                    }
                }
            }
        }
        self.plain = PLAIN
            .iter()
            .filter(|(v, p, ..)| all.iter().any(|i| i.vid == *v && i.pid == *p))
            .map(|(_, p, name, kind)| Device {
                id: format!("plain:{p:04x}"),
                name: name.to_string(),
                kind: *kind,
                online: true,
                plain: true,
                ..Default::default()
            })
            .collect();
        self.plain.dedup_by(|a, b| a.name == b.name);
    }

    /// The keyboard light as wanted (left to a profile being shown).
    fn apply_light(&mut self) {
        if self.indicate_at.is_some() {
            return;
        }
        if let (Some((_, b)), Some(l)) = (&self.aula, self.want.light) {
            if self.aula_sent != Some(l) && b.set_mode(l.0, l.1, l.2) {
                self.aula_sent = Some(l);
            }
        }
    }

    fn apply(&mut self) {
        self.apply_light();
        for lc in self.logi.values_mut() {
            for s in lc.slots.values_mut().filter(|s| s.dev.online) {
                let id = s.dev.id.clone();
                let done = self.applied.entry(id.clone()).or_default();
                let dpi = self.want.dpi.get(&id).copied().filter(|&d| done.0 != Some(d));
                let hz = self.want.rate.get(&id).copied().filter(|&h| done.1 != Some(h) && s.dev.rates.contains(&h));
                // Running its saved profile, the mouse ignores both: host
                // mode until its memory has them (`unhost`). Looked at again
                // after it comes back (it may have reset).
                let fresh = *done == (None, None);
                if (dpi.is_some() || hz.is_some()) && s.dev.onboard && self.want.onboard.contains_key(&id) && (fresh || !self.hosted.contains_key(&id)) {
                    if let Some(info) = lc.ch.onboard_info(s).filter(|i| i.mode == 1) {
                        if lc.ch.set_onboard_mode(s, 2) {
                            let n = self.hosted.get(&id).copied().unwrap_or(info.current.max(1));
                            self.hosted.insert(id.clone(), n);
                            if self.stored.get(&id) != self.want.onboard.get(&id) {
                                self.onboard_due.get_or_insert(Instant::now() + ONBOARD_SETTLE);
                            }
                        }
                    }
                }
                if let Some(dpi) = dpi {
                    if lc.ch.set_dpi(s, dpi) {
                        done.0 = Some(dpi);
                    }
                }
                if let Some(hz) = hz {
                    if lc.ch.set_rate(s, hz) {
                        done.1 = Some(hz);
                    }
                }
            }
        }
        self.unhost(false);
    }

    /// Mice in host mode (`hosted`) back to their saved profile once it
    /// holds what they run (it starts at the same DPI, so nothing shows);
    /// `all`: every one, as it is (aobs quits).
    fn unhost(&mut self, all: bool) {
        if self.hosted.is_empty() {
            return;
        }
        let mut back = Vec::new();
        for lc in self.logi.values() {
            for s in lc.slots.values().filter(|s| s.dev.online) {
                let id = &s.dev.id;
                let Some(&n) = self.hosted.get(id) else { continue };
                if !all {
                    // Not written yet, or turned off (then host mode keeps it right).
                    let Some(o) = self.want.onboard.get(id) else { continue };
                    if self.stored.get(id) != Some(o) {
                        continue;
                    }
                    // DPI shift held: it runs another DPI than the saved one.
                    if self.want.dpi.get(id).is_some_and(|&d| d != o.dpi) || self.want.rate.get(id).is_some_and(|&h| Some(h) != o.rate) {
                        continue;
                    }
                }
                if lc.ch.set_onboard_mode(s, 1) && lc.ch.set_onboard_profile(s, n) {
                    back.push(id.clone());
                }
            }
        }
        for id in back {
            self.hosted.remove(&id);
        }
    }

    /// aobs quits: what's still to write goes now, every mouse back to its
    /// saved profile.
    fn stop(&mut self) {
        // A profile being shown: straight to the light it ends on.
        if self.indicate_at.take().is_some() {
            self.indicating.clear();
            self.aula_sent = None;
            self.apply_light();
        }
        if self.onboard_due.take().is_some() {
            self.store_onboard();
        }
        self.unhost(true);
    }

    /// Write what `want.onboard` says into each mouse's own memory (only
    /// what differs).
    fn store_onboard(&mut self) {
        for lc in self.logi.values() {
            for s in lc.slots.values().filter(|s| s.dev.online && s.dev.onboard) {
                let Some(o) = self.want.onboard.get(&s.dev.id) else { continue };
                if self.stored.get(&s.dev.id) == Some(o) {
                    continue;
                }
                let r = lc.ch.store_profile(s, self.hosted.get(&s.dev.id).copied(), o.dpi, &o.levels, o.rate);
                onboard_log(&format!("{}: {o:?} -> {}", s.dev.id, match r {
                    Ok(true) => "written",
                    Ok(false) => "already there",
                    Err(()) => "failed",
                }));
                match r {
                    Ok(_) => {
                        self.stored.insert(s.dev.id.clone(), o.clone());
                    }
                    // Asleep, or not as expected: try once more later.
                    Err(()) => {
                        self.onboard_due.get_or_insert(Instant::now() + Duration::from_secs(30));
                    }
                }
            }
        }
        self.unhost(false);
    }

    /// Start showing profile `n` on the keyboard light (`step_indicate`
    /// plays it).
    fn blink(&mut self, n: usize, wave: bool) {
        if self.aula.is_none() {
            return;
        }
        let back = self.want.light.or(self.aula_sent).unwrap_or((aula::DEFAULT_MODE, 4, 3));
        self.indicating = aula::indicate_steps(n, wave, back).into();
        self.indicate_at = Some(Instant::now());
        self.step_indicate();
    }

    /// The light changes of `indicating` that are due.
    fn step_indicate(&mut self) {
        while self.indicate_at.is_some_and(|t| Instant::now() >= t) {
            let (Some((_, b)), Some((m, hold))) = (&self.aula, self.indicating.pop_front()) else {
                self.indicating.clear();
                self.indicate_at = None;
                break;
            };
            if b.set_mode(m.0, m.1, m.2) {
                self.aula_sent = Some(m);
            }
            self.indicate_at = (!self.indicating.is_empty()).then(|| Instant::now() + Duration::from_secs_f32(hold.max(0.0)));
        }
        if self.indicate_at.is_none() {
            // A light chosen meanwhile.
            self.apply_light();
        }
    }

    fn snapshot(&self) -> Vec<Device> {
        let mut v = Vec::new();
        if self.aula.is_some() {
            v.push(Device {
                id: AULA_ID.into(),
                name: "AULA F75".into(),
                kind: Kind::Keyboard,
                online: true,
                light: true,
                ..Default::default()
            });
        }
        let mut logi: Vec<&logi::Slot> = self.logi.values().flat_map(|c| c.slots.values()).collect();
        logi.sort_by_key(|s| s.dev.name.clone());
        v.extend(logi.into_iter().map(|s| s.dev.clone()));
        v.extend(self.plain.iter().cloned());
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, HashSet};

    fn mouse(pct: u8, charging: bool, online: bool) -> Vec<Device> {
        vec![Device { id: "m".into(), kind: Kind::Mouse, online, battery: Some(Battery { pct, charging }), ..Default::default() }]
    }

    #[test]
    fn low_battery_told_once_until_charged() {
        let at: BTreeMap<String, u8> = [("m".to_string(), 20)].into();
        let mut told = HashSet::new();
        assert!(newly_low(&mouse(25, false, true), &at, &mut told).is_empty());
        assert_eq!(newly_low(&mouse(20, false, true), &at, &mut told).len(), 1);
        // Lower still, or out of touch and back: told already.
        assert!(newly_low(&mouse(18, false, true), &at, &mut told).is_empty());
        assert!(newly_low(&mouse(18, false, false), &at, &mut told).is_empty());
        assert!(newly_low(&mouse(17, false, true), &at, &mut told).is_empty());
        // A wobble over the level isn't a charge.
        assert!(newly_low(&mouse(21, false, true), &at, &mut told).is_empty());
        assert!(newly_low(&mouse(20, false, true), &at, &mut told).is_empty());
        // Charged: told again next time.
        assert!(newly_low(&mouse(30, true, true), &at, &mut told).is_empty());
        assert_eq!(newly_low(&mouse(19, false, true), &at, &mut told).len(), 1);
        // No notice set: nothing.
        let mut told = HashSet::new();
        assert!(newly_low(&mouse(5, false, true), &BTreeMap::new(), &mut told).is_empty());
    }
}
