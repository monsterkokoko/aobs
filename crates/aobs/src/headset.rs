//! Gestures on the Logitech G435's buttons.
//!
//! Over its Lightspeed dongle the headset tells the computer only about its
//! volume buttons (consumer-control Volume Up / Down; the power button never
//! leaves the headset). aobs reads the dongle's HID reports itself, so it
//! knows a press came from the headset and not a keyboard, and turns a short
//! run of presses ("up, down", "down, down") into a gesture: a remap whose
//! `from` is `encode(presses)`, so it has an action like any key.
//!
//! Windows changes the volume on every press anyway, so when a gesture fires
//! its presses are taken back: as many opposite volume steps. To a low-level
//! hook the headset's Volume keys look just like a keyboard knob's;
//! `volume_key` tells the key hook which ones were the headset's, so a knob
//! set to tracks doesn't take them too.
//!
//! Recording (`set_recording`) hands the next gesture to the settings
//! instead and logs every report the dongle sends to `headset.log`.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::devices::hid;
use crate::i18n::tr;

/// `Remap::from` of a headset gesture: this, the number of presses at bit
/// 20, then a press (`Btn`) per 3 bits from bit 0.
pub const BASE: u32 = 0x0100_0000;
/// Longest gesture.
pub const MAX: usize = 6;
/// A pause this long after the last press ends the gesture.
const GAP: Duration = Duration::from_millis(450);
/// Held this long, a button changes the volume on and on: no gesture.
const HOLD: Duration = Duration::from_millis(500);

/// Logitech G435 Lightspeed dongle.
const VID: u16 = 0x046D;
const PID: u16 = 0x0ACB;

/// A button, as it's packed into a gesture code.
const UP: u8 = 1;
const DOWN: u8 = 2;
const MIC: u8 = 3;
const PLAY: u8 = 4;
const MUTE: u8 = 5;
const NEXT: u8 = 6;
const PREV: u8 = 7;

pub fn is_gesture(code: u32) -> bool {
    code & 0xFF00_0000 == BASE
}

pub fn encode(btns: &[u8]) -> u32 {
    let n = btns.len().min(MAX);
    let mut c = BASE | ((n as u32) << 20);
    for (i, b) in btns.iter().take(n).enumerate() {
        c |= (*b as u32 & 7) << (3 * i);
    }
    c
}

pub fn decode(code: u32) -> Vec<u8> {
    let n = ((code >> 20) & 7) as usize;
    (0..n.min(MAX)).map(|i| ((code >> (3 * i)) & 7) as u8).collect()
}

fn btn_name(b: u8) -> &'static str {
    match b {
        UP => "Громче",
        DOWN => "Тише",
        MIC => "Микрофон",
        PLAY => "Пауза",
        MUTE => "Без звука",
        NEXT => "Вперёд",
        PREV => "Назад",
        _ => "?",
    }
}

/// "Громче · Тише", "Тише ×2".
pub fn name_of(btns: &[u8]) -> String {
    if btns.len() > 1 && btns.iter().all(|b| *b == btns[0]) {
        return format!("{} ×{}", tr(btn_name(btns[0])), btns.len());
    }
    btns.iter().map(|b| tr(btn_name(*b))).collect::<Vec<_>>().join(" · ")
}

pub fn name(code: u32) -> String {
    name_of(&decode(code))
}

/// The settings are recording a gesture.
static RECORDING: AtomicBool = AtomicBool::new(false);
/// What was recorded (gesture code), for the settings to take.
static RECORDED: Mutex<Option<u32>> = Mutex::new(None);
/// Presses of the gesture going on now (for the settings to show).
static LIVE: Mutex<Vec<u8>> = Mutex::new(Vec::new());
/// `--headset-log`: print every report.
static STDOUT: AtomicBool = AtomicBool::new(false);
/// The headset's Volume Up / Down: held now, and when last seen held.
static VOL_HELD: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
static VOL_SEEN: Mutex<[Option<Instant>; 2]> = Mutex::new([None, None]);
/// Consumer-control streams of the dongle being read now.
static READING: AtomicU32 = AtomicU32::new(0);
/// A press, then its key reaching the hook, can be this far apart.
const VOL_WINDOW: Duration = Duration::from_millis(150);

