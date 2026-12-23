//! What a key or mouse button can do besides sending keys: start a
//! program, open a site, type text, play a macro. They run on a thread of
//! their own: the key hook must never wait (every key in the system waits
//! for it), and a macro goes on for a while.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;

use crate::config::{Macro, Remap};

#[derive(Clone, Debug, PartialEq)]
pub enum Extra {
    /// A program, file or folder; what to do when its window is already in
    /// front (`Remap::focused`).
    Run(String, Focused),
    Url(String),
    Text(String),
    Macro(Macro),
}

/// A program's bind pressed while its window is in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Focused {
    #[default]
    Nothing,
    Minimize,
    /// As its window's cross does.
    Close,
    /// To the next monitor (left to right, round).
    Move,
}

impl Focused {
    pub fn of(id: &str) -> Self {
        match id {
            "min" => Focused::Minimize,
            "close" => Focused::Close,
            "move" => Focused::Move,
            _ => Focused::Nothing,
        }
    }
}

impl Extra {
    /// From a remap's `act` ("run:…", "url:…", "text:…", "macro:<name>").
    pub fn of(r: &Remap, macros: &[Macro]) -> Option<Extra> {
        let (kind, v) = r.act.split_once(':')?;
        if v.is_empty() {
            return None;
        }
        Some(match kind {
            "run" => Extra::Run(v.into(), Focused::of(&r.focused)),
            "url" => Extra::Url(v.into()),
            "text" => Extra::Text(v.into()),
            "macro" => Extra::Macro(macros.iter().find(|m| m.name == v)?.clone()),
            _ => return None,
        })
    }
}

enum Job {
    /// Key / button `from` went down.
    Press(u32, Arc<Extra>),
    /// …and up.
    Release(u32),
}

static TX: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();

fn send(j: Job) {
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new().name("aobs-actions".into()).spawn(move || worker(rx));
        Mutex::new(tx)
    });
    if let Ok(tx) = tx.lock() {
        let _ = tx.send(j);
    }
}

/// `from` went down: do `e`.
pub fn press(from: u32, e: Arc<Extra>) {
    send(Job::Press(from, e));
}

/// `from` went up (ends a macro that repeats while held).
pub fn release(from: u32) {
    send(Job::Release(from));
}

/// A macro going on.
struct Play {
    from: u32,
    m: Macro,
    at: usize,
    next: Instant,
    /// Keys it holds down now (let go when it stops).
    held: Vec<u16>,
}

impl Play {
    fn stop(self) {
        for vk in self.held.into_iter().rev() {
            crate::mediakeys::send_key(vk, true);
        }
    }
}

