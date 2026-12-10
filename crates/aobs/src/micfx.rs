//! The microphone effect, from aobs' side.
//!
//! micfx.dll (built from `crates/micfx`, embedded in the exe) is a system
//! effect (APO) that audiodg.exe loads into the chosen microphone, the way
//! Clownfish and Equalizer APO do: every app hears the processed voice
//! without picking another device. Putting it in needs admin once (UAC):
//! `aobs --micfx-install <mic id>` copies the dll to Program Files,
//! registers it, points the mic's post-mix effect at it (keeping what was
//! there for `--micfx-remove`) and restarts Windows' audio (a second of
//! silence).
//!
//! Settings and status go through a small shared file in %ProgramData%\aobs
//! (`micfx_shared`). aobs ticks a heartbeat there; without it (aobs closed)
//! the effect passes the mic through untouched. Being heard comes first:
//! when the effect fails, the mic works as usual and the island says so.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use micfx_shared::{self as shm, flag, Shared};
use serde::{Deserialize, Serialize};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
    TOKEN_QUERY,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, KEY_READ, KEY_WOW64_64KEY, REG_DWORD, REG_OPTION_BACKUP_RESTORE,
    REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

pub use micfx_shared::CLSID;

/// micfx.dll, zipped (see build.rs).
static DLL_ZIP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/micfx.zip"));

/// The mic's legacy post-mix (GFX) effect slot, and the effect's name.
const FX_GFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},2";
const FX_NAME: &str = "{b725f130-47ef-101a-a5f1-02608c9eebac},10";
/// Newer drivers use stream/mode/endpoint slots instead; the legacy one is
/// ignored there.
const FX_NEW: [&str; 3] = [
    "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5",
    "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6",
    "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7",
];
const IID_APO: &str = "{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}";

fn log(msg: &str) {
    crate::applog::line(&format!("micfx: {msg}"));
}

// ------------------------------------------------------------- the dll --

fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, x| (h ^ *x as u64).wrapping_mul(0x0100_0000_01b3))
}

/// File name of this build's dll: a new build gets a new file, so an update
/// never fights audiodg for a loaded one.
fn dll_name() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| format!("micfx-{:016x}.dll", fnv(DLL_ZIP))).clone()
}

fn program_dir() -> PathBuf {
    let base = std::env::var_os("ProgramW6432").or_else(|| std::env::var_os("ProgramFiles")).unwrap_or_else(|| r"C:\Program Files".into());
    PathBuf::from(base).join("aobs")
}

// ------------------------------------------------------------ registry --

fn wz(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open(path: &str, write: bool, backup: bool) -> Option<Key> {
    let p = wz(path);
    let mut k = HKEY::default();
    unsafe {
        if backup {
            let r = RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(p.as_ptr()),
                0,
                None,
                REG_OPTION_BACKUP_RESTORE,
                KEY_ALL_ACCESS | KEY_WOW64_64KEY,
                None,
                &mut k,
                None,
            );
            return (r == ERROR_SUCCESS).then_some(Key(k));
        }
        if write {
            let r = RegCreateKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(p.as_ptr()), 0, None, REG_OPTION_NON_VOLATILE, KEY_ALL_ACCESS | KEY_WOW64_64KEY, None, &mut k, None);
            return (r == ERROR_SUCCESS).then_some(Key(k));
        }
        let r = RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(p.as_ptr()), 0, KEY_READ | KEY_WOW64_64KEY, &mut k);
        (r == ERROR_SUCCESS).then_some(Key(k))
    }
}

fn get_sz(k: &Key, name: &str) -> Option<String> {
    let n = wz(name);
    let mut buf = vec![0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    unsafe {
        let r = RegGetValueW(k.0, None, PCWSTR(n.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len));
        if r != ERROR_SUCCESS {
            return None;
        }
    }
    let n = (len as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..n.min(buf.len())]))
}

fn get_dword(k: &Key, name: &str) -> Option<u32> {
    let n = wz(name);
    let mut v = 0u32;
    let mut len = 4u32;
    unsafe {
        let r = RegGetValueW(k.0, None, PCWSTR(n.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut _), Some(&mut len));
        (r == ERROR_SUCCESS).then_some(v)
    }
}

