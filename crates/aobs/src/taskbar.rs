//! The taskbar's look, the way TranslucentTB does it: a look per situation
//! (desktop, some window open, a maximized one, Start / search / Task View
//! open, battery saver), each with an effect, a colour, the "show desktop"
//! sliver and (Windows 11) the top line; apps can have their own look.
//!
//! Runs on its own thread with window event hooks, like TranslucentTB's
//! worker, but injects nothing into Explorer: the effect is set from here
//! with `SetWindowCompositionAttribute`. Explorer puts its own look back now
//! and then (Start, focus, theme), so after anything that may do that the
//! look is set again a few times, and once in a while anyway.
//!
//! The taskbar of Windows 11 22H2+ is XAML and ignores the call: there
//! TranslucentTB injects a DLL into Explorer. aobs doesn't; it says so.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{s, w, PCWSTR};
use windows::Win32::Foundation::{BOOL, CloseHandle, ERROR_SUCCESS, HMODULE, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, MonitorFromWindow, SetWindowRgn, HRGN, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::{RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_DWORD, RRF_RT_REG_SZ};
use windows::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_MENU};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowExW, GetAncestor, GetClientRect,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, IsIconic, IsWindow, IsWindowVisible, IsZoomed,
    MsgWaitForMultipleObjectsEx, PeekMessageW, PostMessageW, PostThreadMessageW, RegisterClassExW,
    RegisterWindowMessageW, SetLayeredWindowAttributes, SetWindowLongPtrW, ShowWindow, CHILDID_SELF, GA_ROOT,
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_REORDER,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, GWL_EXSTYLE,
    LWA_ALPHA, MSG, MWMO_INPUTAVAILABLE, OBJID_WINDOW, PM_NOREMOVE, PM_REMOVE, QS_ALLINPUT, SW_HIDE, SW_SHOWNA,
    WINDOW_EX_STYLE, WINEVENT_OUTOFCONTEXT, WM_APP, WM_CLOSE, WM_DISPLAYCHANGE,
    WM_DWMCOMPOSITIONCHANGED, WM_POWERBROADCAST, WM_QUIT, WM_SETTINGCHANGE, WM_THEMECHANGED, WNDCLASSEXW,
    WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::config::{TaskbarCfg, TbLook, TbRule};
use crate::win::{self, Hwnd};

/// The situations, in config order (`TaskbarCfg::look`).
pub const STATES: [&str; 7] = [
    "Рабочий стол",
    "Есть окна",
    "Развёрнутое окно",
    "Открыт Пуск",
    "Открыт поиск",
    "Представление задач",
    "Экономия заряда",
];

/// (config name, label) of the effects.
pub const ACCENTS: [(&str, &str); 5] = [
    ("normal", "Обычная"),
    ("opaque", "Сплошная"),
    ("clear", "Прозрачная"),
    ("blur", "Размытие"),
    ("acrylic", "Акрил"),
];

pub fn accent_index(name: &str) -> usize {
    ACCENTS.iter().position(|a| a.0 == name).unwrap_or(2)
}

/// "#RRGGBBAA" (also "#RGB", "#RGBA", "#RRGGBB") → RGBA.
pub fn parse_color(s: &str) -> [u8; 4] {
    let h = s.trim().trim_start_matches('#');
    let nib = |c: char| c.to_digit(16).unwrap_or(0) as u8;
    let ch: Vec<char> = h.chars().collect();
    let byte = |i: usize| (nib(ch[i]) << 4) | nib(ch[i + 1]);
    match ch.len() {
        3 | 4 => {
            let d = |i: usize| nib(ch[i]) * 17;
            [d(0), d(1), d(2), if ch.len() == 4 { d(3) } else { 255 }]
        }
        6 => [byte(0), byte(2), byte(4), 255],
        8 => [byte(0), byte(2), byte(4), byte(6)],
        _ => [0, 0, 0, 0],
    }
}

pub fn format_color(c: [u8; 4]) -> String {
    format!("#{:02X}{:02X}{:02X}{:02X}", c[0], c[1], c[2], c[3])
}

/// What a look does, in a few words ("Прозрачная", "Акрил · 40%").
pub fn summary(l: &TbLook) -> String {
    let name = crate::i18n::tr(ACCENTS[accent_index(&l.accent)].1);
    let a = parse_color(&l.color)[3];
    match l.accent.as_str() {
        "normal" => crate::i18n::tr("Как в Windows").into(),
        "opaque" | "clear" | "blur" => name.into(),
        _ if a == 0 => name.into(),
        _ => format!("{name} · {}%", (a as f32 / 2.55).round() as i32),
    }
}

