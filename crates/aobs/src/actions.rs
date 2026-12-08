//! What a key or mouse button can do besides sending keys: start a
//! program, open a site, type text, play a macro. They run on a thread of
//! their own: the key hook must never wait (every key in the system waits
//! for it), and a macro goes on for a while.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::config::Macro;

#[derive(Clone, Debug, PartialEq)]
pub enum Extra {
    /// A program, file or folder.
    Run(String),
    Url(String),
    Text(String),
    Macro(Macro),
}

impl Extra {
    /// From a remap's `act` ("run:…", "url:…", "text:…", "macro:<name>").
    pub fn of(act: &str, macros: &[Macro]) -> Option<Extra> {
        let (kind, v) = act.split_once(':')?;
        if v.is_empty() {
            return None;
        }
        Some(match kind {
            "run" => Extra::Run(v.into()),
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
                Extra::Run(p) => shell_open(p),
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

fn shell_open(target: &str) {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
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

/// Ask which program (or file) a key starts: the system's open dialog.
pub fn pick_file(owner: windows::Win32::Foundation::HWND) -> Option<String> {
    open_file(owner, "Что запускать", &[("Программы", "*.exe;*.lnk;*.bat;*.cmd;*.url"), ("Все файлы", "*.*")])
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
    let word = match (presses % 10, presses % 100) {
        (1, n) if n != 11 => "нажатие",
        (2..=4, n) if !(12..=14).contains(&n) => "нажатия",
        _ => "нажатий",
    };
    format!("{presses} {word} · {:.1} с", ms as f32 / 1000.0).replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extras_parse() {
        let m = Macro { name: "A".into(), steps: vec![(0x41, false, 0), (0x41, true, 100)], repeat: "once".into() };
        assert_eq!(Extra::of("run:C:\\x.exe", &[]), Some(Extra::Run("C:\\x.exe".into())));
        assert_eq!(Extra::of("text:", &[]), None);
        assert_eq!(Extra::of("macro:A", std::slice::from_ref(&m)), Some(Extra::Macro(m.clone())));
        assert_eq!(Extra::of("macro:B", std::slice::from_ref(&m)), None);
        assert_eq!(Extra::of("dpi:up", &[]), None);
        assert_eq!(full_url("ya.ru"), "https://ya.ru");
        assert_eq!(full_url("http://x"), "http://x");
        assert_eq!(macro_summary(&m), "1 нажатие · 0,1 с");
    }
}