fn set_sz(k: &Key, name: &str, v: &str) -> bool {
    let n = wz(name);
    let d = wz(v);
    let bytes = unsafe { std::slice::from_raw_parts(d.as_ptr() as *const u8, d.len() * 2) };
    unsafe { RegSetValueExW(k.0, PCWSTR(n.as_ptr()), 0, REG_SZ, Some(bytes)) == ERROR_SUCCESS }
}

fn set_dword(k: &Key, name: &str, v: u32) -> bool {
    let n = wz(name);
    unsafe { RegSetValueExW(k.0, PCWSTR(n.as_ptr()), 0, REG_DWORD, Some(&v.to_le_bytes())) == ERROR_SUCCESS }
}

fn del(k: &Key, name: &str) {
    let n = wz(name);
    unsafe {
        let _ = RegDeleteValueW(k.0, PCWSTR(n.as_ptr()));
    }
}

/// "{0.0.1.00000000}.{guid}" → "{guid}"
fn endpoint_guid(id: &str) -> Option<&str> {
    let g = id.rsplit('.').next()?;
    (g.starts_with('{') && g.ends_with('}')).then_some(g)
}

fn fx_path(id: &str) -> Option<String> {
    Some(format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture\{}\FxProperties", endpoint_guid(id)?))
}

/// What this mic's effect slots say (readable without admin).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Slot {
    /// Our effect is in it.
    pub ours: bool,
    /// Someone else's (Clownfish…), by name if it has one.
    pub other: Option<String>,
    /// A newer driver: the legacy slot doesn't work there.
    pub new_style: bool,
}

pub fn slot(id: &str) -> Slot {
    let Some(path) = fx_path(id) else { return Slot::default() };
    let Some(k) = open(&path, false, false) else { return Slot::default() };
    let gfx = get_sz(&k, FX_GFX);
    let ours = gfx.as_deref().is_some_and(|g| g.eq_ignore_ascii_case(CLSID));
    let other = match (&gfx, ours) {
        (Some(g), false) if g != "{00000000-0000-0000-0000-000000000000}" => Some(get_sz(&k, FX_NAME).unwrap_or_else(|| g.clone())),
        _ => None,
    };
    let new_style = FX_NEW.iter().any(|n| get_sz(&k, n).is_some());
    Slot { ours, other, new_style }
}

/// The dll registered for our class is this build's.
fn registered_current() -> bool {
    open(&format!(r"SOFTWARE\Classes\CLSID\{CLSID}\InprocServer32"), false, false)
        .and_then(|k| get_sz(&k, ""))
        .is_some_and(|p| p.to_lowercase().ends_with(&dll_name()))
}

// ---------------------------------------------------------- the status --

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Status {
    #[default]
    Checking,
    /// Not in this mic.
    Absent,
    /// The UAC prompt / install is under way.
    Installing,
    Removing,
    /// In the mic, but an older build: needs a reinstall.
    Outdated,
    /// In the mic; nothing records from it right now.
    Idle,
    /// Processing the mic right now.
    Running,
    /// Passing the mic through after a failure (`flag` bits).
    Fallback,
    /// A driver whose effect slots we don't handle.
    Unsupported,
}

/// What the page shows, refreshed off the UI thread.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub status: Status,
    /// (id, name, default) of active mics.
    pub mics: Vec<(String, String, bool)>,
    /// Effect slot of the chosen mic.
    pub slot: Slot,
    pub level_in: f32,
    pub level_out: f32,
    pub latency_ms: u32,
    pub flags: u32,
    /// Last install/remove failed with this.
    pub error: String,
}

static BUSY: AtomicU8 = AtomicU8::new(0); // 1 installing, 2 removing
static ERROR: Mutex<String> = Mutex::new(String::new());
static VIEW: Mutex<Option<View>> = Mutex::new(None);
static REFRESHING: AtomicBool = AtomicBool::new(false);

pub fn view() -> View {
    VIEW.lock().unwrap().clone().unwrap_or_default()
}

