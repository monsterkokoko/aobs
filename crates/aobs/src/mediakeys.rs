//! The volume knob and remapped keys, per profile.
//!
//! Keyboards with a volume knob (AULA F75 and the like) send Volume Up /
//! Down when it turns and Mute when it's pressed; their own software can't
//! change that. A low-level keyboard hook swallows those keys and does what
//! the active profile says instead (next track, scroll, zoom, …). No long
//! press: holding the AULA's knob switches it to the backlight in the
//! keyboard itself. The same hook sends remapped keys. Windows can't tell a low-level hook which
//! keyboard a key came from, so this is for every keyboard.
//!
//! Like the cursor hook it has its own thread (every key press in the
//! system waits for the callback) and exists only while something needs it.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    GetAsyncKeyState, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY, VK_CONTROL,
    VK_LWIN, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_MENU, VK_SHIFT, VK_TAB, VK_VOLUME_DOWN,
    VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, PeekMessageW,
    PostMessageW, PostThreadMessageW,
    SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG,
    MSLLHOOKSTRUCT, PM_NOREMOVE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_QUIT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::actions::{self, Extra};
use crate::config::{DevicesCfg, Profile};

/// Marks the keys we send, so nothing mistakes them for the user's.
const INJECT_MARK: usize = 0x0A0B_3ED1;

/// What the knob does when turned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Turn {
    #[default]
    Volume,
    Tracks,
    Scroll,
    Zoom,
    Tabs,
    Undo,
    Light,
    LightMode,
}

/// What a knob press does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Press {
    #[default]
    Mute,
    Play,
    Next,
    Profile,
    None,
}

impl Turn {
    pub const ALL: [(Turn, &'static str, &'static str); 8] = [
        (Turn::Volume, "volume", "Громкость"),
        (Turn::Tracks, "tracks", "Треки"),
        (Turn::Scroll, "scroll", "Прокрутка"),
        (Turn::Zoom, "zoom", "Масштаб"),
        (Turn::Tabs, "tabs", "Вкладки"),
        (Turn::Undo, "undo", "Отменить / вернуть"),
        (Turn::Light, "light", "Яркость подсветки"),
        (Turn::LightMode, "light-mode", "Эффект подсветки"),
    ];

    pub fn from_id(s: &str) -> Turn {
        Self::ALL.iter().find(|t| t.1 == s).map_or(Turn::Volume, |t| t.0)
    }

    /// The name in the interface's language.
    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|t| t.0 == self).map_or("", |t| crate::i18n::tr(t.2))
    }
}

impl Press {
    pub const ALL: [(Press, &'static str, &'static str); 5] = [
        (Press::Mute, "mute", "Без звука"),
        (Press::Play, "play", "Пауза / play"),
        (Press::Next, "next", "Следующий трек"),
        (Press::Profile, "profile", "Следующий профиль"),
        (Press::None, "none", "Ничего"),
    ];

    pub fn from_id(s: &str) -> Press {
        Self::ALL.iter().find(|t| t.1 == s).map_or(Press::Mute, |t| t.0)
    }

    /// The name in the interface's language.
    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|t| t.0 == self).map_or("", |t| crate::i18n::tr(t.2))
    }
}

/// What a remapped key or mouse button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// Hold these keys while it's held.
    Keys { vk: u16, mods: u8 },
    /// Tap a key once (media keys).
    Tap(u16),
    Profile(u8),
    NextProfile,
    /// DPI: next level round, one level up / down, shift while held.
    DpiCycle,
    DpiUp,
    DpiDown,
    DpiShift,
    /// Keyboard light: next / previous effect, one step brighter / dimmer.
    LightMode(i8),
    Light(i8),
    /// Start a program, open a site, type text, play a macro: index into
    /// `KeyMap::extras`.
    Extra(u16),
    /// Flip one of the app's switches (a tray pin): index into
    /// `KeyMap::pins`.
    Pin(u16),
    /// Does nothing.
    Off,
}

/// Mouse buttons as virtual keys (what `Remap::from` holds for them).
pub const MOUSE_BUTTONS: [u32; 4] = [0x02, 0x04, 0x05, 0x06];

/// `Remap::from` of a key / button held with Ctrl, Shift, Alt, Win:
/// this mark, the modifiers (`key_name`'s bits) << 16, the key.
pub const COMBO: u32 = 0x0200_0000;
/// `Remap::from` of a press on the AULA knob.
pub const KNOB_PRESS: u32 = 0x0300_0000;

/// The `Remap::from` for `vk` held with `mods` (plain `vk` without).
pub fn combo_code(vk: u32, mods: u8) -> u32 {
    if mods == 0 {
        vk
    } else {
        COMBO | ((mods as u32 & 0xF) << 16) | (vk & 0xFFFF)
    }
}