/// The dongle is being read: a Volume key may be the headset's.
pub fn listening() -> bool {
    READING.load(Ordering::Relaxed) > 0
}

/// Is a Volume Up (`up`) / Down key now the headset's own?
pub fn volume_key(up: bool) -> bool {
    let i = if up { 0 } else { 1 };
    VOL_HELD[i].load(Ordering::Relaxed)
        || VOL_SEEN.lock().ok().and_then(|s| s[i]).is_some_and(|t| t.elapsed() < VOL_WINDOW)
}

/// Note the volume buttons from a consumer-control report, right as it's read.
fn note_volume(data: &[u8]) {
    let body = data.get(1..).unwrap_or(&[]);
    let now = Instant::now();
    for (i, usage) in [0xE9u16, 0xEA].into_iter().enumerate() {
        let on = body.chunks_exact(2).any(|c| u16::from_le_bytes([c[0], c[1]]) == usage);
        let was = VOL_HELD[i].swap(on, Ordering::Relaxed);
        if on || was {
            if let Ok(mut s) = VOL_SEEN.lock() {
                s[i] = Some(now);
            }
        }
    }
}

pub fn set_recording(on: bool) {
    RECORDING.store(on, Ordering::Relaxed);
    if let Ok(mut l) = LIVE.lock() {
        l.clear();
    }
    if on {
        if let Ok(mut r) = RECORDED.lock() {
            *r = None;
        }
        log_line("---- запись"); // no-i18n
    }
}

/// The recorded gesture, once (None until it's done).
pub fn take_recorded() -> Option<u32> {
    RECORDED.lock().ok()?.take()
}

/// Presses so far of the gesture being made.
pub fn live() -> Vec<u8> {
    LIVE.lock().map(|l| l.clone()).unwrap_or_default()
}

pub fn log_path() -> std::path::PathBuf {
    crate::config::path().with_file_name("headset.log")
}

fn log_line(s: &str) {
    if STDOUT.load(Ordering::Relaxed) {
        println!("{s}");
    }
    if RECORDING.load(Ordering::Relaxed) {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path()) {
            let _ = writeln!(f, "{s}");
        }
    }
}

enum Msg {
    Report { page: u16, data: Vec<u8> },
    Gone(String),
}

/// Starts the listener (for the app's lifetime): it waits for the dongle,
/// reads it and acts on gestures.
pub fn start() {
    let _ = std::thread::Builder::new().name("aobs-headset".into()).spawn(run);
}

/// Debug (`--headset-log`): print what the dongle sends, forever.
pub fn debug_log() {
    STDOUT.store(true, Ordering::Relaxed);
    let all = hid::list(&["vid_046d&pid_0acb"]);
    if all.is_empty() {
        println!("G435 dongle not found");
    }
    for i in &all {
        let ok = hid::Stream::open_read(&i.path).is_some();
        println!("page {:04X}:{:04X} in {} feat {} open {ok}  {}", i.usage_page, i.usage, i.input_len, i.feature_len, i.path);
    }
    println!("press the headset's buttons (Ctrl+C to stop)");
    run();
}