fn worker(rx: mpsc::Receiver<Job>) {
    let mut play: Option<Play> = None;
    loop {
        let job = match &play {
            Some(p) => match rx.recv_timeout(p.next.saturating_duration_since(Instant::now())) {
                Ok(j) => Some(j),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match rx.recv() {
                Ok(j) => Some(j),
                Err(_) => return,
            },
        };
        match job {
            Some(Job::Press(from, e)) => match &*e {
                Extra::Run(p, focused) => {
                    // Already open: its window comes to the front instead,
                    // or, if it's there already, does what was chosen.
                    match running_window(p) {
                        Some(w) => match in_front_of(w) {
                            Some(fg) => match focused {
                                Focused::Nothing => {}
                                Focused::Minimize => minimize(fg),
                                Focused::Close => close(fg),
                                Focused::Move => to_next_monitor(fg),
                            },
                            None => show_window(w),
                        },
                        None => shell_open(p),
                    }
                }
                Extra::Url(u) => shell_open(&full_url(u)),
                Extra::Text(t) => crate::mediakeys::type_text(t),
                Extra::Macro(m) => {
                    let again = play.as_ref().is_some_and(|p| p.from == from && p.m.repeat == "toggle");
                    if let Some(p) = play.take() {
                        p.stop();
                    }
                    if !again && !m.steps.is_empty() {
                        play = Some(Play { from, m: m.clone(), at: 0, next: Instant::now(), held: Vec::new() });
                    }
                }
            },
            Some(Job::Release(from)) => {
                if play.as_ref().is_some_and(|p| p.from == from && p.m.repeat == "hold") {
                    if let Some(p) = play.take() {
                        p.stop();
                    }
                }
            }
            None => {
                if let Some(mut p) = play.take() {
                    if step(&mut p) {
                        play = Some(p);
                    } else {
                        p.stop();
                    }
                }
            }
        }
    }
}

/// The steps that are due; false when the macro is over.
fn step(p: &mut Play) -> bool {
    while p.at < p.m.steps.len() {
        let (vk, up, _) = p.m.steps[p.at];
        crate::mediakeys::send_key(vk, up);
        if up {
            p.held.retain(|&k| k != vk);
        } else if !p.held.contains(&vk) {
            p.held.push(vk);
        }
        p.at += 1;
        match p.m.steps.get(p.at) {
            Some(&(_, _, ms)) if ms > 0 => {
                p.next = Instant::now() + Duration::from_millis(ms as u64);
                return true;
            }
            Some(_) => {}
            None => break,
        }
    }
    if p.m.repeat == "once" || p.m.repeat.is_empty() {
        return false;
    }
    // Round again, after a short breath (a macro with no pauses can't
    // flood the system).
    p.at = 0;
    p.next = Instant::now() + Duration::from_millis(p.m.steps[0].2.max(30) as u64);
    true
}

/// "example.com" → "https://example.com".
pub fn full_url(u: &str) -> String {
    let u = u.trim();
    if u.contains("://") || u.starts_with("mailto:") {
        u.into()
    } else {
        format!("https://{u}")
    }
}

pub(crate) fn shell_open(target: &str) {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    // As admin, what a bind opens would be admin too: open it as Explorer would.
    if crate::admin::elevated() && crate::admin::open_plain(target) {
        return;
    }
    let t = HSTRING::from(target);
    // The program starts in its own folder (some look for files there).
    let dir = std::path::Path::new(target).parent().filter(|d| d.is_dir()).map(|d| HSTRING::from(d.as_os_str()));
    unsafe {
        ShellExecuteW(
            None,
            &HSTRING::from("open"),
            &t,
            PCWSTR::null(),
            dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            SW_SHOWNORMAL,
        );
    }
}

/// The open window of the program `target` starts (an .exe, or a
/// shortcut to one).
fn running_window(target: &str) -> Option<isize> {
    let lower = target.to_ascii_lowercase();
    let exe = if lower.ends_with(".exe") {
        target.to_string()
    } else if lower.ends_with(".lnk") {
        shortcut_target(target).filter(|t| t.to_ascii_lowercase().ends_with(".exe"))?
    } else {
        return None;
    };
    crate::apps::window_of(&exe)
}

fn show_window(w: isize) {
    crate::win::switch_to(w);
}

/// The window in front belongs to the same program as `w` (a program may
/// have several windows): that one, unless it's minimized.
fn in_front_of(w: isize) -> Option<isize> {
    let fg = crate::win::foreground();
    (fg != 0 && !crate::win::is_iconic(fg) && crate::win::window_pid(fg) == crate::win::window_pid(w)).then_some(fg)
}

/// Minimize `w` the way a click on its taskbar button does: the window
/// minimizes itself, and the front goes to the window under it.
fn minimize(w: isize) {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SC_MINIMIZE, WM_SYSCOMMAND};
    let pid = crate::win::window_pid(w);
    unsafe {
        let _ = PostMessageW(crate::win::h(w), WM_SYSCOMMAND, WPARAM(SC_MINIMIZE as usize), LPARAM(0));
    }
    // Some programs keep the front while minimized (keys still go to them,
    // their taskbar button stays lit): it's handed on then.
    for _ in 0..25 {
        std::thread::sleep(Duration::from_millis(20));
        if crate::win::is_iconic(w) {
            break;
        }
    }
    let fg = crate::win::foreground();
    if fg == 0 || crate::win::window_pid(fg) == pid {
        if let Some(next) = crate::apps::next_in_front(pid) {
            crate::win::switch_to(next);
        }
    }
}

/// Close `w` the way its cross does (a program may keep running in the
/// tray then, as it chooses).
fn close(w: isize) {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SC_CLOSE, WM_SYSCOMMAND};
    unsafe {
        let _ = PostMessageW(crate::win::h(w), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0));
    }
}

/// Whole monitor and its work area (without the taskbar), screen px.
type Mon = (RECT, RECT);

fn monitors() -> Vec<Mon> {
    use windows::Win32::Foundation::{BOOL, LPARAM};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
    unsafe extern "system" fn each(hm: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let out = &mut *(data.0 as *mut Vec<Mon>);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(hm, &mut mi).as_bool() {
            out.push((mi.rcMonitor, mi.rcWork));
        }
        BOOL(1)
    }
    let mut v: Vec<Mon> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(each), LPARAM(&mut v as *mut Vec<Mon> as isize));
    }
    v.sort_by_key(|m| (m.0.left, m.0.top));
    v
}

