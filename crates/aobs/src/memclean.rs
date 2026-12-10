//! Freeing memory: what programs hold but don't use, the file cache, the
//! low-priority cache, the registry's cache, identical pages merged.
//!
//! Windows lets only an admin do it. aobs runs without admin, so the first
//! cleaning asks once and makes a scheduled task with the highest rights
//! that runs `aobs --purge-ram` on demand; from then on a click starts that
//! task, no prompt. The task's name carries a hash of the exe's path: a
//! moved aobs makes a new one (and drops the old).

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{s, w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID, WAIT_OBJECT_0};
use windows::Win32::Security::{AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::SetSystemFileCacheSize;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetExitCodeProcess, OpenEventW, OpenProcessToken, ResetEvent, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Set by the cleaning process when it's done.
const DONE_EVENT: PCWSTR = w!("Local\\aobs-ram-purged");
/// How long the result stays shown.
const SHOW: Duration = Duration::from_secs(5);

/// What the cleaning row shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    Idle,
    Busy,
    /// Done: this many bytes more are free.
    Freed(u64),
    /// Admin refused, or the task didn't run.
    Failed,
}

static BUSY: AtomicBool = AtomicBool::new(false);
/// When the last cleaning ended and what it freed (None: failed).
static LAST: Mutex<Option<(Instant, Option<u64>)>> = Mutex::new(None);
static VERSION: AtomicU64 = AtomicU64::new(0);

pub fn view() -> View {
    if BUSY.load(Relaxed) {
        return View::Busy;
    }
    match *LAST.lock().unwrap() {
        Some((t, r)) if t.elapsed() < SHOW => r.map_or(View::Failed, View::Freed),
        _ => View::Idle,
    }
}

/// Bumped when a cleaning starts or ends.
pub fn version() -> u64 {
    VERSION.load(Relaxed)
}

/// The short result next to the row: "…", "−1,2 ГБ", "Не вышло".
pub fn badge() -> Option<String> {
    match view() {
        View::Idle => None,
        View::Busy => Some("…".into()),
        View::Freed(b) => Some(format!("−{}", size(b))),
        View::Failed => Some(crate::i18n::tr("Не вышло").into()),
    }
}

/// "1,2 ГБ", "350 МБ".
pub fn size(b: u64) -> String {
    let gb = b as f64 / (1u64 << 30) as f64;
    if gb >= 1.0 {
        crate::tf!("{} ГБ", crate::sysstats::comma(format!("{gb:.1}")))
    } else {
        crate::tf!("{} МБ", b >> 20)
    }
}

/// Clean, on a worker thread. A second click while it runs does nothing.
pub fn start() {
    if BUSY.swap(true, Relaxed) {
        return;
    }
    VERSION.fetch_add(1, Relaxed);
    let _ = std::thread::Builder::new().name("aobs-purge-ram".into()).spawn(|| {
        let before = avail();
        let ok = run();
        // The freed pages show up as available a moment later.
        std::thread::sleep(Duration::from_millis(400));
        let freed = avail().saturating_sub(before);
        *LAST.lock().unwrap() = Some((Instant::now(), ok.then_some(freed)));
        BUSY.store(false, Relaxed);
        VERSION.fetch_add(1, Relaxed);
        crate::applog::line(&format!("purge ram: ok {ok}, freed {} MB", freed >> 20));
    });
}

/// Start the task and wait for it; no task (first time, aobs moved): make
/// it, which asks for admin and cleans right away.
fn run() -> bool {
    unsafe {
        let Ok(ev) = CreateEventW(None, true, false, DONE_EVENT) else { return false };
        let _ = ResetEvent(ev);
        let ran = Command::new("schtasks")
            .args(["/Run", "/TN", &task_name()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .is_ok_and(|s| s.success());
        let ok = if ran { WaitForSingleObject(ev, 30_000) == WAIT_OBJECT_0 } else { elevated("--purge-ram-setup") };
        let _ = CloseHandle(ev);
        ok
    }
}

fn avail() -> u64 {
    unsafe {
        let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        if GlobalMemoryStatusEx(&mut m).is_ok() {
            m.ullAvailPhys
        } else {
            0
        }
    }
}

/// `\aobs\ram-<hash of the exe's path>`.
fn task_name() -> String {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
    let h = exe.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    format!("\\aobs\\ram-{h:08x}")
}

/// Run this exe with `args` as admin and wait; true when it exits with 0.
fn elevated(args: &str) -> bool {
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
        if ShellExecuteExW(&mut sei).is_err() || sei.hProcess.is_invalid() {
            return false;
        }
        WaitForSingleObject(sei.hProcess, INFINITE);
        let mut code = 1u32;
        let _ = GetExitCodeProcess(sei.hProcess, &mut code);
        let _ = CloseHandle(sei.hProcess);
        code == 0
    }
}

// ------------------------------------------------ the elevated side --

/// `aobs --purge-ram` (the task) / `--purge-ram-setup` (first time, as
/// admin: make the task, then clean). Exit code, or None for other args.
pub fn helper_main(args: &[String]) -> Option<i32> {
    let setup = args.iter().any(|a| a == "--purge-ram-setup");
    if !setup && !args.iter().any(|a| a == "--purge-ram") {
        return None;
    }
    let made = !setup || make_task();
    purge();
    unsafe {
        if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, DONE_EVENT) {
            let _ = SetEvent(ev);
            let _ = CloseHandle(ev);
        }
    }
    Some(if made { 0 } else { 1 })
}

