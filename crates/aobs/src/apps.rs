//! Which apps have windows open, with friendly names and icons.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::mpsc;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::SHDefExtractIconW;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, EnumWindows, GetIconInfo, GetWindow, GetWindowLongPtrW, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE, GW_OWNER, HICON, ICONINFO, WS_EX_TOOLWINDOW,
};

#[derive(Clone, Debug)]
pub struct AppInfo {
    /// Lower-case file name, e.g. "telegram.exe".
    pub exe: String,
    pub path: Option<String>,
    pub name: String,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(handle);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

pub fn exe_of(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_lowercase()
}

/// Top-level windows, front to back.
fn top_windows() -> Vec<HWND> {
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        let v = &mut *(lp.0 as *mut Vec<HWND>);
        v.push(hwnd);
        true.into()
    }
    let mut wins: Vec<HWND> = Vec::with_capacity(256);
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut wins as *mut _ as isize));
    }
    wins
}

/// A normal app window: visible, titled, not owned, not a tool window, not
/// cloaked (another desktop, a suspended UWP app).
fn is_app_window(hw: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hw).as_bool() || GetWindowTextLengthW(hw) == 0 {
            return false;
        }
        if GetWindow(hw, GW_OWNER).is_ok_and(|o| !o.0.is_null()) {
            return false;
        }
        if GetWindowLongPtrW(hw, GWL_EXSTYLE) & WS_EX_TOOLWINDOW.0 as isize != 0 {
            return false;
        }
        let mut cloaked = 0u32;
        !(DwmGetWindowAttribute(hw, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut c_void, 4).is_ok() && cloaked != 0)
    }
}

/// The front-most app window that isn't minimized and isn't of process
/// `pid`: the one a minimized window hands the front to.
pub fn next_in_front(pid: u32) -> Option<isize> {
    let own = std::process::id();
    top_windows().into_iter().filter(|&hw| is_app_window(hw) && unsafe { !IsIconic(hw).as_bool() }).find_map(|hw| {
        let mut p = 0u32;
        unsafe { GetWindowThreadProcessId(hw, Some(&mut p)) };
        (p != 0 && p != pid && p != own).then_some(hw.0 as isize)
    })
}

/// The front-most window of the program at `exe_path` (full path), if it
/// has one open.
pub fn window_of(exe_path: &str) -> Option<isize> {
    let own = std::process::id();
    top_windows().into_iter().filter(|&hw| is_app_window(hw)).find_map(|hw| {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hw, Some(&mut pid)) };
        (pid != 0 && pid != own && process_path(pid).is_some_and(|p| p.eq_ignore_ascii_case(exe_path))).then_some(hw.0 as isize)
    })
}

/// Apps with at least one normal, visible top-level window.
pub fn running() -> Vec<AppInfo> {
    let own = std::process::id();
    let mut seen: HashMap<u32, ()> = HashMap::new();
    let mut by_exe: HashMap<String, AppInfo> = HashMap::new();
    for hw in top_windows() {
        unsafe {
            if !is_app_window(hw) {
                continue;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hw, Some(&mut pid));
            if pid == 0 || pid == own || seen.insert(pid, ()).is_some() {
                continue;
            }
            let Some(path) = process_path(pid) else { continue };
            let exe = exe_of(&path);
            if SKIP.contains(&exe.as_str()) || by_exe.contains_key(&exe) {
                continue;
            }
            let name = display_name(&path).unwrap_or_else(|| pretty_exe(&exe));
            by_exe.insert(exe.clone(), AppInfo { exe, path: Some(path), name });
        }
    }
    let mut v: Vec<AppInfo> = by_exe.into_values().collect();
    v.sort_by_key(|a| a.name.to_lowercase());
    v
}

/// One app as found by a background scan, icon already decoded.
pub struct Scanned {
    pub info: AppInfo,
    pub running: bool,
    pub icon: Option<(Vec<u8>, u32, u32)>,
}