/// How the taskbar is drawn by this Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Unknown,
    /// Windows 10 (and Windows 11 with a classic taskbar).
    Classic,
    /// Windows 11 21H2 / early 22H2: classic window, XAML inside.
    Mixed,
    /// Windows 11 22H2+: all XAML, needs code inside Explorer.
    Xaml,
}

/// What the settings page shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub kind: Kind,
    /// Windows 11 (the line setting) or 10 (the "show desktop" sliver).
    pub win11: bool,
    /// The situation (and app rule) on the main taskbar right now.
    pub now: Option<(u8, Option<u16>)>,
    /// TranslucentTB is running too (they'd fight over the taskbar).
    pub ttb_running: bool,
}

// ------------------------------------------------------------ control --

struct Ctrl {
    cfg: TaskbarCfg,
    /// While a look is being edited: show it, whatever the situation.
    preview: Option<(usize, Option<usize>)>,
    /// Bumped on every change, so the thread knows to look again.
    gen: u64,
}

static CTRL: Mutex<Option<Ctrl>> = Mutex::new(None);
static VIEW: Mutex<Option<View>> = Mutex::new(None);
static THREAD: Mutex<Option<(u32, JoinHandle<()>)>> = Mutex::new(None);

/// The settings: starts / stops the thread, or tells it what changed.
/// Cheap when nothing did (called every second, also for hand edits).
pub fn push(cfg: &TaskbarCfg) {
    let changed = {
        let mut c = CTRL.lock().unwrap();
        match c.as_mut() {
            Some(c) if c.cfg == *cfg => false,
            Some(c) => {
                c.cfg = cfg.clone();
                c.gen += 1;
                true
            }
            None => {
                *c = Some(Ctrl { cfg: cfg.clone(), preview: None, gen: 1 });
                true
            }
        }
    };
    let running = THREAD.lock().unwrap().is_some();
    if cfg.on && !running {
        start();
    } else if !cfg.on && running {
        stop();
    } else if changed {
        wake();
    }
}

/// Show this situation's look (or its app rule's) on every taskbar while
/// it is being edited; None: back to what the windows say.
pub fn preview(p: Option<(usize, Option<usize>)>) {
    let changed = match CTRL.lock().unwrap().as_mut() {
        Some(c) if c.preview != p => {
            c.preview = p;
            c.gen += 1;
            true
        }
        _ => false,
    };
    if changed {
        wake();
    }
}

fn wake() {
    if let Some((tid, _)) = THREAD.lock().unwrap().as_ref() {
        unsafe {
            let _ = PostThreadMessageW(*tid, WM_APP, WPARAM(0), LPARAM(0));
        }
    }
}

fn start() {
    let (tx, rx) = std::sync::mpsc::channel();
    let Ok(join) = std::thread::Builder::new().name("aobs-taskbar".into()).spawn(move || run(tx)) else { return };
    let tid = rx.recv_timeout(Duration::from_secs(2)).unwrap_or(0);
    *THREAD.lock().unwrap() = Some((tid, join));
}

/// Taskbars back to Windows' look and the thread gone (also on quit).
pub fn stop() {
    let t = THREAD.lock().unwrap().take();
    if let Some((tid, join)) = t {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        let _ = join.join();
    }
}

/// Once a second from the main loop: TranslucentTB's presence.
pub fn refresh_view() {
    let running = !process_pids("translucenttb.exe").is_empty();
    let mut v = VIEW.lock().unwrap();
    let v = v.get_or_insert_with(|| View { win11: build() >= 22000, ..Default::default() });
    v.ttb_running = running;
}

pub fn view() -> View {
    let mut v = VIEW.lock().unwrap().clone().unwrap_or_else(|| View { win11: build() >= 22000, ..Default::default() });
    if THREAD.lock().unwrap().is_none() {
        v.now = None;
    }
    v
}

fn set_view(f: impl FnOnce(&mut View)) {
    let mut v = VIEW.lock().unwrap();
    f(v.get_or_insert_with(|| View { win11: build() >= 22000, ..Default::default() }));
}

// ------------------------------------------------------------- Windows --