/// A `Remap::from` back into the key and its modifiers.
pub fn split_code(code: u32) -> (u32, u8) {
    if code & 0xFF00_0000 == COMBO {
        (code & 0xFFFF, ((code >> 16) & 0xF) as u8)
    } else {
        (code, 0)
    }
}

/// Is `code` a mouse button (alone or with modifiers)?
pub fn is_mouse(code: u32) -> bool {
    MOUSE_BUTTONS.contains(&split_code(code).0)
}

/// A remap as the hook runs it (`None`: unknown or a missing profile).
pub fn act_of(r: &crate::config::Remap, cfg: &DevicesCfg) -> Option<Act> {
    let a = r.act.as_str();
    Some(match a {
        "" if r.to != 0 => Act::Keys { vk: r.to as u16, mods: r.mods },
        "" => return None,
        "off" => Act::Off,
        "profile:next" => Act::NextProfile,
        "dpi:cycle" => Act::DpiCycle,
        "dpi:up" => Act::DpiUp,
        "dpi:down" => Act::DpiDown,
        "dpi:shift" => Act::DpiShift,
        "light:next" => Act::LightMode(1),
        "light:prev" => Act::LightMode(-1),
        "light:up" => Act::Light(1),
        "light:down" => Act::Light(-1),
        _ => {
            if let Some(vk) = a.strip_prefix("tap:") {
                Act::Tap(vk.parse().ok()?)
            } else if a.starts_with(PIN_PRE) {
                // Indexed by `KeyMap::of`.
                return None;
            } else if let Some(name) = a.strip_prefix("profile:") {
                Act::Profile(cfg.profiles.iter().position(|p| p.name == name)? as u8)
            } else {
                return None;
            }
        }
    })
}

/// The active profile's keys, as the hook needs them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyMap {
    pub turn: Turn,
    pub press: Press,
    /// Knob steps in quick succession that switch one track (`Turn::Tracks`).
    pub ticks: u8,
    /// (key or mouse button, what it does)
    pub binds: Vec<(u32, Act)>,
    pub extras: Vec<Arc<Extra>>,
    /// Pin ids the binds switch (`Act::Pin`).
    pub pins: Vec<String>,
}

/// `Remap::act` of a bind that flips a switch: "pin:<Pin::id>".
pub const PIN_PRE: &str = "pin:";

impl KeyMap {
    pub fn of(p: &Profile, cfg: &DevicesCfg) -> Self {
        let mut extras = Vec::new();
        let mut pins: Vec<String> = Vec::new();
        let binds = p
            .remaps
            .iter()
            .filter(|r| r.from != 0)
            .filter_map(|r| {
                if let Some(e) = Extra::of(r, &cfg.macros) {
                    extras.push(Arc::new(e));
                    return Some((r.from, Act::Extra(extras.len() as u16 - 1)));
                }
                if let Some(id) = r.act.strip_prefix(PIN_PRE).filter(|id| !id.is_empty()) {
                    pins.push(id.to_string());
                    return Some((r.from, Act::Pin(pins.len() as u16 - 1)));
                }
                Some((r.from, act_of(r, cfg)?))
            })
            .collect();
        Self { turn: Turn::from_id(&p.knob_turn), press: Press::from_id(&p.knob_press), ticks: p.knob_ticks.clamp(1, MAX_TICKS), binds, extras, pins }
    }

    /// Changes nothing: no hook needed (headset gestures don't use it).
    pub fn is_plain(&self) -> bool {
        self.turn == Turn::Volume
            && self.press == Press::Mute
            && self.binds.iter().all(|b| crate::headset::is_gesture(b.0))
    }

    /// Some mouse button does something else: the mouse hook is needed.
    pub fn needs_mouse(&self) -> bool {
        self.binds.iter().any(|(f, _)| is_mouse(*f))
    }
}

/// What the hook asks the app to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyEvent {
    NextProfile,
    Profile(u8),
    /// Keyboard light one step brighter (+1) or dimmer (-1).
    Light(i8),
    /// Keyboard light: the next (+1) or previous (-1) effect.
    LightMode(i8),
    /// Mouse DPI: next level round (0), one up (+1) or down (-1).
    Dpi(i8),
    /// DPI shift held (true) or let go.
    DpiShift(bool),
    /// Flip a switch: index into the active `KeyMap::pins` (`pin_id`).
    Pin(u16),
}