/// Enumerate running apps, names and icons on a worker thread: version
/// resources and icon extraction hit the disk, and the UI thread must never
/// stall (it also services the low-level mouse hook — a stall = cursor lag).
/// `chosen`: (exe, remembered path) of selected apps, listed even if closed.
pub fn scan_async(chosen: Vec<(String, Option<String>)>, icon_px: u32) -> mpsc::Receiver<Vec<Scanned>> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new().name("aobs-apps".into()).spawn(move || {
        let run = running();
        let mut out: Vec<Scanned> = Vec::with_capacity(run.len() + chosen.len());
        for (exe, path) in chosen {
            if run.iter().any(|a| a.exe == exe) {
                continue;
            }
            let name = path.as_deref().and_then(display_name).unwrap_or_else(|| pretty_exe(&exe));
            out.push(Scanned { info: AppInfo { exe, path, name }, running: false, icon: None });
        }
        out.extend(run.into_iter().map(|info| Scanned { info, running: true, icon: None }));
        for s in &mut out {
            s.icon = s.info.path.as_deref().and_then(|p| icon_pbgra(p, icon_px));
        }
        let _ = tx.send(out);
    });
    rx
}

/// The new Teams' own app-list icon (from its MSIX package), decoded on a
/// worker thread as premultiplied BGRA, `px`×`px`. None if Teams isn't
/// installed.
pub fn teams_icon_async(px: u32) -> mpsc::Receiver<Option<(Vec<u8>, u32, u32)>> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new().name("aobs-teams-icon".into()).spawn(move || {
        let ok = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) }.is_ok();
        let icon = package_dir("MSTeams_8wekyb3d8bbwe").and_then(|dir| {
            // The smallest plated size at least as big as asked (sharper when
            // scaled down than up).
            let sizes = [16u32, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96];
            let pick = sizes.iter().copied().find(|&s| s >= px).unwrap_or(96);
            let file = format!(r"{dir}\Images\TeamsForWorkNewAppList.targetsize-{pick}.png");
            decode_png(&file, px)
        });
        if ok {
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
        let _ = tx.send(icon);
    });
    rx
}

/// Install folder of the first package of a family (e.g. "MSTeams_8wekyb3d8bbwe").
fn package_dir(family: &str) -> Option<String> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::Storage::Packaging::Appx::{GetPackagePathByFullName, GetPackagesByPackageFamily};
    let fam = wide(family);
    unsafe {
        let (mut count, mut buf_len) = (0u32, 0u32);
        // First call: sizes only.
        let _ = GetPackagesByPackageFamily(PCWSTR(fam.as_ptr()), &mut count, None, &mut buf_len, PWSTR::null());
        if count == 0 || buf_len == 0 {
            return None;
        }
        let mut names = vec![PWSTR::null(); count as usize];
        let mut buf = vec![0u16; buf_len as usize];
        let r = GetPackagesByPackageFamily(
            PCWSTR(fam.as_ptr()),
            &mut count,
            Some(names.as_mut_ptr()),
            &mut buf_len,
            PWSTR(buf.as_mut_ptr()),
        );
        if r != ERROR_SUCCESS || count == 0 {
            return None;
        }
        let full = PCWSTR(names[0].0);
        let mut len = 0u32;
        let _ = GetPackagePathByFullName(full, &mut len, PWSTR::null());
        if len == 0 {
            return None;
        }
        let mut path = vec![0u16; len as usize];
        if GetPackagePathByFullName(full, &mut len, PWSTR(path.as_mut_ptr())) != ERROR_SUCCESS {
            return None;
        }
        Some(String::from_utf16_lossy(&path[..len.saturating_sub(1) as usize]))
    }
}

/// A PNG scaled to `px`×`px`, premultiplied BGRA (WIC; COM must be up).
fn decode_png(file: &str, px: u32) -> Option<(Vec<u8>, u32, u32)> {
    use windows::Win32::Foundation::GENERIC_READ;
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
        WICBitmapInterpolationModeHighQualityCubic, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    let w = wide(file);
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let dec = f.CreateDecoderFromFilename(PCWSTR(w.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let scaler = f.CreateBitmapScaler().ok()?;
        scaler.Initialize(&frame, px, px, WICBitmapInterpolationModeHighQualityCubic).ok()?;
        let conv = f.CreateFormatConverter().ok()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
            .ok()?;
        let mut out = vec![0u8; (px * px * 4) as usize];
        conv.CopyPixels(std::ptr::null(), px * 4, &mut out).ok()?;
        Some((out, px, px))
    }
}

/// Shell pieces that are never worth hiding.
const SKIP: &[&str] = &["textinputhost.exe", "shellexperiencehost.exe", "searchhost.exe", "startmenuexperiencehost.exe", "lockapp.exe"];

/// "telegram.exe" → "Telegram".
pub fn pretty_exe(exe: &str) -> String {
    let stem = exe.strip_suffix(".exe").unwrap_or(exe);
    let mut c = stem.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => exe.to_string(),
    }
}

