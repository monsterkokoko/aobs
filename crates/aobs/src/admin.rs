//! aobs as admin. A window that runs as admin (Steam set to "Run as
//! administrator", and every game it starts) gets keys past a plain aobs:
//! Windows gives its key hook nothing while such a window is in front, and
//! keys it sends don't reach it. Run as admin too, aobs sees them all.
//!
//! The record is a scheduled task with the highest rights that starts this
//! exe. A plain start (shortcut, Start menu, sign-in) finds it and runs it
//! instead: admin with no UAC prompt each time. Making or dropping the task
//! asks once. Its name carries a hash of the exe's path: a moved aobs simply
//! starts plain again.

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// The helper that makes / drops the task (`--run-as-admin on|off`).
const HELPER: &str = "--run-as-admin";

/// This process runs as admin.
pub fn elevated() -> bool {
    static ONCE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ONCE.get_or_init(|| unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut e = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            tok,
            TokenElevation,
            Some(&mut e as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(tok);
        ok && e.TokenIsElevated != 0
    })
}

/// `\aobs\admin-<hash of the exe's path>`.
fn task_name() -> String {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
    let h = exe.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    format!("\\aobs\\admin-{h:08x}")
}

fn schtasks(args: &[&str]) -> bool {
    Command::new("schtasks")
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success())
}

/// aobs starts as admin (the task is there).
pub fn is_on() -> bool {
    schtasks(&["/Query", "/TN", &task_name()])
}

/// Start the admin copy through the task; false if it didn't start.
pub fn start_task() -> bool {
    schtasks(&["/Run", "/TN", &task_name()])
}

/// A plain start while the task is there: hand over to it. True if this
/// process should step aside.
pub fn hand_over() -> bool {
    if elevated() || std::env::var_os("AOBS_PLAIN").is_some() || !is_on() {
        return false;
    }
    let ok = start_task();
    crate::applog::line(&format!("plain start: admin copy through the task {}", if ok { "started" } else { "failed, staying plain" }));
    ok
}

/// Make or drop the task (asks for admin unless this already is one).
/// Blocks while UAC waits: call off the UI thread. Returns `is_on()` after.
pub fn set(on: bool) -> bool {
    let done = if elevated() { if on { make_task() } else { drop_task() } } else { run_elevated(&format!("{HELPER} {}", if on { "on" } else { "off" })) };
    crate::applog::line(&format!("run as admin {}: {}", if on { "on" } else { "off" }, if done { "done" } else { "declined or failed" }));
    is_on()
}

/// Run this exe with `args` as admin and wait; true when it exits with 0.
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

/// `aobs --run-as-admin on|off` (as admin). Exit code, or None for other args.
pub fn helper_main(args: &[String]) -> Option<i32> {
    let mode = args.iter().skip_while(|a| *a != HELPER).nth(1)?;
    let ok = if mode == "on" { make_task() } else { drop_task() };
    Some(if ok { 0 } else { 1 })
}

fn drop_task() -> bool {
    !is_on() || schtasks(&["/Delete", "/TN", &task_name(), "/F"])
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// On demand only, for the signed-in user, with the highest rights. Never
/// stopped by time or battery, normal priority (a task's default is lower),
/// and a start while one runs goes through: that copy finds the running one
/// and opens its window, like a second plain start does.
fn make_task() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let dir = exe.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>aobs as admin</Description></RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <WorkingDirectory>{dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#,
        user = xml_escape(&user),
        exe = xml_escape(&exe.to_string_lossy()),
        dir = xml_escape(&dir),
    );
    // schtasks wants the file in UTF-16 with its mark.
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(|u| u.to_le_bytes()));
    let file = std::env::temp_dir().join("aobs-admin-task.xml");
    if std::fs::write(&file, bytes).is_err() {
        return false;
    }
    let ok = schtasks(&["/Create", "/TN", &task_name(), "/XML", &file.to_string_lossy(), "/F"]);
    let _ = std::fs::remove_file(&file);
    ok
}