static MAP: RwLock<Option<KeyMap>> = RwLock::new(None);
type Sink = Box<dyn Fn(KeyEvent) + Send + Sync>;
static SINK: OnceLock<Sink> = OnceLock::new();
/// The settings window is reading a key: let every key through as is.
pub static CAPTURE: AtomicBool = AtomicBool::new(false);
/// The settings window is reading a key or combination: the hook takes the
/// key itself (Windows never sees Win+Shift+S, Alt+Tab…) and posts it there
/// as `MSG_KEY` (wparam: the key, lparam: `key_name`'s mod bits). The hook
/// runs while this is on, even for a plain profile.
pub static KEY_CAPTURE: AtomicBool = AtomicBool::new(false);
pub const MSG_KEY: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x0A0D;
/// The key `KEY_CAPTURE` took last: its release is taken too.
static TAKEN_VK: AtomicU32 = AtomicU32::new(0);
/// While reading a key, the knob's press counts too: it's caught (not
/// muting) and left in `KNOB_TAPPED`.
pub static KNOB_CAPTURE: AtomicBool = AtomicBool::new(false);
pub static KNOB_TAPPED: AtomicBool = AtomicBool::new(false);
/// The keyboard hook is in (it tells the knob from a Mute key).
pub static HOOKED: AtomicBool = AtomicBool::new(false);
/// `AOBS_HOOK_INJECTED`: take other programs' injected keys too (testing
/// binds with automation).
pub static TAKE_INJECTED: AtomicBool = AtomicBool::new(false);

/// The knob is pressed (its auto-repeat acts once).
static PRESS_HELD: AtomicBool = AtomicBool::new(false);
/// Remapped keys / buttons held down right now (the key, its bind's code,
/// what it does), so repeats and the release do the same even if the
/// profile changes meanwhile.
static DOWN: Mutex<Vec<(u32, u32, Act)>> = Mutex::new(Vec::new());

pub fn set_map(m: KeyMap) {
    if let Ok(mut g) = MAP.write() {
        *g = Some(m);
    }
}

/// Where the hook's requests go (called on the hook thread).
pub fn set_sink(f: impl Fn(KeyEvent) + Send + Sync + 'static) {
    let _ = SINK.set(Box::new(f));
}

fn emit(e: KeyEvent) {
    if let Some(f) = SINK.get() {
        f(e);
    }
}

fn extended(vk: u16) -> bool {
    matches!(vk, 0x21..=0x28 | 0x2D | 0x2E | 0x5B..=0x5D | 0x6F | 0x90 | 0xA3 | 0xA5 | 0xAD..=0xB7)
}

fn key(vk: u16, up: bool) -> INPUT {
    let mut flags = if extended(vk) { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) };
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INJECT_MARK,
            },
        },
    }
}

fn send(inputs: &[INPUT]) {
    if !inputs.is_empty() {
        unsafe {
            SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }
}

fn tap(vk: u16) {
    send(&[key(vk, false), key(vk, true)]);
}

/// Press or let go of one key (marked as ours: the hook lets it through).
pub fn send_key(vk: u16, up: bool) {
    send(&[key(vk, up)]);
}

/// Type `text` as it is, whatever the keyboard layout.
pub fn type_text(text: &str) {
    let mut v = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            v.push(key(0x0D, false));
            v.push(key(0x0D, true));
        }
        for u in line.trim_end_matches('\r').encode_utf16() {
            for up in [false, true] {
                let flags = if up { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP } else { KEYEVENTF_UNICODE };
                v.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: u, dwFlags: flags, time: 0, dwExtraInfo: INJECT_MARK },
                    },
                });
            }
        }
    }
    send(&v);
}

/// Modifier keys of `mods` (Ctrl, Shift, Alt, Win).
fn mod_keys(mods: u8) -> Vec<u16> {
    [(1, VK_CONTROL.0), (2, VK_SHIFT.0), (4, VK_MENU.0), (8, VK_LWIN.0)].iter().filter(|(b, _)| mods & b != 0).map(|(_, k)| *k).collect()
}

fn combo(vk: u16, mods: u8) {
    let m = mod_keys(mods);
    let mut v: Vec<INPUT> = m.iter().map(|&k| key(k, false)).collect();
    v.push(key(vk, false));
    v.push(key(vk, true));
    v.extend(m.iter().rev().map(|&k| key(k, true)));
    send(&v);
}

fn wheel(delta: i32, ctrl: bool) {
    let w = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: delta as u32, dwFlags: MOUSEEVENTF_WHEEL, time: 0, dwExtraInfo: INJECT_MARK },
        },
    };
    if ctrl {
        send(&[key(VK_CONTROL.0, false), w, key(VK_CONTROL.0, true)]);
    } else {
        send(&[w]);
    }
}