/// Windows build number (19045, 22631, …).
pub fn build() -> u32 {
    static B: AtomicU32 = AtomicU32::new(0);
    let b = B.load(Ordering::Relaxed);
    if b != 0 {
        return b;
    }
    let mut buf = [0u16; 32];
    let mut len = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    } == ERROR_SUCCESS;
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let n = if ok { String::from_utf16_lossy(&buf[..end]).trim().parse().unwrap_or(19045) } else { 19045 };
    B.store(n, Ordering::Relaxed);
    n
}

#[repr(C)]
struct AccentPolicy {
    state: i32,
    flags: u32,
    color: u32,
    anim: i32,
}

#[repr(C)]
struct CompositionData {
    attrib: i32,
    data: *mut c_void,
    size: u32,
}

const WCA_ACCENT_POLICY: i32 = 19;
const ACCENT_GRADIENT: i32 = 1;
const ACCENT_TRANSPARENT: i32 = 2;
const ACCENT_BLUR: i32 = 3;
const ACCENT_ACRYLIC: i32 = 4;
/// Not a real state: Explorer is asked to put its own look back.
const ACCENT_NORMAL: i32 = 0;

type Swca = unsafe extern "system" fn(HWND, *mut CompositionData) -> BOOL;

fn swca() -> Option<Swca> {
    unsafe {
        let m = GetModuleHandleW(w!("user32.dll")).ok()?;
        let f = GetProcAddress(m, s!("SetWindowCompositionAttribute"))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, Swca>(f))
    }
}

fn accent_state(name: &str) -> i32 {
    match name {
        "opaque" => ACCENT_GRADIENT,
        "clear" => ACCENT_TRANSPARENT,
        "blur" => ACCENT_BLUR,
        "acrylic" => ACCENT_ACRYLIC,
        _ => ACCENT_NORMAL,
    }
}

/// What was last put on a taskbar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Applied {
    state: i32,
    /// 0xAABBGGRR.
    color: u32,
    peek: bool,
    line: bool,
}

impl Applied {
    fn of(l: &TbLook, blur_ok: bool) -> Self {
        let mut state = accent_state(&l.accent);
        if state == ACCENT_BLUR && !blur_ok {
            state = ACCENT_ACRYLIC;
        }
        // Only solid and acrylic carry the chosen colour. Everything else gets
        // pure black at 0, so nothing of it bleeds through the blur's edges.
        let [r, g, b, mut a] = match l.accent.as_str() {
            "opaque" | "acrylic" => parse_color(&l.color),
            _ => [0, 0, 0, 0],
        };
        if state == ACCENT_ACRYLIC && a == 0 {
            a = 1; // acrylic draws nothing at all with 0
        }
        Self { state, color: u32::from_le_bytes([r, g, b, a]), peek: l.peek, line: l.line }
    }
}

fn set_accent(f: Swca, hwnd: Hwnd, state: i32, color: u32) {
    let mut p = AccentPolicy { state, flags: if state == ACCENT_ACRYLIC { 0 } else { 2 }, color, anim: 0 };
    let mut d = CompositionData { attrib: WCA_ACCENT_POLICY, data: &mut p as *mut _ as *mut c_void, size: std::mem::size_of::<AccentPolicy>() as u32 };
    unsafe {
        let _ = f(win::h(hwnd), &mut d);
    }
}

/// Explorer puts its own look back (TranslucentTB's "normal").
fn give_back(hwnd: Hwnd) {
    unsafe {
        let _ = PostMessageW(win::h(hwnd), WM_DWMCOMPOSITIONCHANGED, WPARAM(1), LPARAM(0));
    }
}

fn child(parent: Hwnd, class: PCWSTR) -> Option<Hwnd> {
    unsafe { FindWindowExW(win::h(parent), None, class, None) }.ok().filter(|h| !h.0.is_null()).map(|h| h.0 as isize)
}

fn children(parent: Hwnd, class: PCWSTR) -> Vec<Hwnd> {
    let mut v = Vec::new();
    let mut after = HWND::default();
    while let Ok(h) = unsafe { FindWindowExW(win::h(parent), after, class, None) } {
        if h.0.is_null() || v.len() > 8 {
            break;
        }
        v.push(h.0 as isize);
        after = h;
    }
    v
}

const BRIDGE: PCWSTR = w!("Windows.UI.Composition.DesktopWindowContentBridge");

fn kind_of(taskbar: Hwnd) -> Kind {
    if build() < 22000 {
        return Kind::Classic;
    }
    match children(taskbar, BRIDGE).len() {
        0 => Kind::Classic,
        1 => Kind::Xaml,
        _ => Kind::Mixed,
    }
}