/// The monitor after the one with `r` in it (left to right, round); its
/// index. None with a single monitor.
fn next_monitor(mons: &[Mon], r: &RECT) -> Option<(usize, usize)> {
    if mons.len() < 2 {
        return None;
    }
    let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let inside = |m: &RECT| cx >= m.left && cx < m.right && cy >= m.top && cy < m.bottom;
    let i = mons.iter().position(|m| inside(&m.0)).unwrap_or(0);
    Some((i, (i + 1) % mons.len()))
}

/// `r` (on area `from`) at the same place on area `to`, proportionally; no
/// bigger than `to`.
fn carry(r: &RECT, from: &RECT, to: &RECT) -> RECT {
    let (fw, fh) = ((from.right - from.left).max(1), (from.bottom - from.top).max(1));
    let (tw, th) = (to.right - to.left, to.bottom - to.top);
    let (w, h) = ((r.right - r.left).min(tw), (r.bottom - r.top).min(th));
    let x = to.left + ((r.left - from.left) as i64 * tw as i64 / fw as i64) as i32;
    let y = to.top + ((r.top - from.top) as i64 * th as i64 / fh as i64) as i32;
    let x = x.clamp(to.left, to.right - w);
    let y = y.clamp(to.top, to.bottom - h);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// Move `w` to the next monitor, keeping it as it is: maximized stays
/// maximized there, full screen fills the other screen, a normal window
/// lands at the same spot.
fn to_next_monitor(w: isize) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, GetWindowRect, SetWindowPlacement, SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_NOZORDER,
        SW_SHOWMAXIMIZED, SW_SHOWNORMAL, WINDOWPLACEMENT,
    };
    let hw = crate::win::h(w);
    let mons = monitors();
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hw, &mut wr).is_err() {
            return;
        }
        let Some((i, j)) = next_monitor(&mons, &wr) else { return };
        let (cur, next) = (mons[i], mons[j]);
        let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        if GetWindowPlacement(hw, &mut wp).is_ok() && wp.showCmd == SW_SHOWMAXIMIZED.0 as u32 {
            // The normal place is in workspace coordinates (the primary
            // monitor's work area is 0,0): to the screen and back.
            let prim = mons.iter().find(|m| m.0.left == 0 && m.0.top == 0).copied().unwrap_or(cur);
            let (ox, oy) = (prim.1.left - prim.0.left, prim.1.top - prim.0.top);
            let n = wp.rcNormalPosition;
            let n = RECT { left: n.left + ox, top: n.top + oy, right: n.right + ox, bottom: n.bottom + oy };
            let t = carry(&n, &cur.1, &next.1);
            wp.rcNormalPosition = RECT { left: t.left - ox, top: t.top - oy, right: t.right - ox, bottom: t.bottom - oy };
            wp.ptMaxPosition = POINT { x: -1, y: -1 };
            wp.flags = Default::default();
            // A maximized window isn't moved by a new normal place alone (it
            // stays, and comes back on the other monitor later): it's
            // restored there first, then maximized on that monitor.
            wp.showCmd = SW_SHOWNORMAL.0 as u32;
            let _ = SetWindowPlacement(hw, &wp);
            let _ = ShowWindow(hw, SW_SHOWMAXIMIZED);
            return;
        }
        // Full screen (a game, a video): the whole other screen.
        let t = if wr == cur.0 { next.0 } else { carry(&wr, &cur.1, &next.1) };
        let _ = SetWindowPos(hw, None, t.left, t.top, t.right - t.left, t.bottom - t.top, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Where a shortcut (.lnk) points.
pub(crate) fn shortcut_target(lnk: &str) -> Option<String> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    unsafe {
        // This thread stays in its apartment for the next time.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(lnk), STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        (n > 0).then(|| String::from_utf16_lossy(&buf[..n]))
    }
}

/// Ask which program (or file) a key starts: the system's open dialog.
pub fn pick_file(owner: windows::Win32::Foundation::HWND) -> Option<String> {
    use crate::i18n::tr;
    open_file(owner, tr("Что запускать"), &[(tr("Программы"), "*.exe;*.lnk;*.bat;*.cmd;*.url"), (tr("Все файлы"), "*.*")])
}

/// The system's open dialog: a file's path.
pub fn open_file(owner: windows::Win32::Foundation::HWND, title: &str, types: &[(&str, &str)]) -> Option<String> {
    file_dialog(owner, title, None, types)
}

/// The system's save dialog (suggesting `name`): where to save.
pub fn save_file(owner: windows::Win32::Foundation::HWND, title: &str, name: &str, types: &[(&str, &str)]) -> Option<String> {
    file_dialog(owner, title, Some(name), types)
}