/// Recompute the view on a worker thread (registry + device list).
pub fn refresh(mic: String) {
    if REFRESHING.swap(true, Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("aobs-micfx".into()).spawn(move || {
        let mics = crate::audio::mics();
        let id = if mic.is_empty() { mics.iter().find(|m| m.2).map(|m| m.0.clone()).unwrap_or_default() } else { mic };
        let sl = slot(&id);
        let mut v = VIEW.lock().unwrap().clone().unwrap_or_default();
        v.mics = mics;
        v.slot = sl;
        v.status = status_of(&v.slot);
        v.error = ERROR.lock().unwrap().clone();
        *VIEW.lock().unwrap() = Some(v);
        REFRESHING.store(false, Relaxed);
    });
}

fn status_of(sl: &Slot) -> Status {
    match BUSY.load(Relaxed) {
        1 => return Status::Installing,
        2 => return Status::Removing,
        _ => {}
    }
    if !sl.ours {
        return if sl.new_style { Status::Unsupported } else { Status::Absent };
    }
    if !registered_current() {
        return Status::Outdated;
    }
    match page() {
        Some(p) => {
            let fl = p.flags.load(Relaxed);
            let fresh = shm::tick().saturating_sub(p.apo_tick.load(Relaxed)) < 1500;
            if fl & (flag::SAFE | flag::FAILED | flag::OVERLOAD | flag::FORMAT) != 0 && fresh {
                Status::Fallback
            } else if fresh {
                Status::Running
            } else {
                Status::Idle
            }
        }
        None => Status::Idle,
    }
}

/// Live numbers (cheap: the shared page only), for the meter.
pub fn live(v: &mut View) {
    if let Some(p) = page() {
        let fresh = shm::tick().saturating_sub(p.apo_tick.load(Relaxed)) < 1500;
        v.level_in = if fresh { shm::f(&p.level_in) } else { 0.0 };
        v.level_out = if fresh { shm::f(&p.level_out) } else { 0.0 };
        v.latency_ms = p.latency_ms.load(Relaxed);
        v.flags = p.flags.load(Relaxed);
        if v.slot.ours && matches!(v.status, Status::Idle | Status::Running | Status::Fallback) && BUSY.load(Relaxed) == 0 {
            v.status = status_of(&v.slot);
        }
    }
}

// ---------------------------------------------------- the shared page --

fn page() -> Option<&'static Shared> {
    static PAGE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    static TRIED: Mutex<Option<Instant>> = Mutex::new(None);
    if let Some(p) = PAGE.get() {
        return Some(unsafe { &*(*p as *const Shared) });
    }
    {
        let mut t = TRIED.lock().unwrap();
        if t.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            return None;
        }
        *t = Some(Instant::now());
    }
    let p = shm::map()?;
    let _ = PAGE.set(p as *const Shared as usize);
    Some(p)
}

/// `aobs --micfx-status` (tests): the shared page as the effect sees it.
pub fn print_status() {
    let Some(p) = shm::map() else { return println!("no page") };
    let age = shm::tick().saturating_sub(p.apo_tick.load(Relaxed));
    println!(
        "effect ran {} ms ago, live {}, flags {:#x}, failures {}, pending {}, in {:.3} out {:.3}, latency {} ms, {} Hz | on {} denoise {} strength {:.2} pitch {:.1} fast {} glitch {:.2} | aobs alive {}",
        if p.apo_tick.load(Relaxed) == 0 { u64::MAX } else { age },
        p.live.load(Relaxed),
        p.flags.load(Relaxed),
        p.failures.load(Relaxed),
        p.pending.load(Relaxed),
        shm::f(&p.level_in),
        shm::f(&p.level_out),
        p.latency_ms.load(Relaxed),
        p.sample_rate.load(Relaxed),
        p.enabled.load(Relaxed),
        p.denoise.load(Relaxed),
        shm::f(&p.strength),
        shm::f(&p.pitch),
        p.pitch_fast.load(Relaxed),
        shm::f(&p.glitch),
        p.aobs_alive(),
    );
}