/// FileDescription (or ProductName) from the exe's version resource.
pub fn display_name(path: &str) -> Option<String> {
    let wpath = wide(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(wpath.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(wpath.as_ptr()), 0, size, data.as_mut_ptr() as *mut c_void).ok()?;
        let mut ptr: *mut c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let tr = wide("\\VarFileInfo\\Translation");
        let mut langs: Vec<(u16, u16)> = Vec::new();
        if VerQueryValueW(data.as_ptr() as *const c_void, PCWSTR(tr.as_ptr()), &mut ptr, &mut len).as_bool() && len >= 4 {
            let n = len as usize / 4;
            let s = std::slice::from_raw_parts(ptr as *const u16, n * 2);
            for i in 0..n {
                langs.push((s[i * 2], s[i * 2 + 1]));
            }
        }
        langs.extend([(0x0409, 0x04b0), (0x0409, 0x04e4), (0x0000, 0x04b0)]);
        for key in ["FileDescription", "ProductName"] {
            for (lang, cp) in &langs {
                let q = wide(&format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\{key}"));
                if VerQueryValueW(data.as_ptr() as *const c_void, PCWSTR(q.as_ptr()), &mut ptr, &mut len).as_bool()
                    && len > 1
                {
                    let s = std::slice::from_raw_parts(ptr as *const u16, len as usize);
                    let s = String::from_utf16_lossy(s).trim_end_matches('\0').trim().to_string();
                    if !s.is_empty() && s.len() < 60 {
                        return Some(s);
                    }
                }
            }
        }
        None
    }
}

/// The exe's icon as premultiplied BGRA, `size`×`size`.
pub fn icon_pbgra(path: &str, size: u32) -> Option<(Vec<u8>, u32, u32)> {
    let wpath = wide(path);
    unsafe {
        let mut icon = HICON::default();
        let hr = SHDefExtractIconW(PCWSTR(wpath.as_ptr()), 0, 0, Some(&mut icon), None, size | (16 << 16));
        if hr.is_err() || icon.is_invalid() {
            return None;
        }
        let out = hicon_pixels(icon);
        let _ = DestroyIcon(icon);
        out
    }
}

unsafe fn hicon_pixels(icon: HICON) -> Option<(Vec<u8>, u32, u32)> {
    let mut info = ICONINFO::default();
    GetIconInfo(icon, &mut info).ok()?;
    let color = info.hbmColor;
    let mask = info.hbmMask;
    let free = || {
        if !color.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(color.0));
        }
        if !mask.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(mask.0));
        }
    };
    if color.is_invalid() {
        free();
        return None;
    }
    let mut bm = BITMAP::default();
    if GetObjectW(HGDIOBJ(color.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void)) == 0 {
        free();
        return None;
    }
    let (w, h) = (bm.bmWidth.max(1) as u32, bm.bmHeight.unsigned_abs().max(1));
    let mut bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut px = vec![0u8; (w * h * 4) as usize];
    let dc = GetDC(None);
    let got = GetDIBits(dc, color, 0, h, Some(px.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
    let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0);
    if got != 0 && !has_alpha && !mask.is_invalid() {
        // Old-style icon: take transparency from the AND mask.
        let mut m = vec![0u8; (w * h * 4) as usize];
        let mut bi2 = bi;
        if GetDIBits(dc, mask, 0, h, Some(m.as_mut_ptr() as *mut c_void), &mut bi2, DIB_RGB_COLORS) != 0 {
            for (p, mk) in px.chunks_exact_mut(4).zip(m.chunks_exact(4)) {
                p[3] = if mk[0] == 0 { 255 } else { 0 };
            }
        }
    }
    ReleaseDC(None, dc);
    free();
    if got == 0 {
        return None;
    }
    // GDI gives BGRA with straight alpha: premultiply.
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        for c in &mut p[..3] {
            *c = ((*c as u32 * a + 127) / 255) as u8;
        }
    }
    Some((px, w, h))
}