/// What a click frees: the programs' unused memory, the file cache, the
/// low-priority cache, the registry's cache, identical pages merged. The
/// active cache and unsaved pages stay (dropping them makes the PC stall).
fn purge() {
    type NtSet = unsafe extern "system" fn(u32, *mut core::ffi::c_void, u32) -> i32;
    const MEMORY_LIST: u32 = 80;
    const COMBINE: u32 = 130;
    const REGISTRY: u32 = 155;
    const EMPTY_WORKING_SETS: u32 = 2;
    const PURGE_LOW_PRIORITY_STANDBY: u32 = 5;
    #[repr(C)]
    struct Combine {
        handle: HANDLE,
        pages: usize,
        flags: u32,
    }
    enable_privileges();
    unsafe {
        let Ok(nt) = GetModuleHandleW(w!("ntdll.dll")) else { return };
        let Some(f) = GetProcAddress(nt, s!("NtSetSystemInformation")) else { return };
        let set: NtSet = std::mem::transmute(f);
        let mut cmd = EMPTY_WORKING_SETS;
        set(MEMORY_LIST, &mut cmd as *mut u32 as _, 4);
        let _ = SetSystemFileCacheSize(usize::MAX, usize::MAX, 0);
        let mut cmd = PURGE_LOW_PRIORITY_STANDBY;
        set(MEMORY_LIST, &mut cmd as *mut u32 as _, 4);
        set(REGISTRY, std::ptr::null_mut(), 0);
        let mut c = Combine { handle: HANDLE::default(), pages: 0, flags: 0 };
        set(COMBINE, &mut c as *mut Combine as _, std::mem::size_of::<Combine>() as u32);
    }
}

fn enable_privileges() {
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok).is_err() {
            return;
        }
        for name in [w!("SeProfileSingleProcessPrivilege"), w!("SeIncreaseQuotaPrivilege")] {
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

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The on-demand task with the highest rights, for the signed-in user (only
/// while signed in). Old ones (aobs moved) go.
fn make_task() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    let name = task_name();
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>aobs: free memory</Description></RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT2M</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>--purge-ram</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        user = xml_escape(&user),
        exe = xml_escape(&exe.to_string_lossy()),
    );
    // schtasks wants the file in UTF-16 with its mark.
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(|u| u.to_le_bytes()));
    let file = std::env::temp_dir().join("aobs-ram-task.xml");
    if std::fs::write(&file, bytes).is_err() {
        return false;
    }
    let schtasks = |args: &[&str]| Command::new("schtasks").args(args).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW).output();
    let ok = schtasks(&["/Create", "/TN", &name, "/XML", &file.to_string_lossy(), "/F"]).is_ok_and(|o| o.status.success());
    let _ = std::fs::remove_file(&file);
    // Tasks made for an aobs that lived elsewhere.
    if let Ok(o) = schtasks(&["/Query", "/FO", "CSV", "/NH"]) {
        let list = String::from_utf8_lossy(&o.stdout);
        let mut old: Vec<String> = Vec::new();
        for line in list.lines() {
            let first = line.split(',').next().unwrap_or("").trim_matches('"');
            if first.to_lowercase().starts_with("\\aobs\\ram-") && !first.eq_ignore_ascii_case(&name) && !old.iter().any(|o| o == first) {
                old.push(first.to_string());
            }
        }
        for t in old {
            let _ = schtasks(&["/Delete", "/TN", &t, "/F"]);
        }
    }
    ok
}
