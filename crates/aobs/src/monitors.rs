//! Displays: a stable id, a friendly name, where each one is in pixels and
//! how big it really is (mm, from the monitor's EDID). Used by the
//! "Несколько мониторов" page (veil per monitor, primary monitor) and by the
//! physical cursor crossing (`cursor`).

use std::collections::{BTreeMap, HashSet};

use windows::core::PCWSTR;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, CDS_NORESET,
    CDS_SET_PRIMARY, CDS_TYPE, CDS_UPDATEREGISTRY, DEVMODEW, DISP_CHANGE_SUCCESSFUL, DM_POSITION,
    ENUM_CURRENT_SETTINGS, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI, MDT_RAW_DPI};

use crate::win::Rect;

#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    /// Stable across reboots and re-plugging: the monitor's device path
    /// (lower-case); the GDI name ("\\.\DISPLAY2") if Windows has none.
    pub id: String,
    /// "MAG 255F E20", or "Монитор N" when the monitor doesn't say.
    pub name: String,
    /// Whole monitor, physical px, desktop coordinates.
    pub rect: Rect,
    pub primary: bool,
    /// "\\.\DISPLAY2": what the display settings calls it.
    pub gdi: String,
    /// Real size of the picture, mm (width, height as currently rotated).
    pub mm: (f32, f32),
    /// `mm` came from the monitor itself (EDID), not guessed from its DPI.
    pub mm_known: bool,
    /// Windows' scale for it (1.25 = 125 %).
    pub scale: f32,
}

impl Display {
    /// mm per pixel, horizontally and vertically.
    pub fn mm_per_px(&self) -> (f32, f32) {
        (self.mm.0 / self.rect.w.max(1) as f32, self.mm.1 / self.rect.h.max(1) as f32)
    }
}

struct Found {
    gdi: String,
    rect: Rect,
    primary: bool,
    raw_dpi: (u32, u32),
    scale: f32,
}

/// Every active monitor, left to right (then top to bottom).
pub fn list() -> Vec<Display> {
    let mut found: Vec<Found> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(enum_proc), LPARAM(&mut found as *mut Vec<Found> as isize));
    }
    let names = target_names();
    let mut out: Vec<Display> = found
        .into_iter()
        .map(|f| {
            let named = names.iter().find(|n| n.0.eq_ignore_ascii_case(&f.gdi));
            let path = named.map(|n| n.2.clone()).unwrap_or_default();
            let id = if path.is_empty() { f.gdi.to_lowercase() } else { path.clone() };
            let name = named.map(|n| n.1.clone()).unwrap_or_default();
            let edid = (!path.is_empty()).then(|| edid_mm(&path)).flatten();
            let (mm, mm_known) = match edid {
                Some((w, h)) => {
                    // EDID is for the panel as built; follow a rotation.
                    let portrait = f.rect.h > f.rect.w;
                    (if portrait == (h > w) { (w, h) } else { (h, w) }, true)
                }
                None => {
                    let dpi = |raw: u32| if raw >= 50 { raw as f32 } else { 96.0 * f.scale };
                    ((f.rect.w as f32 * 25.4 / dpi(f.raw_dpi.0), f.rect.h as f32 * 25.4 / dpi(f.raw_dpi.1)), false)
                }
            };
            Display { id, name, rect: f.rect, primary: f.primary, gdi: f.gdi, mm, mm_known, scale: f.scale }
        })
        .collect();
    out.sort_by_key(|d| (d.rect.x, d.rect.y));
    for (i, d) in out.iter_mut().enumerate() {
        if d.name.is_empty() {
            d.name = tf!("Монитор {}", i + 1);
        }
    }
    out
}

unsafe extern "system" fn enum_proc(hm: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let found = &mut *(data.0 as *mut Vec<Found>);
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hm, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
        let r = mi.monitorInfo.rcMonitor;
        let (mut rx, mut ry) = (0u32, 0u32);
        let _ = GetDpiForMonitor(hm, MDT_RAW_DPI, &mut rx, &mut ry);
        let (mut ex, mut ey) = (96u32, 96u32);
        let _ = GetDpiForMonitor(hm, MDT_EFFECTIVE_DPI, &mut ex, &mut ey);
        found.push(Found {
            gdi: wide(&mi.szDevice),
            rect: Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top },
            primary: mi.monitorInfo.dwFlags & 1 != 0, // MONITORINFOF_PRIMARY
            raw_dpi: (rx, ry),
            scale: ex.max(96) as f32 / 96.0,
        });
    }
    BOOL(1)
}