/// Keep the heartbeat going (its own thread: a busy UI must not make the
/// effect drop out mid-sentence).
pub fn start_heartbeat() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("aobs-micfx-beat".into()).spawn(|| loop {
        if let Some(p) = page() {
            p.magic.store(shm::MAGIC, Relaxed);
            p.version.store(shm::VERSION, Relaxed);
            p.aobs_tick.store(shm::tick(), Relaxed);
        }
        std::thread::sleep(Duration::from_millis(400));
    });
}

/// Hand the settings to the effect.
pub fn push(cfg: &crate::config::MicCfg) {
    let Some(p) = page() else { return };
    p.enabled.store(cfg.on as u32, Relaxed);
    p.denoise.store(
        match (cfg.denoise, cfg.denoise_fast) {
            (false, _) => shm::denoise::OFF,
            (true, false) => shm::denoise::QUALITY,
            (true, true) => shm::denoise::FAST,
        },
        Relaxed,
    );
    shm::set_f(&p.strength, cfg.strength.clamp(0.0, 1.0));
    shm::set_f(&p.pitch, cfg.pitch.clamp(-12.0, 12.0));
    p.pitch_fast.store(cfg.pitch_fast as u32, Relaxed);
    shm::set_f(&p.glitch, if cfg.glitch_on { cfg.glitch.clamp(0.0, 1.0) } else { 0.0 });
}

/// Let the effect process again after a failure (the user asked).
pub fn clear_fallback() {
    if let Some(p) = page() {
        p.reset_safe.fetch_add(1, Relaxed);
        // no stream running: clear it here, the effect does the same
        p.flags.fetch_and(!(flag::SAFE | flag::FAILED | flag::OVERLOAD), Relaxed);
        p.pending.store(0, Relaxed);
    }
}

/// Watches for the effect falling back; says when to tell the user.
#[derive(Default)]
pub struct Watch {
    /// Seen the page once: what was already there isn't news.
    seen: bool,
    failures: u32,
    flags: u32,
    stale_since: Option<Instant>,
}

impl Watch {
    /// Call about once a second. `mic_busy`: some app records right now.
    /// Returns a notice for the island.
    pub fn check(&mut self, installed: bool, on: bool, mic_busy: bool) -> Option<&'static str> {
        let p = page()?;
        let failures = p.failures.load(Relaxed);
        let flags = p.flags.load(Relaxed);
        if !self.seen {
            self.seen = true;
            self.failures = failures;
            self.flags = flags;
            return None;
        }
        let mut out = None;
        // The effect stopped answering while a stream is up: it died (and
        // took audiodg with it). Next time it loads it passes through.
        let stale = shm::tick().saturating_sub(p.apo_tick.load(Relaxed)) > 3000;
        if installed && on && mic_busy && p.live.load(Relaxed) > 0 && stale {
            let since = *self.stale_since.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_secs(2) && flags & flag::SAFE == 0 {
                p.flags.fetch_or(flag::SAFE, Relaxed);
                p.failures.fetch_add(1, Relaxed);
                p.live.store(0, Relaxed);
                log("effect stopped answering mid-stream: safe mode");
            }
        } else {
            self.stale_since = None;
        }
        let bad = flag::SAFE | flag::FAILED | flag::OVERLOAD;
        if on && (failures > self.failures || (flags & bad & !self.flags) != 0) {
            out = Some(if flags & flag::OVERLOAD != 0 && flags & (flag::SAFE | flag::FAILED) == 0 {
                crate::i18n::tr("Эффекты упрощены — не успевают")
            } else {
                crate::i18n::tr("Без эффектов — голос как обычно")
            });
            log(&format!("fallback: flags {flags:#x}, failures {failures}"));
        }
        self.failures = failures;
        self.flags = flags;
        out
    }
}

// ------------------------------------------------- install / remove --

pub fn busy() -> bool {
    BUSY.load(Relaxed) != 0
}

/// Put the effect into `mic` (asks for admin); `done` runs after, on the
/// worker thread, with whether it worked.
pub fn install(mic: String, done: impl FnOnce(bool) + Send + 'static) {
    elevated(1, format!("--micfx-install {mic}"), done);
}