fn run() {
    let (tx, rx) = mpsc::channel();
    let mut open: HashSet<String> = HashSet::new();
    let mut brain = Brain::default();
    let mut next_scan = Instant::now();
    let t0 = Instant::now();
    loop {
        let now = Instant::now();
        if now >= next_scan {
            next_scan = now + Duration::from_secs(if open.is_empty() { 3 } else { 10 });
            for info in hid::list(&["vid_046d&pid_0acb"]) {
                if info.vid != VID || info.pid != PID || info.input_len == 0 || open.contains(&info.path) {
                    continue;
                }
                open.insert(info.path.clone());
                let tx = tx.clone();
                let _ = std::thread::Builder::new().name("aobs-headset-rd".into()).spawn(move || reader(info, tx));
            }
        }
        let wait = brain.deadline().map_or(next_scan, |d| d.min(next_scan)).saturating_duration_since(Instant::now());
        match rx.recv_timeout(wait) {
            Ok(Msg::Report { page, data }) => {
                let hex: Vec<String> = data.iter().map(|b| format!("{b:02X}")).collect();
                log_line(&format!("{:>8} ms  {page:04X}  {}", t0.elapsed().as_millis(), hex.join(" ")));
                brain.report(page, &data);
            }
            Ok(Msg::Gone(p)) => {
                open.remove(&p);
                next_scan = next_scan.min(Instant::now() + Duration::from_secs(1));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        brain.tick(Instant::now());
    }
}

fn reader(info: hid::Info, tx: Sender<Msg>) {
    let Some(s) = hid::Stream::open_read(&info.path) else {
        // Owned by Windows (or gone): don't retry it every scan.
        std::thread::sleep(Duration::from_secs(60));
        let _ = tx.send(Msg::Gone(info.path));
        return;
    };
    let consumer = info.usage_page == 0x0C;
    if consumer {
        READING.fetch_add(1, Ordering::Relaxed);
    }
    let mut buf = vec![0u8; (info.input_len as usize).max(8)];
    let gone = loop {
        match s.read_or_gone(&mut buf, 5000) {
            hid::Got::Data(n) => {
                if consumer {
                    note_volume(&buf[..n]);
                }
                if tx.send(Msg::Report { page: info.usage_page, data: buf[..n].to_vec() }).is_err() {
                    break false;
                }
            }
            hid::Got::Quiet => {}
            hid::Got::Gone => break true,
        }
    };
    if consumer {
        READING.fetch_sub(1, Ordering::Relaxed);
        for h in &VOL_HELD {
            h.store(false, Ordering::Relaxed);
        }
    }
    if gone {
        let _ = tx.send(Msg::Gone(info.path));
    }
}

/// Usage → button.
fn consumer_btn(u: u16) -> Option<u8> {
    Some(match u {
        0xE9 => UP,
        0xEA => DOWN,
        0xCD => PLAY,
        0xE2 => MUTE,
        0xB5 => NEXT,
        0xB6 => PREV,
        _ => return None,
    })
}

fn phone_btn(u: u16) -> Option<u8> {
    (u == 0x2F).then_some(MIC)
}

/// Turns presses into gestures.
#[derive(Default)]
struct Brain {
    /// Usages held now, per usage page.
    held_usages: HashMap<u16, Vec<u16>>,
    presses: Vec<u8>,
    /// Button → when it went down.
    held: HashMap<u8, Instant>,
    last: Option<Instant>,
    /// Held too long or too many presses: this run is no gesture.
    spoiled: bool,
}

impl Brain {
    fn report(&mut self, page: u16, data: &[u8]) {
        // First byte: report ID. Consumer control sends 16-bit usages,
        // telephony 8-bit ones; 0 = nothing.
        let body = data.get(1..).unwrap_or(&[]);
        let (usages, map): (Vec<u16>, fn(u16) -> Option<u8>) = match page {
            0x0C => (body.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).filter(|&u| u != 0).collect(), consumer_btn),
            0x0B => (body.iter().map(|&b| b as u16).filter(|&u| u != 0).collect(), phone_btn),
            _ => return,
        };
        let before = self.held_usages.insert(page, usages.clone()).unwrap_or_default();
        let now = Instant::now();
        for u in usages.iter().filter(|u| !before.contains(u)) {
            if let Some(b) = map(*u) {
                self.press(b, now);
            }
        }
        for u in before.iter().filter(|u| !usages.contains(u)) {
            if let Some(b) = map(*u) {
                self.release(b, now);
            }
        }
    }

    fn press(&mut self, b: u8, now: Instant) {
        self.presses.push(b);
        self.held.insert(b, now);
        self.last = Some(now);
        if self.presses.len() > MAX {
            self.spoiled = true;
        }
        if let Ok(mut l) = LIVE.lock() {
            *l = self.presses.clone();
        }
    }

    fn release(&mut self, b: u8, now: Instant) {
        if let Some(t) = self.held.remove(&b) {
            if now - t >= HOLD {
                self.spoiled = true;
            }
        }
        self.last = Some(now);
    }

    /// When something is due: a held button turning into a hold, or the
    /// pause that ends the gesture.
    fn deadline(&self) -> Option<Instant> {
        if self.presses.is_empty() {
            return None;
        }
        if let Some(t) = self.held.values().min() {
            return (!self.spoiled).then_some(*t + HOLD);
        }
        self.last.map(|t| t + GAP)
    }

    fn tick(&mut self, now: Instant) {
        if self.presses.is_empty() {
            return;
        }
        if !self.held.is_empty() {
            if self.held.values().any(|t| now - *t >= HOLD) {
                self.spoiled = true;
            }
            return;
        }
        if self.last.is_some_and(|t| now - t < GAP) {
            return;
        }
        let presses = std::mem::take(&mut self.presses);
        let spoiled = std::mem::take(&mut self.spoiled);
        if let Ok(mut l) = LIVE.lock() {
            l.clear();
        }
        if spoiled {
            return;
        }
        finish(&presses);
    }
}

/// A gesture was made: hand it to the settings or do what it's bound to.
fn finish(presses: &[u8]) {
    let code = encode(presses);
    log_line(&format!("gesture: {}", name_of(presses)));
    if RECORDING.swap(false, Ordering::Relaxed) {
        // Recording lets every key through as is.
        undo(presses, true);
        if let Ok(mut r) = RECORDED.lock() {
            *r = Some(code);
        }
        return;
    }
    if let Some(act) = crate::mediakeys::bind_of(code) {
        undo(presses, false);
        crate::mediakeys::fire(code, act);
    }
}

/// Take back what the presses did to the sound. The headset's Volume keys
/// always reach Windows; Mute only if the knob's press isn't taken.
fn undo(presses: &[u8], all: bool) {
    use crate::mediakeys::{passes, tap_key};
    const VOL_UP: u16 = 0xAF;
    const VOL_DOWN: u16 = 0xAE;
    const VOL_MUTE: u16 = 0xAD;
    let ok = |vk: u16| all || passes(vk as u32);
    for b in presses {
        match *b {
            UP => tap_key(VOL_DOWN),
            DOWN => tap_key(VOL_UP),
            MUTE if ok(VOL_MUTE) => tap_key(VOL_MUTE),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip() {
        for g in [vec![UP, DOWN], vec![DOWN, DOWN], vec![UP, UP, DOWN, MIC, PREV, NEXT]] {
            let c = encode(&g);
            assert!(is_gesture(c));
            assert_eq!(decode(c), g);
        }
        assert!(!is_gesture(0xAF));
        assert_eq!(name_of(&[DOWN, DOWN]), "Тише ×2"); // no-i18n
        assert_eq!(name_of(&[UP, DOWN]), "Громче · Тише"); // no-i18n
    }

    fn report(b: &mut Brain, usages: &[u16]) {
        let mut d = vec![3u8];
        for i in 0..2 {
            d.extend_from_slice(&usages.get(i).copied().unwrap_or(0).to_le_bytes());
        }
        b.report(0x0C, &d);
    }

    #[test]
    fn taps_make_a_gesture_holds_dont() {
        let mut b = Brain::default();
        report(&mut b, &[0xE9]);
        report(&mut b, &[]);
        report(&mut b, &[0xEA]);
        report(&mut b, &[]);
        assert_eq!(b.presses, vec![UP, DOWN]);
        assert!(!b.spoiled && b.deadline().is_some());
        // Held: spoiled.
        let mut b = Brain::default();
        report(&mut b, &[0xEA]);
        let t = b.held[&DOWN];
        b.tick(t + HOLD);
        assert!(b.spoiled);
    }
}