/// Picture size in mm from the monitor's EDID (in the registry under its
/// device instance): the detailed timing's mm size, else the cm size.
fn edid_mm(device_path: &str) -> Option<(f32, f32)> {
    // \\?\display#msi3ca9#5&2a5d3f0&0&uid4352#{guid}
    let parts: Vec<&str> = device_path.trim_start_matches("\\\\?\\").split('#').collect();
    if parts.len() < 3 {
        return None;
    }
    let key = format!("SYSTEM\\CurrentControlSet\\Enum\\{}\\{}\\{}\\Device Parameters", parts[0], parts[1], parts[2]);
    let key: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
    let val: Vec<u16> = "EDID".encode_utf16().chain(Some(0)).collect();
    let mut buf = vec![0u8; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut len),
        )
    };
    if ok.is_err() || len < 128 {
        return None;
    }
    let e = &buf[..len as usize];
    let w = e[66] as u32 | ((e[68] as u32 >> 4) << 8);
    let h = e[67] as u32 | ((e[68] as u32 & 0x0f) << 8);
    if w >= 100 && h >= 60 && w < 3000 && h < 3000 {
        return Some((w as f32, h as f32));
    }
    let (wc, hc) = (e[21] as f32, e[22] as f32);
    (wc >= 10.0 && hc >= 6.0).then_some((wc * 10.0, hc * 10.0))
}

/// Make `id` the primary monitor (Windows moves the taskbar and the desktop
/// origin there). Everything keeps its place relative to the others.
pub fn set_primary(displays: &[Display], id: &str) -> bool {
    let Some(new) = displays.iter().find(|d| d.id == id) else { return false };
    if new.primary {
        return true;
    }
    let (dx, dy) = (new.rect.x, new.rect.y);
    // The new primary first: the display settings want it at (0, 0) with the
    // primary flag before the others move around it.
    let order = std::iter::once(new).chain(displays.iter().filter(|d| d.id != id));
    let mut ok = true;
    for d in order {
        let name: Vec<u16> = d.gdi.encode_utf16().chain(Some(0)).collect();
        let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        unsafe {
            if !EnumDisplaySettingsW(PCWSTR(name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm).as_bool() {
                ok = false;
                continue;
            }
            dm.dmFields = DM_POSITION;
            dm.Anonymous1.Anonymous2.dmPosition.x = d.rect.x - dx;
            dm.Anonymous1.Anonymous2.dmPosition.y = d.rect.y - dy;
            let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
            if d.id == id {
                flags |= CDS_SET_PRIMARY;
            }
            let r = ChangeDisplaySettingsExW(PCWSTR(name.as_ptr()), Some(&dm), None, flags, None);
            ok &= r == DISP_CHANGE_SUCCESSFUL;
        }
    }
    // Apply everything at once.
    let r = unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) };
    ok && r == DISP_CHANGE_SUCCESSFUL
}

// ------------------------------------------------------- physical layout --

/// Where a monitor really is: mm, in one space shared by all monitors
/// (x right, y down; the primary's top-left starts at 0, 0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub px: Rect,
    /// x, y, w, h in mm.
    pub mm: [f32; 4],
}

impl Placed {
    /// A desktop pixel → mm (also past the monitor's edges, extrapolated).
    pub fn to_mm(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.mm[0] + (x - self.px.x as f32) * self.mm[2] / self.px.w.max(1) as f32,
            self.mm[1] + (y - self.px.y as f32) * self.mm[3] / self.px.h.max(1) as f32,
        )
    }

    /// mm → a desktop pixel on this monitor.
    pub fn to_px(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.px.x as f32 + (x - self.mm[0]) * self.px.w as f32 / self.mm[2].max(1.0),
            self.px.y as f32 + (y - self.mm[1]) * self.px.h as f32 / self.mm[3].max(1.0),
        )
    }
}

