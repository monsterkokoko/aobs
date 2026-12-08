//! The page aobs and its microphone effect (micfx.dll, inside audiodg.exe)
//! share: a small file in %ProgramData%\aobs that both map into memory.
//! A file instead of a named section because audiodg runs as LOCAL SERVICE
//! in session 0 and aobs can't create Global\ objects without admin rights.
//!
//! aobs writes the settings and `aobs_tick`; the effect writes the status.
//! Every field is an atomic, so either side may read at any time.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

pub const MAGIC: u32 = 0x5846_4d41; // "AMFX"
pub const VERSION: u32 = 1;
/// File name under %ProgramData%\aobs.
pub const FILE: &str = "micfx.bin";
/// The effect's COM class.
pub const CLSID: &str = "{6A0B5D3E-8C41-4F7A-9E25-3B1D7C0A4F11}";
pub const CLSID_U128: u128 = 0x6A0B5D3E_8C41_4F7A_9E25_3B1D7C0A4F11;

/// The effect falls back to passing the microphone through untouched when
/// aobs hasn't ticked for this long (aobs closed or hung).
pub const AOBS_STALE_MS: u64 = 3000;

pub mod denoise {
    pub const OFF: u32 = 0;
    pub const QUALITY: u32 = 1;
    pub const FAST: u32 = 2;
}

/// Status bits set by the effect.
pub mod flag {
    /// A DSP stage panicked; the effect now passes the mic through.
    pub const FAILED: u32 = 1;
    /// Processing took too long for real time; heavy stages are off.
    pub const OVERLOAD: u32 = 2;
    /// Safe mode: the effect crashed audiodg before, it only passes through.
    pub const SAFE: u32 = 4;
    /// The stream isn't 32-bit float; the effect only passes through.
    pub const FORMAT: u32 = 8;
    /// Noise suppression needs 48 kHz; it's off for this stream.
    pub const RATE: u32 = 16;
}

#[repr(C)]
pub struct Shared {
    pub magic: AtomicU32,
    pub version: AtomicU32,
    /// GetTickCount64 of aobs' last heartbeat.
    pub aobs_tick: AtomicU64,
    /// GetTickCount64 of the effect's last processed buffer.
    pub apo_tick: AtomicU64,

    // ---- settings (aobs → effect)
    /// Master switch.
    pub enabled: AtomicU32,
    pub denoise: AtomicU32,
    /// f32 bits, 0..1.
    pub strength: AtomicU32,
    /// f32 bits, semitones.
    pub pitch: AtomicU32,
    pub pitch_fast: AtomicU32,
    /// f32 bits, 0..1.
    pub glitch: AtomicU32,
    /// aobs asks the effect to leave safe mode (bumped by the user).
    pub reset_safe: AtomicU32,

    // ---- status (effect → aobs)
    pub flags: AtomicU32,
    /// Lock-for-process calls not yet confirmed healthy: a crash between the
    /// lock and a second of good processing leaves this up; at 3 the effect
    /// goes into safe mode.
    pub pending: AtomicU32,
    /// Instances locked for processing right now.
    pub live: AtomicU32,
    /// f32 bits: peak of the raw and processed signal, for the meter.
    pub level_in: AtomicU32,
    pub level_out: AtomicU32,
    pub latency_ms: AtomicU32,
    pub sample_rate: AtomicU32,
    /// Times the effect fell back after a failure (for the notch notice).
    pub failures: AtomicU32,
    /// Seen value of `reset_safe`.
    pub reset_seen: AtomicU32,
    pub _reserved: [AtomicU32; 40],
}

pub const SIZE: usize = std::mem::size_of::<Shared>();

#[inline]
pub fn f(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Relaxed))
}
#[inline]
pub fn set_f(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Relaxed)
}

// ---- mapping the file (raw kernel32, so this crate needs nothing else)

#[allow(non_snake_case)]
mod k32 {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        pub fn CreateFileW(name: *const u16, access: u32, share: u32, sa: *const c_void, disp: u32, flags: u32, tmpl: *mut c_void) -> *mut c_void;
        pub fn CreateFileMappingW(file: *mut c_void, sa: *const c_void, protect: u32, hi: u32, lo: u32, name: *const u16) -> *mut c_void;
        pub fn MapViewOfFile(map: *mut c_void, access: u32, hi: u32, lo: u32, bytes: usize) -> *mut c_void;
        pub fn CloseHandle(h: *mut c_void) -> i32;
        pub fn GetFileSizeEx(h: *mut c_void, size: *mut i64) -> i32;
        pub fn GetTickCount64() -> u64;
    }
}

pub fn tick() -> u64 {
    unsafe { k32::GetTickCount64() }
}

/// %ProgramData%\aobs
pub fn dir() -> std::path::PathBuf {
    let base = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
    std::path::PathBuf::from(base).join("aobs")
}

pub fn path() -> std::path::PathBuf {
    dir().join(FILE)
}

/// Map the (already created) shared file. The mapping stays for the life of
/// the process.
pub fn map() -> Option<&'static Shared> {
    use std::os::windows::ffi::OsStrExt;
    let p: Vec<u16> = path().as_os_str().encode_wide().chain([0]).collect();
    const GENERIC_RW: u32 = 0x8000_0000 | 0x4000_0000;
    const SHARE_RWD: u32 = 1 | 2 | 4;
    const OPEN_EXISTING: u32 = 3;
    const PAGE_READWRITE: u32 = 4;
    const FILE_MAP_ALL_ACCESS: u32 = 0xF001F;
    unsafe {
        let f = k32::CreateFileW(p.as_ptr(), GENERIC_RW, SHARE_RWD, std::ptr::null(), OPEN_EXISTING, 0x80, std::ptr::null_mut());
        if f.is_null() || f as isize == -1 {
            return None;
        }
        let mut size = 0i64;
        if k32::GetFileSizeEx(f, &mut size) == 0 || (size as usize) < SIZE {
            k32::CloseHandle(f);
            return None;
        }
        let m = k32::CreateFileMappingW(f, std::ptr::null(), PAGE_READWRITE, 0, SIZE as u32, std::ptr::null());
        k32::CloseHandle(f);
        if m.is_null() {
            return None;
        }
        let v = k32::MapViewOfFile(m, FILE_MAP_ALL_ACCESS, 0, 0, SIZE);
        k32::CloseHandle(m);
        if v.is_null() {
            return None;
        }
        Some(&*(v as *const Shared))
    }
}

impl Shared {
    /// aobs has ticked recently and the page has the layout we know.
    pub fn aobs_alive(&self) -> bool {
        self.magic.load(std::sync::atomic::Ordering::Relaxed) == MAGIC
            && self.version.load(std::sync::atomic::Ordering::Relaxed) == VERSION
            && tick().saturating_sub(self.aobs_tick.load(std::sync::atomic::Ordering::Relaxed)) < AOBS_STALE_MS
    }
}
