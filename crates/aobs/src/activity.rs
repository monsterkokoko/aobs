//! Is a call or a stream going on?
//!
//! Windows 10 has no "the screen is being captured" signal (that only came in
//! Windows 11), so we use the next best thing:
//!   * some app is using the microphone right now — screen sharing almost
//!     always happens in a call (Discord, Telegram, Zoom, Teams, Meet…);
//!     Windows records live mic use per app in the privacy consent store;
//!   * or a streaming/recording app (OBS…) is running.
//! Apps that hold the mic open all the time (voice changers) are ignored.

use std::collections::{HashMap, HashSet};

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
    KEY_NOTIFY, KEY_READ, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME, RRF_RT_REG_QWORD,
};
use windows::Win32::System::Threading::{
    CreateEventW, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject, INFINITE, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::win;

const MIC: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone");

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn subkeys(key: HKEY) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = [0u16; 512];
    for i in 0.. {
        let mut len = buf.len() as u32;
        let r = unsafe {
            RegEnumKeyExW(key, i, PWSTR(buf.as_mut_ptr()), &mut len, None, PWSTR::null(), None, None)
        };
        if r != ERROR_SUCCESS {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
    }
    out
}

fn qword(key: HKEY, sub: &str, value: PCWSTR) -> Option<u64> {
    let sub = wide(sub);
    let mut v: u64 = 0;
    let mut size = 8u32;
    let r = unsafe {
        RegGetValueW(
            key,
            PCWSTR(sub.as_ptr()),
            value,
            RRF_RT_REG_QWORD,
            None,
            Some(&mut v as *mut _ as *mut _),
            Some(&mut size),
        )
    };
    (r == ERROR_SUCCESS).then_some(v)
}

/// When Windows last booted, as a FILETIME (100 ns ticks since 1601, UTC).
fn boot_filetime() -> u64 {
    unsafe {
        let ft = GetSystemTimeAsFileTime();
        let now = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
        now.saturating_sub(GetTickCount64() * 10_000)
    }
}

/// Mic in use right now by an app whose exe (or package) isn't ignored.
///
/// The consent store is not trustworthy on its own: an app that crashes
/// while holding the mic never writes `LastUsedTimeStop`, and that entry then
/// says "in use" forever (seen: a Discord build from 2024, long uninstalled).
/// A capture can't outlive a reboot, so anything started before boot is stale.
fn in_use(key: HKEY, sub: &str, name: &str, ignore: &HashSet<String>, boot: u64) -> bool {
    let start = qword(key, sub, w!("LastUsedTimeStart")).unwrap_or(0);
    let stop = qword(key, sub, w!("LastUsedTimeStop")).unwrap_or(1);
    start > boot && stop == 0 && !ignore.contains(&name.to_lowercase())
}

/// Is a process with exactly this image path running? Cheap: full paths are
/// only queried for processes whose file name already matches.
fn path_running(path: &str) -> bool {
    let path = path.to_lowercase();
    let exe = path.rsplit('\\').next().unwrap_or(&path).to_string();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return true };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok && !found {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            if String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase() == exe {
                if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) {
                    let mut buf = [0u16; 1024];
                    let mut n = buf.len() as u32;
                    if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok() {
                        found = String::from_utf16_lossy(&buf[..n as usize]).to_lowercase() == path;
                    }
                    let _ = CloseHandle(h);
                }
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

pub fn mic_in_use(ignore: &HashSet<String>) -> bool {
    let boot = boot_filetime();
    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, MIC, 0, KEY_READ, &mut root) != ERROR_SUCCESS {
            return false;
        }
        let mut found = false;
        for name in subkeys(root) {
            if name == "NonPackaged" {
                let mut np = HKEY::default();
                let path = wide("NonPackaged");
                if RegOpenKeyExW(root, PCWSTR(path.as_ptr()), 0, KEY_READ, &mut np) == ERROR_SUCCESS {
                    for app in subkeys(np) {
                        // "C:#Program Files#Discord#Discord.exe" → "discord.exe"
                        let exe = app.rsplit('#').next().unwrap_or(&app).to_string();
                        // Also catches a crash within this boot: the exact
                        // exe that took the mic has to still be running.
                        if in_use(np, &app, &exe, ignore, boot) && path_running(&app.replace('#', "\\")) {
                            found = true;
                            break;
                        }
                    }
                    let _ = RegCloseKey(np);
                }
            } else if in_use(root, &name, &name, ignore, boot) {
                found = true;
            }
            if found {
                break;
            }
        }
        let _ = RegCloseKey(root);
        found
    }
}

/// Calls `on_change` whenever any app starts or stops using the mic (Windows
/// updates the consent store at that moment). Blocks on a kernel event in its
/// own thread — no polling, so sleeping costs nothing.
pub fn watch_mic(on_change: impl Fn() + Send + 'static) {
    std::thread::spawn(move || unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, MIC, 0, KEY_READ | KEY_NOTIFY, &mut key) != ERROR_SUCCESS {
            return;
        }
        let Ok(event) = CreateEventW(None, false, false, PCWSTR::null()) else { return };
        loop {
            if RegNotifyChangeKeyValue(key, true, REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_CHANGE_NAME, event, true)
                != ERROR_SUCCESS
            {
                return;
            }
            WaitForSingleObject(event, INFINITE);
            // Apps write several values in a burst; let it settle.
            std::thread::sleep(std::time::Duration::from_millis(30));
            on_change();
        }
    });
}

/// Is one of these apps running? Looked up through top-level windows (every
/// streaming app has one, even when hidden in the tray) with a pid → name
/// cache: ~0.3 ms, versus ~15 ms for a full process snapshot.
pub fn any_app_running(names: &HashSet<String>, cache: &mut HashMap<u32, bool>) -> bool {
    if names.is_empty() {
        return false;
    }
    win::top_level_windows().into_iter().any(|hwnd| {
        let pid = win::window_pid(hwnd);
        *cache
            .entry(pid)
            .or_insert_with(|| win::process_name(pid).is_some_and(|n| names.contains(&n)))
    })
}