fn press_action(p: Press) {
    match p {
        Press::Mute => tap(VK_VOLUME_MUTE.0),
        Press::Play => tap(VK_MEDIA_PLAY_PAUSE.0),
        Press::Next => tap(VK_MEDIA_NEXT_TRACK.0),
        Press::Profile => emit(KeyEvent::NextProfile),
        Press::None => {}
    }
}

/// Most knob steps a track switch can ask for (`Profile::knob_ticks`).
pub const MAX_TICKS: u8 = 5;

/// Knob steps toward a track switch.
#[derive(Clone, Copy, Debug)]
struct TrackRun {
    /// The last step and its direction.
    step: Instant,
    cw: bool,
    /// Steps since the run began or the track last switched.
    count: u8,
    /// When this run last switched a track.
    switch: Option<Instant>,
}

static TRACK_RUN: Mutex<Option<TrackRun>> = Mutex::new(None);
/// Steps further apart than this (or the other way) start a new run.
const TRACK_GAP: Duration = Duration::from_millis(400);
/// While the knob keeps turning, at most one switch per this long.
const TRACK_EVERY: Duration = Duration::from_millis(700);

/// Whether this step switches the track: `need` steps in quick succession
/// make one switch, and one flick is one track, not a run through the
/// whole playlist.
fn track_step(run: &mut Option<TrackRun>, now: Instant, cw: bool, need: u8) -> bool {
    let mut r = match *run {
        Some(r) if r.cw == cw && now.duration_since(r.step) < TRACK_GAP => r,
        _ => TrackRun { step: now, cw, count: 0, switch: None },
    };
    r.step = now;
    r.count = r.count.saturating_add(1);
    let go = r.count >= need.max(1) && r.switch.is_none_or(|s| now.duration_since(s) >= TRACK_EVERY);
    if go {
        r.count = 0;
        r.switch = Some(now);
    }
    *run = Some(r);
    go
}

/// One knob step (`cw`: clockwise, i.e. Volume Up).
fn turn_action(map: &KeyMap, cw: bool) {
    match map.turn {
        Turn::Volume => tap(if cw { VK_VOLUME_UP.0 } else { VK_VOLUME_DOWN.0 }),
        Turn::Tracks => {
            let go = TRACK_RUN.lock().map_or(true, |mut g| track_step(&mut g, Instant::now(), cw, map.ticks));
            if go {
                tap(if cw { VK_MEDIA_NEXT_TRACK.0 } else { VK_MEDIA_PREV_TRACK.0 })
            }
        }
        Turn::Scroll => wheel(if cw { -120 } else { 120 }, false),
        Turn::Zoom => wheel(if cw { 120 } else { -120 }, true),
        Turn::Tabs => combo(VK_TAB.0, if cw { 1 } else { 3 }),
        Turn::Undo => combo(if cw { 0x59 } else { 0x5A }, 1),
        Turn::Light => emit(KeyEvent::Light(if cw { 1 } else { -1 })),
        Turn::LightMode => emit(KeyEvent::LightMode(if cw { 1 } else { -1 })),
    }
}

/// How long a knob turn waits for the headset's report that would make it
/// the G435's Volume key instead.
const HEADSET_WAIT: Duration = Duration::from_millis(50);

/// Knob turns waiting for `HEADSET_WAIT` (a thread of their own, in order).
static LATER: Mutex<Option<mpsc::Sender<(Instant, bool)>>> = Mutex::new(None);

/// Volume Up (`up`) / Down came the knob's way with the knob not on volume.
/// The G435's volume buttons come exactly the same way: those stay volume.
fn knob_turn(up: bool) {
    if !crate::headset::listening() {
        if let Some(map) = MAP.read().ok().and_then(|g| g.clone()) {
            turn_action(&map, up);
        }
        return;
    }
    if crate::headset::volume_key(up) {
        tap(if up { VK_VOLUME_UP.0 } else { VK_VOLUME_DOWN.0 });
        return;
    }
    // The headset's report may come a moment after its key: wait for it.
    let Ok(mut g) = LATER.lock() else { return };
    let tx = g.get_or_insert_with(|| {
        let (tx, rx) = mpsc::channel::<(Instant, bool)>();
        let _ = std::thread::Builder::new().name("aobs-knob".into()).spawn(move || {
            for (t, up) in rx {
                std::thread::sleep((t + HEADSET_WAIT).saturating_duration_since(Instant::now()));
                let map = MAP.read().ok().and_then(|g| g.clone());
                match map {
                    Some(m) if m.turn != Turn::Volume && !crate::headset::volume_key(up) => turn_action(&m, up),
                    _ => tap(if up { VK_VOLUME_UP.0 } else { VK_VOLUME_DOWN.0 }),
                }
            }
        });
        tx
    });
    let _ = tx.send((Instant::now(), up));
}

