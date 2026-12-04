//! Start with Windows: the aobs value under HKCU\...\Run. The registry is
//! the only record of it, so the switch always shows what Windows will do.

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("aobs");

fn command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\"", exe.display()))
}

/// The command Windows runs at sign-in, if any.
fn current() -> Option<String> {
    unsafe {
        let mut len = 0u32;
        if RegGetValueW(HKEY_CURRENT_USER, KEY, NAME, RRF_RT_REG_SZ, None, None, Some(&mut len)) != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
        let mut len = (buf.len() * 2) as u32;
        if RegGetValueW(
            HKEY_CURRENT_USER,
            KEY,
            NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        ) != ERROR_SUCCESS
        {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

pub fn is_on() -> bool {
    current().is_some()
}

/// Switch it; returns what the registry says afterwards.
pub fn set(on: bool) -> bool {
    unsafe {
        if on {
            if let Some(cmd) = command() {
                let data = HSTRING::from(cmd);
                let bytes = (data.len() + 1) * 2;
                let _ = RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    KEY,
                    NAME,
                    REG_SZ.0,
                    Some(data.as_ptr().cast()),
                    bytes as u32,
                );
            }
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, NAME);
        }
    }
    is_on()
}

/// On start: the exe the entry points at was moved or deleted — point it at
/// this one, so the switch doesn't show "on" while nothing would start.
pub fn repair() {
    let Some(cmd) = current() else { return };
    let path = cmd.trim().trim_matches('"');
    if !std::path::Path::new(path).exists() {
        set(true);
    }
}
