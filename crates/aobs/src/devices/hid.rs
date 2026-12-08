//! Plain HID access: list the HID collections, open one, feature reports
//! and interrupt reads/writes with a timeout.
//!
//! Every top-level collection of a device is its own Windows device
//! interface (`…&mi_01&col07…`); a vendor protocol usually lives on one
//! of them, picked by usage page / report sizes. Collections that Windows
//! owns (keyboard, mouse) can't be opened for I/O, only queried.

use windows::core::{GUID, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResultEx, OVERLAPPED};

// hid.dll / cfgmgr32.dll, declared here: the `windows` crate's HID module
// crashes this rustc while compiling.
#[repr(C)]
#[derive(Default)]
#[allow(non_snake_case)]
struct HIDD_ATTRIBUTES {
    Size: u32,
    VendorID: u16,
    ProductID: u16,
    VersionNumber: u16,
}

#[repr(C)]
#[derive(Default)]
#[allow(non_snake_case)]
struct HIDP_CAPS {
    Usage: u16,
    UsagePage: u16,
    InputReportByteLength: u16,
    OutputReportByteLength: u16,
    FeatureReportByteLength: u16,
    Reserved: [u16; 17],
    Rest: [u16; 10],
}

#[link(name = "hid")]
extern "system" {
    fn HidD_GetHidGuid(guid: *mut GUID);
    fn HidD_GetAttributes(h: HANDLE, a: *mut HIDD_ATTRIBUTES) -> u8;
    fn HidD_GetPreparsedData(h: HANDLE, pp: *mut isize) -> u8;
    fn HidD_FreePreparsedData(pp: isize) -> u8;
    fn HidP_GetCaps(pp: isize, caps: *mut HIDP_CAPS) -> i32;
    fn HidD_SetFeature(h: HANDLE, buf: *const core::ffi::c_void, len: u32) -> u8;
    fn HidD_GetFeature(h: HANDLE, buf: *mut core::ffi::c_void, len: u32) -> u8;
}

#[link(name = "cfgmgr32")]
extern "system" {
    fn CM_Get_Device_Interface_List_SizeW(len: *mut u32, guid: *const GUID, id: PCWSTR, flags: u32) -> u32;
    fn CM_Get_Device_Interface_ListW(guid: *const GUID, id: PCWSTR, buf: *mut u16, len: u32, flags: u32) -> u32;
}

/// One HID collection.
#[derive(Clone, Debug)]
pub struct Info {
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub input_len: u16,
    pub feature_len: u16,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn open_raw(path: &str, access: u32, flags: FILE_FLAGS_AND_ATTRIBUTES) -> Option<HANDLE> {
    let w = wide(path);
    unsafe {
        CreateFileW(PCWSTR(w.as_ptr()), access, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, flags, HANDLE::default())
            .ok()
            .filter(|h| !h.is_invalid())
    }
}

/// Every HID collection present now (`filter`: only ones whose path
/// contains one of these lower-case substrings, e.g. "vid_046d").
pub fn list(filter: &[&str]) -> Vec<Info> {
    let mut out = Vec::new();
    unsafe {
        let mut guid = GUID::zeroed();
        HidD_GetHidGuid(&mut guid);
        let mut len = 0u32;
        if CM_Get_Device_Interface_List_SizeW(&mut len, &guid, PCWSTR::null(), 0) != 0 || len < 2 {
            return out;
        }
        let mut buf = vec![0u16; len as usize];
        if CM_Get_Device_Interface_ListW(&guid, PCWSTR::null(), buf.as_mut_ptr(), len, 0) != 0 {
            return out;
        }
        for p in buf.split(|&c| c == 0).filter(|p| !p.is_empty()) {
            let path = String::from_utf16_lossy(p);
            let low = path.to_lowercase();
            if !filter.is_empty() && !filter.iter().any(|f| low.contains(f)) {
                continue;
            }
            // Access 0: a query handle works even for collections Windows owns.
            let Some(h) = open_raw(&path, 0, FILE_FLAGS_AND_ATTRIBUTES(0)) else { continue };
            let mut attr = HIDD_ATTRIBUTES { Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
            let mut caps = HIDP_CAPS::default();
            let mut ok = HidD_GetAttributes(h, &mut attr) != 0;
            let mut pp = 0isize;
            if ok && HidD_GetPreparsedData(h, &mut pp) != 0 {
                ok = HidP_GetCaps(pp, &mut caps) == 0x0011_0000;
                let _ = HidD_FreePreparsedData(pp);
            } else {
                ok = false;
            }
            let _ = CloseHandle(h);
            if ok {
                out.push(Info {
                    path,
                    vid: attr.VendorID,
                    pid: attr.ProductID,
                    usage_page: caps.UsagePage,
                    usage: caps.Usage,
                    input_len: caps.InputReportByteLength,
                    feature_len: caps.FeatureReportByteLength,
                });
            }
        }
    }
    out
}

/// An open collection for feature reports (synchronous handle).
pub struct Feature {
    h: HANDLE,
}

unsafe impl Send for Feature {}

impl Feature {
    pub fn open(path: &str) -> Option<Self> {
        open_raw(path, GENERIC_READ.0 | GENERIC_WRITE.0, FILE_FLAGS_AND_ATTRIBUTES(0)).map(|h| Self { h })
    }

    /// Send a feature report (first byte = report ID). The device sometimes
    /// stalls one: tried a few times.
    pub fn set(&self, report: &[u8]) -> bool {
        for i in 0..5 {
            if unsafe { HidD_SetFeature(self.h, report.as_ptr().cast(), report.len() as u32) } != 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10 + 10 * i));
        }
        false
    }