pub fn remove(mic: String, done: impl FnOnce(bool) + Send + 'static) {
    elevated(2, format!("--micfx-remove {mic}"), done);
}

fn elevated(kind: u8, args: String, done: impl FnOnce(bool) + Send + 'static) {
    if BUSY.swap(kind, Relaxed) != 0 {
        return;
    }
    let _ = std::thread::Builder::new().name("aobs-micfx-setup".into()).spawn(move || {
        let ok = run_elevated(&args);
        BUSY.store(0, Relaxed);
        done(ok);
    });
}

fn run_elevated(args: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let file = HSTRING::from(exe.as_os_str());
    let params = HSTRING::from(args);
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(params.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        if let Err(e) = ShellExecuteExW(&mut sei) {
            *ERROR.lock().unwrap() = "Установка отменена".into();
            log(&format!("elevation declined: {e}"));
            return false;
        }
        if sei.hProcess.is_invalid() {
            return false;
        }
        WaitForSingleObject(sei.hProcess, INFINITE);
        let mut code = 1u32;
        let _ = windows::Win32::System::Threading::GetExitCodeProcess(sei.hProcess, &mut code);
        let _ = CloseHandle(sei.hProcess);
        let msg = std::fs::read_to_string(shm::dir().join("micfx-setup.txt")).unwrap_or_default();
        *ERROR.lock().unwrap() = if code == 0 { String::new() } else { msg.trim().to_string() };
        log(&format!("setup {args}: exit {code} {msg}"));
        code == 0
    }
}

/// Backups of what was in each mic's slot before us.
#[derive(Serialize, Deserialize, Default)]
struct Backup {
    /// endpoint guid → (gfx clsid, name); None = the value wasn't there.
    slots: BTreeMap<String, (Option<String>, Option<String>)>,
}

fn backup_path() -> PathBuf {
    shm::dir().join("micfx-backup.json")
}

fn enable_privileges() {
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok).is_err() {
            return;
        }
        for name in [w!("SeRestorePrivilege"), w!("SeBackupPrivilege"), w!("SeTakeOwnershipPrivilege")] {
            let mut luid = LUID::default();
            if LookupPrivilegeValueW(None, name, &mut luid).is_ok() {
                let mut tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
                tp.Privileges[0].Luid = luid;
                tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
                let _ = AdjustTokenPrivileges(tok, false, Some(&tp), 0, None, None);
            }
        }
        let _ = CloseHandle(tok);
    }
}

/// Folder and page readable and writable by audiodg (LOCAL SERVICE) and the
/// user's aobs.
fn open_up(path: &std::path::Path, dir: bool) -> Result<(), String> {
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows::Win32::Security::{GetSecurityDescriptorDacl, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, ACL};
    // SYSTEM, admins, LOCAL SERVICE, signed-in users: full; inherited by files.
    let sddl = if dir { "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;LS)(A;OICI;FA;;;AU)" } else { "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;LS)(A;;FA;;;AU)" };
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(sddl), SDDL_REVISION_1, &mut sd, None).map_err(|e| e.to_string())?;
        let mut present = windows::Win32::Foundation::BOOL(0);
        let mut defaulted = windows::Win32::Foundation::BOOL(0);
        let mut dacl: *mut ACL = std::ptr::null_mut();
        GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted).map_err(|e| e.to_string())?;
        let p = HSTRING::from(path.as_os_str());
        let r = SetNamedSecurityInfoW(
            PCWSTR(p.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl),
            None,
        );
        let _ = windows::Win32::Foundation::LocalFree(windows::Win32::Foundation::HLOCAL(sd.0));
        if r != ERROR_SUCCESS {
            return Err(format!("ACL: {r:?}"));
        }
    }
    Ok(())
}

fn restart_audio() {
    use std::os::windows::process::CommandExt;
    // Restarting the endpoint builder restarts Windows Audio with it; the
    // second Start-Service makes sure it's back.
    let _ = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", "Restart-Service -Force AudioEndpointBuilder; Start-Service Audiosrv"])
        .creation_flags(0x0800_0000)
        .status();
}