/// The "show desktop" sliver (Windows 10): see-through but still clickable.
fn show_peek(btn: Hwnd, show: bool) {
    unsafe {
        let h = win::h(btn);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let layered = WS_EX_LAYERED.0 as isize;
        if show {
            if ex & layered != 0 {
                SetWindowLongPtrW(h, GWL_EXSTYLE, ex & !layered);
            }
        } else {
            if ex & layered == 0 {
                SetWindowLongPtrW(h, GWL_EXSTYLE, ex | layered);
            }
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 1, LWA_ALPHA);
        }
    }
}

/// The line along the top of a Windows 11 (mixed) taskbar.
fn show_line(t: &Bar, show: bool) {
    unsafe {
        if let Some(wk) = t.worker {
            let _ = ShowWindow(win::h(wk), if show { SW_SHOWNA } else { SW_HIDE });
        } else if let Some(br) = t.bridge {
            if show {
                SetWindowRgn(win::h(br), HRGN::default(), BOOL::from(true));
            } else {
                let mut rc = RECT::default();
                if GetClientRect(win::h(br), &mut rc).is_ok() {
                    let dpi = GetDpiForWindow(win::h(br)).max(96);
                    let top = (dpi as f32 / 96.0).round() as i32;
                    let rgn = CreateRectRgn(0, top, rc.right, rc.bottom);
                    SetWindowRgn(win::h(br), rgn, BOOL::from(true));
                }
            }
        }
    }
}

fn power_saver() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s).is_ok() && s.SystemStatusFlag != 0 }
}

// -------------------------------------------------------------- thread --

const EVENT_SYSTEM_PEEKSTART: u32 = 0x0021;
const WM_DWMCOLORIZATIONCHANGED: u32 = 0x0320;
const EVENT_SYSTEM_PEEKEND: u32 = 0x0022;

thread_local! {
    /// Windows changed: look at the situation again.
    static DIRTY: Cell<bool> = const { Cell::new(true) };
    /// Explorer may have put its look back: set ours a few more times.
    static BURST: Cell<bool> = const { Cell::new(true) };
    /// Aero Peek (hovering "show desktop"): shows the desktop's look.
    static PEEK: Cell<bool> = const { Cell::new(false) };
}

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn on_event(_h: HWINEVENTHOOK, event: u32, hwnd: HWND, obj: i32, child: i32, _t: u32, _time: u32) {
    match event {
        EVENT_SYSTEM_PEEKSTART | EVENT_SYSTEM_PEEKEND => {
            PEEK.with(|p| p.set(event == EVENT_SYSTEM_PEEKSTART));
            DIRTY.with(|d| d.set(true));
            BURST.with(|b| b.set(true));
        }
        EVENT_SYSTEM_FOREGROUND => {
            DIRTY.with(|d| d.set(true));
            BURST.with(|b| b.set(true));
        }
        // Only top-level windows matter (children move all the time).
        _ if !hwnd.0.is_null() && obj == OBJID_WINDOW.0 && child == CHILDID_SELF as i32 && GetAncestor(hwnd, GA_ROOT) == hwnd => {
            DIRTY.with(|d| d.set(true))
        }
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let tc = TASKBAR_CREATED.load(Ordering::Relaxed);
    if (tc != 0 && msg == tc)
        || matches!(msg, WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCHANGED | WM_THEMECHANGED | WM_DWMCOMPOSITIONCHANGED | WM_POWERBROADCAST)
    {
        DIRTY.with(|d| d.set(true));
        BURST.with(|b| b.set(true));
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn hinstance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None).map(|m| HINSTANCE(m.0)).unwrap_or_default() }
}

/// A taskbar and its parts.
struct Bar {
    hwnd: Hwnd,
    primary: bool,
    kind: Kind,
    peek_btn: Option<Hwnd>,
    worker: Option<Hwnd>,
    bridge: Option<Hwnd>,
    last: Option<Applied>,
}

impl Bar {
    fn new(hwnd: Hwnd, primary: bool) -> Self {
        let kind = kind_of(hwnd);
        let peek_btn = child(hwnd, w!("TrayNotifyWnd")).and_then(|n| child(n, w!("TrayShowDesktopButtonWClass")));
        let (worker, bridge) = if kind == Kind::Mixed {
            (child(hwnd, w!("WorkerW")), child(hwnd, BRIDGE))
        } else {
            (None, None)
        };
        Self { hwnd, primary, kind, peek_btn, worker, bridge, last: None }
    }