/// As admin, let plain processes still reach us: a second start asking to
/// open the window, Explorer coming back (tray icons re-added), the tray
/// icon's clicks. Windows drops these messages from a plain process to an
/// admin one unless they're let through.
pub fn let_messages_in(msgs: &[u32]) {
    use windows::Win32::UI::WindowsAndMessaging::{ChangeWindowMessageFilter, RegisterWindowMessageW, MSGFLT_ADD};
    if !elevated() {
        return;
    }
    unsafe {
        let created = RegisterWindowMessageW(w!("TaskbarCreated"));
        for &m in msgs.iter().chain([created].iter()) {
            let _ = ChangeWindowMessageFilter(m, MSGFLT_ADD);
        }
    }
}

/// The SDDL for something plain processes of this user must open while we
/// run as admin (the agents' pipe): system, admins and this user, at any
/// integrity. None when not admin (Windows' default is right then).
pub fn open_to_user_sddl() -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{TokenUser, TOKEN_USER};
    if !elevated() {
        return None;
    }
    unsafe {
        let mut tok = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).ok()?;
        let mut buf = vec![0u8; 256];
        let mut len = 0u32;
        let ok = GetTokenInformation(tok, TokenUser, Some(buf.as_mut_ptr().cast()), buf.len() as u32, &mut len).is_ok();
        let _ = CloseHandle(tok);
        if !ok {
            return None;
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut s).ok()?;
        let sid = s.to_string().ok();
        let _ = LocalFree(HLOCAL(s.0.cast()));
        Some(format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{})S:(ML;;NW;;;LW)", sid?))
    }
}

/// Start a program with the plain user's rights (Explorer's), not ours: what
/// aobs opens as admin shouldn't run as admin too. `line`: the whole command
/// line. False if it didn't start.
pub fn spawn_plain(line: &str, dir: Option<&std::path::Path>) -> bool {
    use windows::core::PWSTR;
    use windows::Win32::Security::{
        DuplicateTokenEx, SecurityImpersonation, TokenPrimary, TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY,
        TOKEN_DUPLICATE,
    };
    use windows::Win32::System::Threading::{
        CreateProcessWithTokenW, OpenProcess, CREATE_PROCESS_LOGON_FLAGS, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION,
        PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
    unsafe {
        let shell = GetShellWindow();
        if shell.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(shell, Some(&mut pid));
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut tok = HANDLE::default();
        let got = OpenProcessToken(p, TOKEN_DUPLICATE, &mut tok).is_ok();
        let _ = CloseHandle(p);
        if !got {
            return false;
        }
        let mut prim = HANDLE::default();
        let access = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT | TOKEN_ADJUST_SESSIONID;
        let dup = DuplicateTokenEx(tok, access, None, SecurityImpersonation, TokenPrimary, &mut prim).is_ok();
        let _ = CloseHandle(tok);
        if !dup {
            return false;
        }
        let mut cmd: Vec<u16> = line.encode_utf16().chain(Some(0)).collect();
        let dir = dir.map(|d| HSTRING::from(d.as_os_str()));
        let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        let ok = CreateProcessWithTokenW(
            prim,
            CREATE_PROCESS_LOGON_FLAGS(0),
            PCWSTR::null(),
            PWSTR(cmd.as_mut_ptr()),
            PROCESS_CREATION_FLAGS(0),
            None,
            dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            &si,
            &mut pi,
        )
        .is_ok();
        let _ = CloseHandle(prim);
        if ok {
            let _ = CloseHandle(pi.hThread);
            let _ = CloseHandle(pi.hProcess);
        }
        ok
    }
}

/// `"a b" "c"`: a command line from its parts.
pub fn command_line<S: AsRef<str>>(parts: &[S]) -> String {
    parts.iter().map(|p| format!("\"{}\"", p.as_ref())).collect::<Vec<_>>().join(" ")
}

/// Open a file, program, shortcut or link with the plain user's rights:
/// Explorer opens it as if it were double-clicked there.
pub fn open_plain(target: &str) -> bool {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    spawn_plain(&command_line(&[format!(r"{windir}\explorer.exe"), target.to_string()]), None)
}