/// `aobs --micfx-install <id>` / `--micfx-remove <id>` (elevated). Exit code
/// 0 = done; the reason otherwise goes to micfx-setup.txt.
pub fn setup_main(args: &[String]) -> Option<i32> {
    let (install, id) = match args.iter().position(|a| a == "--micfx-install" || a == "--micfx-remove") {
        Some(i) => (args[i] == "--micfx-install", args.get(i + 1).cloned().unwrap_or_default()),
        None => return None,
    };
    let _ = std::fs::create_dir_all(shm::dir());
    let r = if install { do_install(&id) } else { do_remove(&id) };
    let msg = match &r {
        Ok(()) => String::new(),
        Err(e) => e.clone(),
    };
    let _ = std::fs::write(shm::dir().join("micfx-setup.txt"), &msg);
    log(&format!("{} {id}: {}", if install { "install" } else { "remove" }, if msg.is_empty() { "ok" } else { &msg }));
    Some(if r.is_ok() { 0 } else { 1 })
}

fn do_install(id: &str) -> Result<(), String> {
    enable_privileges();
    let guid = endpoint_guid(id).ok_or("Не тот микрофон")?.to_string();
    // 1. the dll
    let dir = program_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Program Files: {e}"))?;
    let dll = dir.join(dll_name());
    if !dll.exists() {
        let tmp = std::env::temp_dir().join("aobs-micfx");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| format!("temp: {e}"))?;
        let zip = tmp.join("micfx.zip");
        std::fs::write(&zip, DLL_ZIP).map_err(|e| format!("zip: {e}"))?;
        let tar = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join(r"System32\tar.exe");
        let st = {
            use std::os::windows::process::CommandExt;
            std::process::Command::new(tar).arg("-xf").arg(&zip).arg("-C").arg(&tmp).creation_flags(0x0800_0000).status()
        }
        .map_err(|e| format!("unzip: {e}"))?;
        if !st.success() {
            return Err("Не распаковался эффект".into());
        }
        std::fs::copy(tmp.join("micfx.dll"), &dll).map_err(|e| format!("dll: {e}"))?;
        let _ = std::fs::remove_dir_all(&tmp);
    }
    // 2. the shared page, open to audiodg and the user
    let pd = shm::dir();
    std::fs::create_dir_all(&pd).map_err(|e| format!("ProgramData: {e}"))?;
    open_up(&pd, true)?;
    let page = shm::path();
    if std::fs::metadata(&page).map(|m| (m.len() as usize) < shm::SIZE).unwrap_or(true) {
        std::fs::write(&page, vec![0u8; shm::SIZE]).map_err(|e| format!("page: {e}"))?;
    }
    open_up(&page, false)?;
    // a fresh effect starts clean: no safe mode or failures left from the
    // build before
    if let Some(p) = shm::map() {
        p.flags.store(0, Relaxed);
        p.pending.store(0, Relaxed);
        p.live.store(0, Relaxed);
        p.apo_tick.store(0, Relaxed);
    }
    // 3. COM class and APO registration
    let dll_s = dll.to_string_lossy().to_string();
    let k = open(&format!(r"SOFTWARE\Classes\CLSID\{CLSID}"), true, false).ok_or("CLSID")?;
    set_sz(&k, "", "aobs mic");
    let k = open(&format!(r"SOFTWARE\Classes\CLSID\{CLSID}\InprocServer32"), true, false).ok_or("InprocServer32")?;
    set_sz(&k, "", &dll_s);
    set_sz(&k, "ThreadingModel", "Both");
    let k = open(&format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{CLSID}"), true, false).ok_or("APO key")?;
    set_sz(&k, "FriendlyName", "aobs mic");
    set_sz(&k, "Copyright", "aobs, MIT");
    set_dword(&k, "MajorVersion", 1);
    set_dword(&k, "MinorVersion", 0);
    set_dword(&k, "Flags", 15);
    set_dword(&k, "MinInputConnections", 1);
    set_dword(&k, "MaxInputConnections", 1);
    set_dword(&k, "MinOutputConnections", 1);
    set_dword(&k, "MaxOutputConnections", 1);
    set_dword(&k, "MaxInstances", u32::MAX);
    set_dword(&k, "NumAPOInterfaces", 1);
    set_sz(&k, "APOInterface0", IID_APO);
    // 4. unsigned effects allowed
    if let Some(k) = open(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Audio", false, true) {
        if get_dword(&k, "DisableProtectedAudioDG") != Some(1) {
            set_dword(&k, "DisableProtectedAudioDG", 1);
        }
    }
    // 5. the mic's effect slot (keeping what was there)
    let path = fx_path(id).ok_or("Не тот микрофон")?;
    let fx = open(&path, false, true).ok_or("Нет доступа к настройкам микрофона")?;
    if FX_NEW.iter().any(|n| get_sz(&fx, n).is_some()) {
        return Err("Этот микрофон пока не поддерживается".into());
    }
    let mut b: Backup = std::fs::read_to_string(backup_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let cur = get_sz(&fx, FX_GFX);
    if !cur.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(CLSID)) {
        b.slots.insert(guid, (cur, get_sz(&fx, FX_NAME)));
        let _ = std::fs::write(backup_path(), serde_json::to_string_pretty(&b).unwrap_or_default());
    }
    if !set_sz(&fx, FX_GFX, CLSID) {
        return Err("Не получилось записать эффект".into());
    }
    set_sz(&fx, FX_NAME, "aobs mic");
    drop(fx);
    // 6. audio picks it up after a restart
    restart_audio();
    // 7. being heard wins: if the mic won't open with the effect in it, put
    //    back what was there before telling the user anything
    if let Err(e) = mic_works(id) {
        log(&format!("mic doesn't open with the effect ({e}): rolling back"));
        let _ = restore_slot(id);
        restart_audio();
        let back = mic_works(id).map(|_| "works again").unwrap_or("still silent");
        log(&format!("after rollback the mic {back}"));
        return Err("Микрофон с эффектом не открылся — вернул как было".into());
    }
    // 8. older builds' dlls, if nothing holds them any more
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with("micfx-") && n.ends_with(".dll") && n != dll_name() {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    Ok(())
}

/// The mic opens and records (a few tries: audio is still coming back up
/// after the restart).
fn mic_works(id: &str) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..6 {
        match crate::audio::mic_opens(id, 600) {
            Ok(frames) => {
                let fx = page().map(|p| (p.live.load(Relaxed), p.apo_tick.load(Relaxed) != 0)).unwrap_or_default();
                log(&format!("mic check: {frames} frames, effect live {} ran {}", fx.0, fx.1));
                return Ok(());
            }
            Err(e) => last = e,
        }
        std::thread::sleep(Duration::from_millis(900));
    }
    Err(last)
}