    /// Back to Windows' own look.
    fn restore(&mut self) {
        if self.last.is_some_and(|a| a.state != ACCENT_NORMAL) {
            give_back(self.hwnd);
        }
        if let Some(b) = self.peek_btn {
            show_peek(b, true);
        }
        if self.kind == Kind::Mixed {
            show_line(self, true);
        }
        self.last = None;
    }
}

/// Windows on one monitor.
#[derive(Default)]
struct Mon {
    /// The top maximized window (z-order).
    top_max: Option<Hwnd>,
    any_normal: bool,
}

/// What the window in front is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Front {
    Start,
    Search,
    TaskView,
    Other,
}

struct Engine {
    swca: Option<Swca>,
    cfg: TaskbarCfg,
    preview: Option<(usize, Option<usize>)>,
    gen: u64,
    bars: Vec<Bar>,
    own_pid: u32,
    exes: HashMap<u32, String>,
    exes_at: Instant,
    battery: bool,
    battery_at: Instant,
    blur_ok: bool,
    last_eval: Instant,
    bursts: Vec<Instant>,
    next_safety: Instant,
}

/// Re-set the look this often anyway (Explorer may have put its own back).
const SAFETY: Duration = Duration::from_millis(400);
/// Events come in floods (a window being dragged): look at most this often.
const COALESCE: Duration = Duration::from_millis(25);
/// After something that may make Explorer put its look back.
const BURST_AT: [u64; 6] = [0, 30, 90, 200, 450, 900];

impl Engine {
    fn exe(&mut self, pid: u32) -> String {
        if self.exes_at.elapsed() > Duration::from_secs(30) {
            self.exes.clear();
            self.exes_at = Instant::now();
        }
        self.exes.entry(pid).or_insert_with(|| win::process_name(pid).unwrap_or_default()).clone()
    }