/// Each monitor's real position: the saved one (`saved`: id → x, y mm from
/// the ruler alignment), else worked out from how Windows arranges them —
/// next to a neighbour, at the height where Windows joins their pixels.
pub fn physical(displays: &[Display], saved: &BTreeMap<String, [f32; 2]>) -> Vec<Placed> {
    let n = displays.len();
    let mut pos: Vec<Option<(f32, f32)>> = displays.iter().map(|d| saved.get(&d.id).map(|p| (p[0], p[1]))).collect();
    if n > 0 && pos.iter().all(|p| p.is_none()) {
        let first = displays.iter().position(|d| d.primary).unwrap_or(0);
        pos[first] = Some((0.0, 0.0));
    }
    loop {
        let mut progress = false;
        for b in 0..n {
            if pos[b].is_some() {
                continue;
            }
            let bd = &displays[b];
            for a in 0..n {
                let Some((ax, ay)) = pos[a] else { continue };
                let ad = &displays[a];
                let ka = ad.mm_per_px();
                let (ar, br) = (ad.rect, bd.rect);
                let rows = br.y < ar.y + ar.h && ar.y < br.y + br.h;
                let cols = br.x < ar.x + ar.w && ar.x < br.x + br.w;
                let p = if rows && br.x == ar.x + ar.w {
                    Some((ax + ad.mm.0, ay + (br.y - ar.y) as f32 * ka.1))
                } else if rows && br.x + br.w == ar.x {
                    Some((ax - bd.mm.0, ay + (br.y - ar.y) as f32 * ka.1))
                } else if cols && br.y == ar.y + ar.h {
                    Some((ax + (br.x - ar.x) as f32 * ka.0, ay + ad.mm.1))
                } else if cols && br.y + br.h == ar.y {
                    Some((ax + (br.x - ar.x) as f32 * ka.0, ay - bd.mm.1))
                } else {
                    None
                };
                if p.is_some() {
                    pos[b] = p;
                    progress = true;
                    break;
                }
            }
        }
        if !progress {
            break;
        }
    }
    // Not touching anything (Windows always joins them, but just in case):
    // to the right of everything placed.
    let mut right = displays
        .iter()
        .zip(&pos)
        .filter_map(|(d, p)| p.map(|p| p.0 + d.mm.0))
        .fold(0.0_f32, f32::max);
    displays
        .iter()
        .zip(pos)
        .map(|(d, p)| {
            let (x, y) = p.unwrap_or_else(|| {
                let x = right;
                right += d.mm.0;
                (x, 0.0)
            });
            Placed { px: d.rect, mm: [x, y, d.mm.0, d.mm.1] }
        })
        .collect()
}

/// (GDI name, friendly name, device path) of every active monitor.
fn target_names() -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).is_err() {
            return out;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None)
            .is_err()
        {
            return out;
        }
        paths.truncate(np as usize);
        for p in &paths {
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            src.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: p.sourceInfo.adapterId,
                id: p.sourceInfo.id,
            };
            if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                continue;
            }
            let mut tgt = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            tgt.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                adapterId: p.targetInfo.adapterId,
                id: p.targetInfo.id,
            };
            if DisplayConfigGetDeviceInfo(&mut tgt.header) != 0 {
                continue;
            }
            let mut name = wide(&tgt.monitorFriendlyDeviceName);
            // A laptop's own panel has no name of its own.
            if name.is_empty() && tgt.outputTechnology == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL {
                name = crate::i18n::tr("Экран ноутбука").into();
            }
            out.push((
                wide(&src.viewGdiDeviceName),
                name,
                wide(&tgt.monitorDevicePath).to_lowercase(),
            ));
        }
    }
    out
}

fn wide(s: &[u16]) -> String {
    let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..n]).trim().to_string()
}

fn overlap(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// The window lies only on monitors whose veil is off (`free` ids). A window
/// across the seam that touches a veiled monitor stays veiled; one off every
/// monitor (just being moved, say) does too.
pub fn only_on_free(r: Rect, displays: &[Display], free: &HashSet<String>) -> bool {
    if free.is_empty() {
        return false;
    }
    let mut any = false;
    for d in displays {
        if overlap(r, d.rect) {
            if !free.contains(&d.id) {
                return false;
            }
            any = true;
        }
    }
    any
}