/// `save`: the save dialog with this file name.
fn file_dialog(owner: windows::Win32::Foundation::HWND, title: &str, save: Option<&str>, types: &[(&str, &str)]) -> Option<String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{FileOpenDialog, FileSaveDialog, IFileDialog, SIGDN_FILESYSPATH};
    unsafe {
        // The dialog wants a single-threaded apartment; this thread may
        // already be in the other kind, then it's left as is.
        let inited = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let out = (|| {
            let d: IFileDialog = match save {
                Some(_) => CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?,
                None => CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?,
            };
            let _ = d.SetTitle(&HSTRING::from(title));
            let names: Vec<(HSTRING, HSTRING)> = types.iter().map(|t| (HSTRING::from(t.0), HSTRING::from(t.1))).collect();
            let specs: Vec<COMDLG_FILTERSPEC> =
                names.iter().map(|(n, s)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(s.as_ptr()) }).collect();
            let _ = d.SetFileTypes(&specs);
            if let Some(name) = save {
                let _ = d.SetFileName(&HSTRING::from(name));
                if let Some(ext) = types.first().and_then(|t| t.1.strip_prefix("*.")) {
                    let _ = d.SetDefaultExtension(&HSTRING::from(ext));
                }
            }
            d.Show(owner).ok()?;
            let item = d.GetResult().ok()?;
            let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        })();
        if inited {
            CoUninitialize();
        }
        out
    }
}

/// What a step list amounts to, for the settings ("12 нажатий · 1,4 с").
pub fn macro_summary(m: &Macro) -> String {
    let presses = m.steps.iter().filter(|s| !s.1).count();
    let ms: u32 = m.steps.iter().map(|s| s.2).sum();
    let word = crate::i18n::plural(presses, "нажатие", "нажатия", "нажатий");
    let secs = format!("{:.1}", ms as f32 / 1000.0);
    let secs = if crate::i18n::get() == crate::i18n::Lang::En { secs } else { secs.replace('.', ",") };
    tf!("{} {} · {} с", presses, word, secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extras_parse() {
        let m = Macro { name: "A".into(), steps: vec![(0x41, false, 0), (0x41, true, 100)], repeat: "once".into() };
        let r = |act: &str| Remap { act: act.into(), ..Default::default() };
        assert_eq!(Extra::of(&r("run:C:\\x.exe"), &[]), Some(Extra::Run("C:\\x.exe".into(), Focused::Nothing)));
        let mv = Remap { focused: "move".into(), ..r("run:C:\\x.exe") };
        assert_eq!(Extra::of(&mv, &[]), Some(Extra::Run("C:\\x.exe".into(), Focused::Move)));
        let cl = Remap { focused: "close".into(), ..r("run:C:\\x.exe") };
        assert_eq!(Extra::of(&cl, &[]), Some(Extra::Run("C:\\x.exe".into(), Focused::Close)));
        assert_eq!(Extra::of(&r("text:"), &[]), None);
        assert_eq!(Extra::of(&r("macro:A"), std::slice::from_ref(&m)), Some(Extra::Macro(m.clone())));
        assert_eq!(Extra::of(&r("macro:B"), std::slice::from_ref(&m)), None);
        assert_eq!(Extra::of(&r("dpi:up"), &[]), None);
        assert_eq!(full_url("ya.ru"), "https://ya.ru");
        assert_eq!(full_url("http://x"), "http://x");
        assert_eq!(macro_summary(&m), "1 нажатие · 0,1 с"); // no-i18n
    }

    #[test]
    fn next_monitor_and_carry() {
        let rc = |l, t, r, b| RECT { left: l, top: t, right: r, bottom: b };
        let a = (rc(0, 0, 1920, 1080), rc(0, 0, 1920, 1040));
        let b = (rc(1920, 0, 4480, 1440), rc(1920, 0, 4480, 1400));
        assert_eq!(next_monitor(&[a], &rc(0, 0, 100, 100)), None);
        assert_eq!(next_monitor(&[a, b], &rc(100, 100, 500, 500)), Some((0, 1)));
        assert_eq!(next_monitor(&[a, b], &rc(2000, 100, 2500, 500)), Some((1, 0)));
        // Half way across stays half way; too big shrinks to fit.
        assert_eq!(carry(&rc(960, 0, 1160, 100), &a.1, &b.1), rc(3200, 0, 3400, 100));
        assert_eq!(carry(&rc(0, 0, 3000, 2000), &b.1, &a.1), rc(0, 0, 1920, 1040));
    }
}