    fn front(&mut self, fg: Hwnd) -> Front {
        if fg == 0 {
            return Front::Other;
        }
        let exe = self.exe(win::window_pid(fg));
        match exe.as_str() {
            "startmenuexperiencehost.exe" => Front::Start,
            "searchapp.exe" | "searchui.exe" | "searchhost.exe" => Front::Search,
            "explorer.exe" => {
                let class = win::class_name(fg);
                // Alt+Tab is the same window; Task View is open without Alt.
                let alt = unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } < 0;
                if matches!(class.as_str(), "MultitaskingViewFrame" | "XamlExplorerHostIslandWindow") && !alt {
                    Front::TaskView
                } else {
                    Front::Other
                }
            }
            _ => Front::Other,
        }
    }

    /// A window that counts for "some window open" / "maximized".
    fn counts(&mut self, h: Hwnd, class: &str) -> bool {
        let hw = win::h(h);
        unsafe {
            if !IsWindowVisible(hw).as_bool() || IsIconic(hw).as_bool() {
                return false;
            }
        }
        if matches!(
            class,
            "Progman"
                | "WorkerW"
                | "Windows.UI.Core.CoreWindow"
                | "NotifyIconOverflowWindow"
                | "TopLevelWindowForOverflowXamlIsland"
                | "TaskListThumbnailWnd"
                | "TaskListOverlayWnd"
                | "TaskSwitcherWnd"
                | "MultitaskingViewFrame"
                | "XamlExplorerHostIslandWindow"
                | "ForegroundStaging"
                | "Shell_InputSwitchTopLevelWindow"
                | "Shell_LightDismissOverlay"
                | "EdgeUiInputTopWndClass"
                | "EdgeUiInputWndClass"
                | "SysShadow"
        ) {
            return false;
        }
        let ex = unsafe { GetWindowLongPtrW(hw, GWL_EXSTYLE) };
        let has = |f: WINDOW_EX_STYLE| ex & f.0 as isize != 0;
        if (has(WS_EX_TOOLWINDOW) && !has(WS_EX_APPWINDOW)) || has(WS_EX_TRANSPARENT) || (has(WS_EX_NOACTIVATE) && !has(WS_EX_APPWINDOW)) {
            return false;
        }
        let mut rc = RECT::default();
        if unsafe { GetWindowRect(hw, &mut rc) }.is_err() || rc.right - rc.left < 4 || rc.bottom - rc.top < 4 {
            return false;
        }
        if win::is_cloaked(h) {
            return false;
        }
        let pid = win::window_pid(h);
        if pid == self.own_pid {
            return false;
        }
        let c = &self.cfg;
        if c.ignore_classes.iter().any(|x| x == class) {
            return false;
        }
        if !c.ignore_apps.is_empty() {
            let exe = self.exe(pid);
            if self.cfg.ignore_apps.iter().any(|x| x.eq_ignore_ascii_case(&exe)) {
                return false;
            }
        }
        if !self.cfg.ignore_titles.is_empty() {
            let t = win::window_text(h);
            if self.cfg.ignore_titles.iter().any(|x| !x.is_empty() && t.contains(x.as_str())) {
                return false;
            }
        }
        true
    }

    fn rule_for(&mut self, rules: &[TbRule], h: Hwnd) -> Option<usize> {
        if rules.is_empty() || h == 0 {
            return None;
        }
        let class = win::class_name(h);
        if let Some(i) = rules.iter().position(|r| !r.class.is_empty() && r.class == class) {
            return Some(i);
        }
        let exe = self.exe(win::window_pid(h));
        if let Some(i) = rules.iter().position(|r| !r.app.is_empty() && r.app.eq_ignore_ascii_case(&exe)) {
            return Some(i);
        }
        let t = win::window_text(h);
        rules.iter().position(|r| !r.title.is_empty() && t.contains(r.title.as_str()))
    }

    /// Settings from the main thread; true if they changed.
    fn take_ctrl(&mut self) -> bool {
        let c = CTRL.lock().unwrap();
        match c.as_ref() {
            Some(c) if c.gen != self.gen => {
                self.gen = c.gen;
                self.cfg = c.cfg.clone();
                self.preview = c.preview;
                true
            }
            _ => false,
        }
    }

    fn eval(&mut self, force: bool) {
        self.last_eval = Instant::now();
        if self.battery_at.elapsed() > Duration::from_secs(2) {
            self.battery = power_saver();
            self.battery_at = Instant::now();
        }
        let fg = unsafe { GetForegroundWindow() }.0 as isize;
        let front = self.front(fg);
        let mon_of = |h: Hwnd| unsafe { MonitorFromWindow(win::h(h), MONITOR_DEFAULTTONEAREST) }.0 as isize;
        let fg_mon = if fg != 0 { mon_of(fg) } else { 0 };

        // Every top-level window, top to bottom: taskbars and the rest.
        let mut bars: Vec<(Hwnd, bool)> = Vec::new();
        let mut mons: HashMap<isize, Mon> = HashMap::new();
        for h in win::top_level_windows() {
            let class = win::class_name(h);
            match class.as_str() {
                "Shell_TrayWnd" => bars.push((h, true)),
                "Shell_SecondaryTrayWnd" => bars.push((h, false)),
                _ if self.counts(h, &class) => {
                    let m = mons.entry(mon_of(h)).or_default();
                    if unsafe { IsZoomed(win::h(h)) }.as_bool() {
                        if m.top_max.is_none() {
                            m.top_max = Some(h);
                        }
                    } else {
                        m.any_normal = true;
                    }
                }
                _ => {}
            }
        }
        // Taskbars come and go (Explorer restarted, monitor plugged in).
        self.bars.retain(|b| bars.iter().any(|(h, _)| *h == b.hwnd) && unsafe { IsWindow(win::h(b.hwnd)) }.as_bool());
        for (h, primary) in &bars {
            if !self.bars.iter().any(|b| b.hwnd == *h) {
                self.bars.push(Bar::new(*h, *primary));
            }
        }

        let peek = PEEK.with(|p| p.get());
        let swca = self.swca;
        let mut now_main = None;
        let mut changed = false;
        for i in 0..self.bars.len() {
            let (hwnd, kind, primary) = (self.bars[i].hwnd, self.bars[i].kind, self.bars[i].primary);
            if primary {
                set_view(|v| v.kind = kind);
            }
            if kind == Kind::Xaml {
                continue;
            }
            let mon = mon_of(hwnd);
            let m = mons.get(&mon);
            let pick = self.pick(front, fg, fg_mon, mon, m, peek);
            let Some(look) = self.cfg.look_at(pick.0, pick.1).cloned() else { continue };
            if primary {
                now_main = Some((pick.0 as u8, pick.1.map(|r| r as u16)));
            }
            let a = Applied::of(&look, self.blur_ok);
            let bar = &mut self.bars[i];
            let prev = bar.last;
            if prev != Some(a) {
                changed = true;
            }
            if a.state == ACCENT_NORMAL {
                if prev.map_or(true, |p| p.state != ACCENT_NORMAL) {
                    give_back(hwnd);
                }
            } else if force || prev != Some(a) {
                if let Some(f) = swca {
                    set_accent(f, hwnd, a.state, a.color);
                }
            }
            // While peeking Windows shows the sliver its own way.
            if !peek && (force || prev.map(|p| p.peek) != Some(a.peek)) {
                if let Some(b) = bar.peek_btn {
                    show_peek(b, a.peek);
                }
            }
            if kind == Kind::Mixed && (prev.map(|p| p.line) != Some(a.line) || force) {
                show_line(bar, a.line);
            }
            bar.last = Some(a);
        }
        set_view(|v| v.now = now_main);
        if changed {
            BURST.with(|b| b.set(true));
        }
    }

    /// Which look a taskbar on `mon` gets (situation, app rule), in
    /// TranslucentTB's order.
    fn pick(&mut self, front: Front, fg: Hwnd, fg_mon: isize, mon: isize, m: Option<&Mon>, peek: bool) -> (usize, Option<usize>) {
        // A switched-off situation is skipped: show what really applies.
        if let Some(p) = self.preview {
            if p.0 == 0 || p.1.is_some() || self.cfg.look(p.0).on {
                return p;
            }
        }
        let c = self.cfg.clone();
        if c.battery.on && self.battery {
            return (6, None);
        }
        if c.task_view.on && front == Front::TaskView {
            return (5, None);
        }
        if peek {
            return (0, None);
        }
        let here = fg_mon == mon;
        if c.start.on && front == Front::Start && here {
            return (3, None);
        }
        if c.search.on && front == Front::Search && here {
            return (4, None);
        }
        let top_max = m.and_then(|m| m.top_max);
        if c.maximized.on {
            if let Some(h) = top_max {
                return (2, self.rule_for(&c.maximized.rules, h));
            }
        }
        if c.visible.on && m.is_some_and(|m| m.any_normal || m.top_max.is_some()) {
            if top_max.is_none() && here && front == Front::Other {
                if let Some(r) = self.rule_for(&c.visible.rules, fg) {
                    return (1, Some(r));
                }
            }
            return (1, None);
        }
        (0, None)
    }

    /// When to wake up next (ms).
    fn timeout(&self) -> u32 {
        let now = Instant::now();
        let mut at = self.next_safety;
        if DIRTY.with(|d| d.get()) {
            at = at.min(self.last_eval + COALESCE);
        }
        if let Some(b) = self.bursts.first() {
            at = at.min(*b);
        }
        at.saturating_duration_since(now).as_millis().min(10_000) as u32
    }

    fn step(&mut self) {
        let now = Instant::now();
        if self.take_ctrl() {
            DIRTY.with(|d| d.set(true));
            BURST.with(|b| b.set(true));
            // A look being edited shows at once, every frame of it.
            for b in &mut self.bars {
                b.last = None;
            }
        }
        if BURST.with(|b| b.replace(false)) {
            self.bursts = BURST_AT.iter().map(|ms| now + Duration::from_millis(*ms)).collect();
        }
        let due_burst = self.bursts.first().is_some_and(|b| *b <= now);
        if due_burst {
            self.bursts.retain(|b| *b > now);
        }
        let dirty = DIRTY.with(|d| d.get()) && now >= self.last_eval + COALESCE;
        let safety = now >= self.next_safety;
        if dirty || due_burst || safety {
            DIRTY.with(|d| d.set(false));
            self.eval(due_burst || safety);
            if safety {
                self.next_safety = now + SAFETY;
            }
        }
    }
}

