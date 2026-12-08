//! `aobs.log` next to the config: how each run started (which exe, did the
//! settings read, how many profiles, is the key hook up) and when the key
//! hook was put back. Enough to tell afterwards why a bind didn't work.

use std::io::Write;

/// Past this the log starts over (the last run is what matters).
const MAX: u64 = 256 * 1024;

pub fn path() -> std::path::PathBuf {
    crate::config::path().with_file_name("aobs.log")
}

fn stamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

pub fn line(text: &str) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let fresh = std::fs::metadata(&p).is_ok_and(|m| m.len() > MAX);
    let f = std::fs::OpenOptions::new().create(true).write(true).append(!fresh).truncate(fresh).open(&p);
    if let Ok(mut f) = f {
        let _ = writeln!(f, "{} {text}", stamp());
    }
}