unsafe extern "system" fn kb_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && KNOB_CAPTURE.load(Ordering::Relaxed) {
        // A key is being read: the knob's press is taken as itself.
        let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if k.vkCode == VK_VOLUME_MUTE.0 as u32 && (k.flags.0 & LLKHF_INJECTED.0) != 0 && k.dwExtraInfo != INJECT_MARK {
            let msg = wparam.0 as u32;
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                KNOB_TAPPED.store(true, Ordering::Relaxed);
            }
            return LRESULT(1);
        }
    }
    if code == HC_ACTION as i32 && KEY_CAPTURE.load(Ordering::Relaxed) {
        let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        if take_for_capture(k, down) {
            return LRESULT(1);
        }
    }
    if code == HC_ACTION as i32 && !CAPTURE.load(Ordering::Relaxed) {
        let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let ours = k.dwExtraInfo == INJECT_MARK;
        // Other programs' injected keys (remote desktop, macros) pass too,
        // except media keys: the AULA knob's Volume / Mute arrive injected
        // (scan 0, from Windows' consumer-control path), never as plain keys.
        let injected = (k.flags.0 & LLKHF_INJECTED.0) != 0;
        let media = (0xA6..=0xB7).contains(&k.vkCode);
        if !ours && (!injected || media || TAKE_INJECTED.load(Ordering::Relaxed)) {
            let msg = wparam.0 as u32;
            let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            // The knob comes injected with no scan code; a real Mute /
            // Volume key (laptop, another keyboard) has one: it stays itself.
            if handle(k.vkCode, down, injected) {
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

/// A key while the settings window reads a combination. True: swallowed
/// (and posted to that window). Modifiers, media keys (the knob) and our
/// own keys go on as usual; so does everything while another program is
/// in front.
unsafe fn take_for_capture(k: &KBDLLHOOKSTRUCT, down: bool) -> bool {
    let vk = k.vkCode;
    if k.dwExtraInfo == INJECT_MARK || is_modifier(vk) || (0xA6..=0xB7).contains(&vk) || vk >= 0xE7 {
        return false;
    }
    if !down {
        return TAKEN_VK.compare_exchange(vk, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok();
    }
    let fg = GetForegroundWindow();
    let mut pid = 0;
    GetWindowThreadProcessId(fg, Some(&mut pid));
    if fg.is_invalid() || pid != GetCurrentProcessId() {
        return false;
    }
    let mods = live_mods();
    if PostMessageW(fg, MSG_KEY, WPARAM(vk as usize), LPARAM(mods as isize)).is_err() {
        return false;
    }
    TAKEN_VK.store(vk, Ordering::Relaxed);
    // Alt / Win let go alone would open a menu: something in between.
    if mods & (4 | 8) != 0 {
        tap(0xE8);
    }
    true
}

/// True: swallowed. `knob`: the key came the way the knob sends it.
fn handle(vk: u32, down: bool, knob: bool) -> bool {
    // A remapped key that went down keeps its action until it's released.
    if let Some(done) = held_bind(vk, down) {
        return done;
    }
    let Some(map) = MAP.read().ok().and_then(|g| g.clone()) else { return false };
    // Not the knob: only a bind of its own changes the key.
    if knob && (vk == VK_VOLUME_UP.0 as u32 || vk == VK_VOLUME_DOWN.0 as u32) {
        if map.turn == Turn::Volume {
            return false;
        }
        if down {
            knob_turn(vk == VK_VOLUME_UP.0 as u32);
        }
        return true;
    }
    if knob && vk == VK_VOLUME_MUTE.0 as u32 {
        // Bound like a key (a profile switch): that wins over the press.
        if let Some(&(_, act)) = map.binds.iter().find(|b| b.0 == KNOB_PRESS) {
            if down {
                if !PRESS_HELD.swap(true, Ordering::Relaxed) {
                    once(KNOB_PRESS, act, &map);
                }
            } else {
                PRESS_HELD.store(false, Ordering::Relaxed);
            }
            return true;
        }
        if map.press == Press::Mute {
            return false;
        }
        // No long press: the AULA itself switches the knob to the backlight
        // when it's held, so a hold here would do two things at once.
        if down {
            if !PRESS_HELD.swap(true, Ordering::Relaxed) {
                press_action(map.press);
            }
        } else {
            PRESS_HELD.store(false, Ordering::Relaxed);
        }
        return true;
    }
    // With Ctrl / Shift / Alt / Win: a bind of that combination first.
    if down {
        let mods = live_mods();
        let code = combo_code(vk, mods);
        if mods != 0 {
            if let Some(&(_, act)) = map.binds.iter().find(|b| b.0 == code) {
                bind_down(vk, code, act, &map);
                // Alt / Win let go alone would open a menu: something in between.
                if mods & (4 | 8) != 0 {
                    tap(0xE8);
                }
                return true;
            }
        }
    }
    if let Some(&(_, act)) = map.binds.iter().find(|b| b.0 == vk) {
        if down {
            bind_down(vk, vk, act, &map);
        }
        return true;
    }
    false
}

/// Ctrl, Shift, Alt, Win held now (`key_name`'s bits).
fn live_mods() -> u8 {
    let down = |vk: i32| unsafe { GetAsyncKeyState(vk) } < 0;
    let mut m = 0;
    for (vk, b) in [(0x11, 1), (0x10, 2), (0x12, 4), (0x5B, 8), (0x5C, 8)] {
        if down(vk) {
            m |= b;
        }
    }
    m
}

/// A held bind: repeat or let go of it. `None`: `vk` isn't held.
fn held_bind(vk: u32, down: bool) -> Option<bool> {
    let mut held = DOWN.lock().ok()?;
    let i = held.iter().position(|b| b.0 == vk)?;
    let (from, act) = (held[i].1, held[i].2);
    if down {
        // Auto-repeat: only keys repeat.
        if let Act::Keys { vk, .. } = act {
            send(&[key(vk, false)]);
        }
    } else {
        held.remove(i);
        drop(held);
        bind_up(from, act);
    }
    Some(true)
}

fn bind_down(vk: u32, from: u32, act: Act, map: &KeyMap) {
    if let Ok(mut held) = DOWN.lock() {
        held.push((vk, from, act));
    }
    act_down(from, act, map);
}

/// `act` once, as a quick press and release.
fn once(from: u32, act: Act, map: &KeyMap) {
    match act {
        Act::Keys { vk, mods } => combo(vk, mods),
        Act::DpiShift => {}
        a => {
            act_down(from, a, map);
            bind_up(from, a);
        }
    }
}

fn act_down(from: u32, act: Act, map: &KeyMap) {
    match act {
        Act::Keys { vk, mods } => {
            let mut v: Vec<INPUT> = mod_keys(mods).iter().map(|&k| key(k, false)).collect();
            v.push(key(vk, false));
            send(&v);
        }
        Act::Tap(vk) => tap(vk),
        Act::Profile(i) => emit(KeyEvent::Profile(i)),
        Act::NextProfile => emit(KeyEvent::NextProfile),
        Act::DpiCycle => emit(KeyEvent::Dpi(0)),
        Act::DpiUp => emit(KeyEvent::Dpi(1)),
        Act::DpiDown => emit(KeyEvent::Dpi(-1)),
        Act::DpiShift => emit(KeyEvent::DpiShift(true)),
        Act::LightMode(d) => emit(KeyEvent::LightMode(d)),
        Act::Light(d) => emit(KeyEvent::Light(d)),
        Act::Extra(i) => {
            if let Some(e) = map.extras.get(i as usize) {
                actions::press(from, e.clone());
            }
        }
        Act::Pin(i) => emit(KeyEvent::Pin(i)),
        Act::Off => {}
    }
}

fn bind_up(from: u32, act: Act) {
    match act {
        Act::Keys { vk, mods } => {
            let mut v = vec![key(vk, true)];
            v.extend(mod_keys(mods).iter().rev().map(|&k| key(k, true)));
            send(&v);
        }
        Act::DpiShift => emit(KeyEvent::DpiShift(false)),
        Act::Extra(_) => actions::release(from),
        _ => {}
    }
}

/// What a headset gesture (`headset::encode`) does in the active profile.
pub fn bind_of(code: u32) -> Option<Act> {
    let g = MAP.read().ok()?;
    g.as_ref()?.binds.iter().find(|b| b.0 == code).map(|b| b.1)
}

/// The pin a `KeyEvent::Pin` flips, in the active key map.
pub fn pin_id(i: u16) -> Option<String> {
    let g = MAP.read().ok()?;
    g.as_ref()?.pins.get(i as usize).cloned()
}

/// Do `act` of key / gesture `from` once, as a quick press and release.
pub fn fire(from: u32, act: Act) {
    let map = MAP.read().ok().and_then(|g| g.clone()).unwrap_or_default();
    once(from, act, &map);
}

/// Tap a key (marked as ours: the hook lets it through).
pub fn tap_key(vk: u16) {
    tap(vk);
}

/// Does key `vk` reach Windows as is (the hook leaves it alone)?
pub fn passes(vk: u32) -> bool {
    let Some(map) = MAP.read().ok().and_then(|g| g.clone()) else { return true };
    if vk == VK_VOLUME_UP.0 as u32 || vk == VK_VOLUME_DOWN.0 as u32 {
        return map.turn == Turn::Volume;
    }
    if vk == VK_VOLUME_MUTE.0 as u32 {
        return map.press == Press::Mute && !map.binds.iter().any(|b| b.0 == KNOB_PRESS);
    }
    !map.binds.iter().any(|b| b.0 == vk)
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && !CAPTURE.load(Ordering::Relaxed) {
        let m = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let injected = m.dwExtraInfo == INJECT_MARK || (m.flags & LLMHF_INJECTED) != 0;
        if !injected {
            let (vk, down) = match wparam.0 as u32 {
                WM_RBUTTONDOWN => (0x02, true),
                WM_RBUTTONUP => (0x02, false),
                WM_MBUTTONDOWN => (0x04, true),
                WM_MBUTTONUP => (0x04, false),
                w @ (WM_XBUTTONDOWN | WM_XBUTTONUP) => (if (m.mouseData >> 16) == 1 { 0x05 } else { 0x06 }, w == WM_XBUTTONDOWN),
                _ => (0, false),
            };
            if vk != 0 && handle(vk, down, false) {
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

/// The hook and its thread; dropping it unhooks.
pub struct KeyHook {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
    /// Windows took the keyboard hook (and the mouse one, if asked).
    ok: bool,
}

impl KeyHook {
    /// `mouse`: also catch the mouse buttons (only while some are bound:
    /// every mouse event in the system waits for the hook).
    pub fn start(mouse: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let join = std::thread::Builder::new()
            .name("aobs-keys".into())
            .spawn(move || unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_NOREMOVE);
                let hook = GetModuleHandleW(None)
                    .ok()
                    .and_then(|m| SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), HINSTANCE::from(m), 0).ok());
                let mhook = if mouse {
                    GetModuleHandleW(None)
                        .ok()
                        .and_then(|m| SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), HINSTANCE::from(m), 0).ok())
                } else {
                    None
                };
                HOOKED.store(hook.is_some(), Ordering::Relaxed);
                let _ = tx.send((GetCurrentThreadId(), hook.is_some() && (!mouse || mhook.is_some())));
                while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
                for h in [hook, mhook].into_iter().flatten() {
                    let _ = UnhookWindowsHookEx(h);
                }
                HOOKED.store(false, Ordering::Relaxed);
                PRESS_HELD.store(false, Ordering::Relaxed);
                // Unhooked mid-press: don't leave remapped keys held down.
                let held: Vec<(u32, u32, Act)> = DOWN.lock().map(|mut h| h.drain(..).collect()).unwrap_or_default();
                for (_, from, a) in held {
                    bind_up(from, a);
                }
            })
            .ok();
        let (thread_id, ok) = if join.is_some() { rx.recv().unwrap_or((0, false)) } else { (0, false) };
        Self { thread_id, join, ok }
    }

    pub fn ok(&self) -> bool {
        self.ok
    }
}

/// No knob press or remapped key is held: the hook can be put back
/// without cutting one off.
pub fn idle() -> bool {
    !PRESS_HELD.load(Ordering::Relaxed) && !CAPTURE.load(Ordering::Relaxed) && DOWN.lock().map_or(false, |d| d.is_empty())
}

impl Drop for KeyHook {
    fn drop(&mut self) {
        if self.thread_id != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// A key's name for the settings ("F13", "Ctrl+Shift+M").
pub fn key_name(code: u32, mods: u8) -> String {
    if code == KNOB_PRESS {
        return crate::i18n::tr("Нажатие крутилки").into();
    }
    let (vk, m) = split_code(code);
    let mods = mods | m;
    let mut s = String::new();
    for (b, n) in [(1, "Ctrl"), (2, "Shift"), (4, "Alt"), (8, "Win")] {
        if mods & b != 0 {
            s.push_str(n);
            s.push('+');
        }
    }
    s.push_str(&vk_name(vk));
    s
}

fn vk_name(vk: u32) -> String {
    if crate::headset::is_gesture(vk) {
        return crate::headset::name(vk);
    }
    let fixed = match vk {
        0x02 => "Правая кнопка",
        0x04 => "Колесо",
        0x05 => "Боковая «назад»",
        0x06 => "Боковая «вперёд»",
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x13 => "Pause",
        0x14 => "Caps Lock",
        0x1B => "Esc",
        0x20 => "Пробел",
        0x21 => "Page Up",
        0x22 => "Page Down",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "←",
        0x26 => "↑",
        0x27 => "→",
        0x28 => "↓",
        0x2C => "Print Screen",
        0x2D => "Insert",
        0x2E => "Delete",
        0x5B | 0x5C => "Win",
        0x5D => "Меню",
        0x91 => "Scroll Lock",
        0xAD => "Без звука",
        0xAE => "Тише",
        0xAF => "Громче",
        0xB0 => "Следующий трек",
        0xB1 => "Предыдущий трек",
        0xB2 => "Стоп",
        0xB3 => "Пауза / play",
        0xB4 => "Почта",
        0xB5 => "Медиа",
        0xB6 => "Приложение 1",
        0xB7 => "Калькулятор",
        0xA6 => "Назад",
        0xA7 => "Вперёд",
        0xA8 => "Обновить",
        0xAA => "Поиск",
        0xAB => "Избранное",
        0xAC => "Браузер",
        _ => "",
    };
    if !fixed.is_empty() {
        return crate::i18n::tr(fixed).into();
    }
    if (0x70..=0x87).contains(&vk) {
        return format!("F{}", vk - 0x6F);
    }
    if (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk) {
        return char::from(vk as u8).to_string();
    }
    unsafe {
        let sc = MapVirtualKeyW(vk, MAPVK_VK_TO_VSC);
        let mut buf = [0u16; 64];
        let n = windows::Win32::UI::Input::KeyboardAndMouse::GetKeyNameTextW((sc << 16) as i32, &mut buf);
        if n > 0 {
            return String::from_utf16_lossy(&buf[..n as usize]);
        }
    }
    tf!("Клавиша {}", vk)
}

/// Is `vk` a modifier (Ctrl, Shift, Alt, Win)?
pub fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Remap;

    #[test]
    fn track_ticks() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut run = None;
        // Two steps: one stray step does nothing, the second switches.
        assert!(!track_step(&mut run, ms(0), true, 2));
        assert!(track_step(&mut run, ms(80), true, 2));
        // Turning on: no run through the playlist.
        assert!(!track_step(&mut run, ms(160), true, 2));
        assert!(!track_step(&mut run, ms(240), true, 2));
        // A pause, then a lone step: nothing.
        assert!(!track_step(&mut run, ms(1000), true, 2));
        // Too slow between steps: still nothing.
        assert!(!track_step(&mut run, ms(1500), true, 2));
        // The other way breaks the run.
        assert!(!track_step(&mut run, ms(1600), false, 2));
        assert!(track_step(&mut run, ms(1650), false, 2));
        // One step: switches at once, then once per `TRACK_EVERY`.
        let mut run = None;
        assert!(track_step(&mut run, ms(0), true, 1));
        assert!(!track_step(&mut run, ms(100), true, 1));
        assert!(!track_step(&mut run, ms(400), true, 1));
        assert!(track_step(&mut run, ms(750), true, 1));
        // Three steps.
        let mut run = None;
        assert!(!track_step(&mut run, ms(0), true, 3));
        assert!(!track_step(&mut run, ms(50), true, 3));
        assert!(track_step(&mut run, ms(100), true, 3));
    }

    #[test]
    fn acts_resolve() {
        let mut cfg = DevicesCfg::default();
        cfg.profiles.push(Profile { name: "Игры".into(), ..Default::default() }); // no-i18n
        let r = |act: &str| Remap { from: 5, act: act.into(), ..Default::default() };
        assert_eq!(act_of(&r("profile:Игры"), &cfg), Some(Act::Profile(1))); // no-i18n
        assert_eq!(act_of(&r("profile:Нет такого"), &cfg), None); // no-i18n
        assert_eq!(act_of(&r("tap:179"), &cfg), Some(Act::Tap(179)));
        assert_eq!(act_of(&r("dpi:shift"), &cfg), Some(Act::DpiShift));
        assert_eq!(act_of(&r("light:prev"), &cfg), Some(Act::LightMode(-1)));
        assert_eq!(act_of(&r("light:up"), &cfg), Some(Act::Light(1)));
        assert_eq!(act_of(&Remap { from: 5, to: 0x43, mods: 1, act: String::new(), ..Default::default() }, &cfg), Some(Act::Keys { vk: 0x43, mods: 1 }));
        let mut p = Profile::default();
        p.remaps.push(r("dpi:cycle"));
        let m = KeyMap::of(&p, &cfg);
        assert!(m.needs_mouse() && !m.is_plain());
        // A switch's bind: indexed, the hook needed.
        let mut p = Profile::default();
        p.remaps.push(Remap { from: 0x78, act: "pin:mic_denoise".into(), ..Default::default() });
        p.remaps.push(Remap { from: 0x79, act: "pin:".into(), ..Default::default() });
        let m = KeyMap::of(&p, &cfg);
        assert_eq!(m.binds, vec![(0x78, Act::Pin(0))]);
        assert_eq!(m.pins, vec!["mic_denoise".to_string()]);
        assert!(!m.is_plain());
    }
}