    #[allow(dead_code)]
    pub fn get(&self, report: &mut [u8]) -> bool {
        (unsafe { HidD_GetFeature(self.h, report.as_mut_ptr().cast(), report.len() as u32) }) != 0
    }
}

impl Drop for Feature {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.h);
        }
    }
}

/// What a read got.
pub enum Got {
    Data(usize),
    Quiet,
    Gone,
}

/// An open collection for input/output reports, with timeouts.
pub struct Stream {
    h: HANDLE,
    ev: HANDLE,
}

unsafe impl Send for Stream {}

impl Stream {
    pub fn open(path: &str) -> Option<Self> {
        let h = open_raw(path, GENERIC_READ.0 | GENERIC_WRITE.0, FILE_FLAG_OVERLAPPED)?;
        match unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
            Ok(ev) => Some(Self { h, ev }),
            Err(_) => {
                unsafe {
                    let _ = CloseHandle(h);
                }
                None
            }
        }
    }

    fn wait(&self, ov: &OVERLAPPED, ms: u32) -> Option<u32> {
        let mut n = 0u32;
        unsafe {
            if GetOverlappedResultEx(self.h, ov, &mut n, ms, false).is_ok() {
                return Some(n);
            }
            // Timed out: cancel and let it finish before the buffer goes away.
            let _ = CancelIoEx(self.h, Some(ov));
            let _ = GetOverlappedResultEx(self.h, ov, &mut n, 1000, false);
        }
        None
    }

    pub fn write(&self, report: &[u8], ms: u32) -> bool {
        unsafe {
            let _ = ResetEvent(self.ev);
            let mut ov = OVERLAPPED { hEvent: self.ev, ..Default::default() };
            let r = WriteFile(self.h, Some(report), None, Some(&mut ov));
            if r.is_err() && r.as_ref().err().map(|e| e.code().0 as u32 & 0xFFFF) != Some(997) {
                return false; // not ERROR_IO_PENDING
            }
            self.wait(&ov, ms).is_some()
        }
    }

    /// Read-only (collections Windows also reads, like consumer control,
    /// don't open for writing).
    pub fn open_read(path: &str) -> Option<Self> {
        let h = open_raw(path, GENERIC_READ.0, FILE_FLAG_OVERLAPPED)?;
        match unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
            Ok(ev) => Some(Self { h, ev }),
            Err(_) => {
                unsafe {
                    let _ = CloseHandle(h);
                }
                None
            }
        }
    }

    /// Like `read`, but tells a quiet device from one that's gone.
    pub fn read_or_gone(&self, buf: &mut [u8], ms: u32) -> Got {
        unsafe {
            let _ = ResetEvent(self.ev);
            let mut ov = OVERLAPPED { hEvent: self.ev, ..Default::default() };
            let r = ReadFile(self.h, Some(buf), None, Some(&mut ov));
            if r.is_err() && r.as_ref().err().map(|e| e.code().0 as u32 & 0xFFFF) != Some(997) {
                return Got::Gone;
            }
            let mut n = 0u32;
            match GetOverlappedResultEx(self.h, &ov, &mut n, ms, false) {
                Ok(()) => Got::Data(n as usize),
                Err(e) => {
                    let code = e.code().0 as u32 & 0xFFFF;
                    let _ = CancelIoEx(self.h, Some(&ov));
                    let _ = GetOverlappedResultEx(self.h, &ov, &mut n, 1000, false);
                    // WAIT_TIMEOUT / ERROR_IO_INCOMPLETE: nothing came.
                    if code == 258 || code == 996 {
                        Got::Quiet
                    } else {
                        Got::Gone
                    }
                }
            }
        }
    }

    /// One input report into `buf` (first byte = report ID); None on timeout.
    pub fn read(&self, buf: &mut [u8], ms: u32) -> Option<usize> {
        unsafe {
            let _ = ResetEvent(self.ev);
            let mut ov = OVERLAPPED { hEvent: self.ev, ..Default::default() };
            let r = ReadFile(self.h, Some(buf), None, Some(&mut ov));
            if r.is_err() && r.as_ref().err().map(|e| e.code().0 as u32 & 0xFFFF) != Some(997) {
                return None;
            }
            self.wait(&ov, ms).map(|n| n as usize)
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            let _ = CancelIoEx(self.h, None);
            let _ = CloseHandle(self.h);
            let _ = CloseHandle(self.ev);
        }
    }
}