fn run(tx: std::sync::mpsc::Sender<u32>) {
    unsafe {
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_NOREMOVE);
        let _ = tx.send(GetCurrentThreadId());
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        let class = w!("aobs.taskbar");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        // Top-level (not message-only): broadcasts like TaskbarCreated reach it.
        let wnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("aobs taskbar"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance(),
            None,
        )
        .ok();
        let ranges = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_PEEKSTART, EVENT_SYSTEM_PEEKEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_REORDER, EVENT_OBJECT_REORDER),
            (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ];
        let hooks: Vec<HWINEVENTHOOK> = ranges
            .iter()
            .map(|&(a, b)| SetWinEventHook(a, b, HMODULE::default(), Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT))
            .filter(|h| !h.0.is_null())
            .collect();
        let b = build();
        let now = Instant::now();
        let mut e = Engine {
            swca: swca(),
            cfg: TaskbarCfg::default(),
            preview: None,
            gen: 0,
            bars: Vec::new(),
            own_pid: std::process::id(),
            exes: HashMap::new(),
            exes_at: now,
            battery: power_saver(),
            battery_at: now,
            // Windows 11 dropped the blur (back in 22000.282 for a while).
            blur_ok: b < 22000,
            last_eval: now - COALESCE,
            bursts: Vec::new(),
            next_safety: now,
        };
        crate::applog::line(&format!("taskbar: on (build {b})"));
        'outer: loop {
            e.step();
            let t = e.timeout();
            let _ = MsgWaitForMultipleObjectsEx(None, t, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'outer;
                }
                if msg.hwnd.0.is_null() && msg.message == WM_APP {
                    continue; // settings changed: `step` picks them up
                }
                DispatchMessageW(&msg);
            }
        }
        for h in hooks {
            let _ = UnhookWinEvent(h);
        }
        for b in &mut e.bars {
            b.restore();
        }
        if let Some(wnd) = wnd {
            let _ = DestroyWindow(wnd);
        }
        set_view(|v| v.now = None);
        crate::applog::line("taskbar: off");
    }
}