fn do_remove(id: &str) -> Result<(), String> {
    enable_privileges();
    restore_slot(id)?;
    restart_audio();
    Ok(())
}

/// Put back what the mic's effect slot held before us (registry only).
fn restore_slot(id: &str) -> Result<(), String> {
    let guid = endpoint_guid(id).ok_or("Не тот микрофон")?.to_string();
    let path = fx_path(id).ok_or("Не тот микрофон")?;
    let fx = open(&path, false, true).ok_or("Нет доступа к настройкам микрофона")?;
    let mut b: Backup = std::fs::read_to_string(backup_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    match b.slots.remove(&guid) {
        Some((gfx, name)) => {
            match gfx {
                Some(g) => {
                    set_sz(&fx, FX_GFX, &g);
                }
                None => del(&fx, FX_GFX),
            }
            match name {
                Some(n) => {
                    set_sz(&fx, FX_NAME, &n);
                }
                None => del(&fx, FX_NAME),
            }
        }
        None => {
            if get_sz(&fx, FX_GFX).is_some_and(|g| g.eq_ignore_ascii_case(CLSID)) {
                del(&fx, FX_GFX);
                del(&fx, FX_NAME);
            }
        }
    }
    drop(fx);
    let _ = std::fs::write(backup_path(), serde_json::to_string_pretty(&b).unwrap_or_default());
    Ok(())
}