// -------------------------------------------------------- TranslucentTB --

pub(crate) fn process_pids(exe: &str) -> Vec<u32> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            if String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case(exe) {
                out.push(e.th32ProcessID);
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// TranslucentTB's package folder (Store / winget install), looked up once.
fn ttb_package() -> Option<std::path::PathBuf> {
    static P: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    P.get_or_init(find_ttb_package).clone()
}

fn find_ttb_package() -> Option<std::path::PathBuf> {
    let base = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Packages");
    std::fs::read_dir(base).ok()?.flatten().map(|e| e.path()).find(|p| {
        p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_lowercase().contains("translucenttb"))
    })
}

/// Close TranslucentTB (it would fight over the taskbar) and take it out of
/// autostart. Off the calling thread: it may take a couple of seconds.
pub fn close_ttb() {
    let _ = std::thread::Builder::new().name("aobs-ttb-close".into()).spawn(|| {
        // Its startup task: State 1 = turned off by the user.
        if let Some(pkg) = ttb_package().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string())) {
            let key = format!("Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\SystemAppData\\{pkg}\\TranslucentTB");
            let key = windows::core::HSTRING::from(key);
            let one: u32 = 1;
            unsafe {
                let _ = RegSetKeyValueW(HKEY_CURRENT_USER, &key, w!("State"), REG_DWORD.0, Some(&one as *const u32 as *const c_void), 4);
            }
        }
        let pids = process_pids("translucenttb.exe");
        // Politely first: its windows get WM_CLOSE.
        for h in win::top_level_windows() {
            if pids.contains(&win::window_pid(h)) {
                unsafe {
                    let _ = PostMessageW(win::h(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        for pid in pids {
            unsafe {
                let Ok(p) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) else { continue };
                if WaitForSingleObject(p, 2500).0 != 0 {
                    let _ = TerminateProcess(p, 0);
                }
                let _ = CloseHandle(p);
            }
        }
        crate::applog::line("taskbar: closed TranslucentTB");
        refresh_view();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_round_trip() {
        assert_eq!(parse_color("#00000000"), [0, 0, 0, 0]);
        assert_eq!(parse_color("#FF8000"), [255, 128, 0, 255]);
        assert_eq!(parse_color("#f80c"), [255, 136, 0, 204]);
        assert_eq!(format_color([1, 2, 3, 4]), "#01020304");
        assert_eq!(parse_color(&format_color([10, 200, 30, 128])), [10, 200, 30, 128]);
    }

    #[test]
    fn applied_color_is_abgr() {
        let l = TbLook { accent: "acrylic".into(), color: "#11223344".into(), ..Default::default() };
        assert_eq!(Applied::of(&l, true).color, 0x44332211);
        let l = TbLook { accent: "clear".into(), color: "#11223344".into(), ..Default::default() };
        assert_eq!(Applied::of(&l, true).color, 0);
        let l = TbLook { accent: "blur".into(), color: "#FF8000FF".into(), ..Default::default() };
        assert_eq!(Applied::of(&l, true).color, 0);
        assert_eq!(Applied::of(&l, false).color, 0x01000000); // acrylic stand-in, no tint
        let l = TbLook { accent: "acrylic".into(), color: "#11223300".into(), ..Default::default() };
        assert_eq!(Applied::of(&l, true).color >> 24, 1);
        let l = TbLook { accent: "blur".into(), ..Default::default() };
        assert_eq!(Applied::of(&l, false).state, ACCENT_ACRYLIC);
    }
}
