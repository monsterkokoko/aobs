//! "Teams sound on the stream".
//!
//! Discord's screen share doesn't pick up the new Teams' sound (it plays from
//! helper processes Discord can't hook into). Windows 10 has no per-app
//! loopback (that came with build 20348), so we take the long way round:
//!
//!   1. route the chosen apps (and their child processes) to a virtual cable
//!      (VB-CABLE) — the same per-app setting as Settings → Sound → "App
//!      volume and device preferences";
//!   2. loopback-capture the cable;
//!   3. play it on the user's own output from our own process — the screen
//!      share hears us like any other app, and the user hears Teams as usual.
//!
//! A real output can't stand in for the cable: loopback is taken *after* the
//! endpoint volume (checked on a Realtek: muted → pure silence), so the spare
//! speakers would have to play out loud.
//!
//! VB-CABLE ships inside the exe, untouched; switching the feature on without
//! a cable runs its own installer (UAC prompt).
//!
//! Everything is undone when switched off. Routing is persisted by Windows,
//! so the apps we touched are written down (`audio-routed.json`) before
//! routing them: if aobs dies or the app was closed meanwhile, `sweep` puts
//! them back the next time they run.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::core::{w, IInspectable, IUnknown, Interface, GUID, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateActive, EDataFlow, ERole,
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

// -------------------------------------------------------------- status --

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Status {
    /// Not running (switched off, or on but no call yet).
    Idle = 0,
    /// The cable installer is open.
    Installing = 1,
    /// No cable, the installer was declined or failed.
    NoCable = 2,
    /// Installed, but Windows shows the device only after a reboot.
    NeedsReboot = 3,
    /// Teams → cable → us → the user's output.
    Running = 4,
}

static STATUS: AtomicU8 = AtomicU8::new(0);
/// Is the cable there: 0 = not checked yet, 1 = no, 2 = yes.
static CABLE: AtomicU8 = AtomicU8::new(0);
static INSTALLING: AtomicBool = AtomicBool::new(false);
/// The installer ran (successfully) in this session.
static INSTALLED: AtomicBool = AtomicBool::new(false);
/// The VB-CABLE setup is open to remove the driver.
static REMOVING: AtomicBool = AtomicBool::new(false);
/// A relayed app is playing on a real output, past the cable: the new Teams
/// picks its speaker by id when a call starts and ignores per-app routing,
/// so the user has to choose the cable in Teams itself.
static BYPASS: AtomicBool = AtomicBool::new(false);

/// The VB-CABLE setup is open for removal.
pub fn removing() -> bool {
    REMOVING.load(Ordering::Relaxed)
}

/// Teams (or another relayed app) plays past the cable right now.
pub fn bypass() -> bool {
    BYPASS.load(Ordering::Relaxed)
}

pub fn status() -> Status {
    match STATUS.load(Ordering::Relaxed) {
        1 => Status::Installing,
        2 => Status::NoCable,
        3 => Status::NeedsReboot,
        4 => Status::Running,
        _ => Status::Idle,
    }
}

/// Is a cable installed (None = not checked yet; see `check_cable`).
pub fn cable_present() -> Option<bool> {
    match CABLE.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

fn set_cable(present: bool) {
    CABLE.store(if present { 2 } else { 1 }, Ordering::Relaxed);
}

/// Look for the cable on a worker thread (a few ms of COM; not on the UI).
pub fn check_cable(device: String) {
    std::thread::spawn(move || {
        let _com = Com::init();
        if let Ok(en) = enumerator() {
            set_cable(find_cable(&en, &device).is_some());
        }
    });
}

fn set_status(s: Status) {
    // While the installer is open, that's the news.
    if INSTALLING.load(Ordering::Relaxed) && s != Status::Installing {
        return;
    }
    STATUS.store(s as u8, Ordering::Relaxed);
}

fn no_cable_status() -> Status {
    if INSTALLED.load(Ordering::Relaxed) {
        Status::NeedsReboot
    } else {
        Status::NoCable
    }
}

fn log(msg: &str) {
    if std::env::var_os("AOBS_TRACE").is_some() || cfg!(debug_assertions) {
        eprintln!("aobs audio: {msg}");
    }
}

struct Com;
impl Com {
    fn init() -> Option<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok().then_some(Self)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

// ------------------------------------------------------------- devices --

struct Dev {
    id: String,
    name: String,
    dev: IMMDevice,
}

fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn dev_info(dev: IMMDevice) -> Option<Dev> {
    unsafe {
        let p = dev.GetId().ok()?;
        let id = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        let name = dev
            .OpenPropertyStore(STGM_READ)
            .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName))
            .map(|v| v.to_string())
            .unwrap_or_default();
        Some(Dev { id: id?, name, dev })
    }
}

fn devices(en: &IMMDeviceEnumerator, flow: EDataFlow) -> Vec<Dev> {
    let mut out = Vec::new();
    unsafe {
        let Ok(col) = en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else { return out };
        for i in 0..col.GetCount().unwrap_or(0) {
            if let Some(d) = col.Item(i).ok().and_then(dev_info) {
                out.push(d);
            }
        }
    }
    out
}

fn default_dev(en: &IMMDeviceEnumerator, flow: EDataFlow, role: ERole) -> Option<Dev> {
    unsafe { en.GetDefaultAudioEndpoint(flow, role) }.ok().and_then(dev_info)
}

/// VB-CABLE's two ends: "CABLE Input" (an output) and "CABLE Output" (a mic).
fn is_cable(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("vb-audio virtual cable") || n.starts_with("cable in") || n.starts_with("cable output")
}

/// Where the apps are sent: the output the user named (substring), else the
/// VB-CABLE input.
fn find_cable(en: &IMMDeviceEnumerator, wanted: &str) -> Option<Dev> {
    let wanted = wanted.trim().to_lowercase();
    let mut all = devices(en, eRender);
    if !wanted.is_empty() {
        return all.into_iter().find(|d| d.name.to_lowercase().contains(&wanted));
    }
    // Plain stereo "CABLE Input" before "CABLE In 16ch".
    all.retain(|d| is_cable(&d.name));
    all.sort_by_key(|d| !d.name.to_lowercase().starts_with("cable input"));
    all.into_iter().next()
}

// ------------------------------------------------ where the user listens --

/// The output the user picked to hear the relay on (MMDevice id); "" = the
/// Windows default. Read by the relay once a second, so a change takes
/// effect without restarting it (and without touching the routing).
static OUT: Mutex<String> = Mutex::new(String::new());

pub fn set_output(id: &str) {
    let mut o = OUT.lock().unwrap_or_else(|e| e.into_inner());
    if *o != id {
        *o = id.to_string();
    }
}

fn output() -> String {
    OUT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Real outputs (no cables) for the picker, refreshed off-thread.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Outputs {
    /// (MMDevice id, name)
    pub list: Vec<(String, String)>,
    /// The Windows default output's name ("" if none or not looked yet).
    pub default: String,
}

static OUTPUTS: Mutex<Option<Outputs>> = Mutex::new(None);
static LISTING: AtomicBool = AtomicBool::new(false);

/// The last list (empty until the first `refresh_outputs` finished).
pub fn outputs() -> Outputs {
    OUTPUTS.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// Look the outputs up again on a worker thread (a few ms of COM).
pub fn refresh_outputs() {
    if LISTING.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        if let Some(_com) = Com::init() {
            if let Ok(en) = enumerator() {
                let list = devices(&en, eRender)
                    .into_iter()
                    .filter(|d| !is_cable(&d.name))
                    .map(|d| (d.id, d.name))
                    .collect();
                let default = default_dev(&en, eRender, eConsole).map(|d| d.name).unwrap_or_default();
                *OUTPUTS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Outputs { list, default });
            }
        }
        LISTING.store(false, Ordering::Relaxed);
    });
}

/// Where the relay plays: the picked output while it's plugged in, else
/// the Windows default.
fn pick_listen(en: &IMMDeviceEnumerator) -> Option<Dev> {
    let want = output();
    if !want.is_empty() {
        if let Some(d) = devices(en, eRender).into_iter().find(|d| d.id == want && !is_cable(&d.name)) {
            return Some(d);
        }
    }
    default_dev(en, eRender, eConsole)
}

// ------------------------------------------------ system default devices --

/// `IPolicyConfig` (undocumented, stable since Windows 7): sets the default
/// device — what the Sound control panel calls.
fn set_default(id: &str, role: ERole) -> bool {
    const CLSID: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    type SetDefaultFn = unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT;
    unsafe {
        let Ok(u) = CoCreateInstance::<_, IUnknown>(&CLSID, None, CLSCTX_ALL) else { return false };
        let mut p = std::ptr::null_mut();
        if u.query(&IID, &mut p).is_err() || p.is_null() {
            return false;
        }
        let pc = IUnknown::from_raw(p);
        let vt = *(pc.as_raw() as *const *const usize);
        let f: SetDefaultFn = std::mem::transmute(*vt.add(13));
        let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
        f(pc.as_raw(), PCWSTR(wide.as_ptr()), role.0).is_ok()
    }
}

/// Windows tends to make a freshly installed audio device the default — then
/// the user would hear nothing and their mic would be the cable. The
/// defaults from before the install are kept here and put back once.
#[derive(Serialize, Deserialize, Default)]
struct Defaults {
    /// (flow, role, device id)
    list: Vec<(i32, i32, String)>,
}

fn defaults_path() -> PathBuf {
    crate::config::path().with_file_name("audio-defaults.json")
}

fn remember_defaults(en: &IMMDeviceEnumerator) {
    let mut d = Defaults::default();
    for flow in [eRender, eCapture] {
        for role in [eConsole, eMultimedia, eCommunications] {
            if let Some(dev) = default_dev(en, flow, role) {
                if !is_cable(&dev.name) {
                    d.list.push((flow.0, role.0, dev.id));
                }
            }
        }
    }
    if let Ok(s) = serde_json::to_string(&d) {
        let _ = std::fs::write(defaults_path(), s);
    }
}

/// If the cable took over a default, give it back (once per install).
fn restore_defaults(en: &IMMDeviceEnumerator) {
    let Some(d) = std::fs::read_to_string(defaults_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Defaults>(&s).ok())
    else {
        return;
    };
    if find_cable(en, "").is_none() {
        return; // not there yet (reboot pending): keep the file, look later
    }
    for (flow, role, id) in &d.list {
        let (flow, role) = (EDataFlow(*flow), ERole(*role));
        if let Some(now) = default_dev(en, flow, role) {
            if is_cable(&now.name) {
                let ok = set_default(id, role);
                log(&format!("cable took the default ({}), put back: {ok}", now.name));
            }
        }
    }
    let _ = std::fs::remove_file(defaults_path());
}

// ----------------------------------------------------------- installer --

static CABLE_ZIP: &[u8] = include_bytes!("../assets/VBCABLE_Driver_Pack46.zip");

/// Is a cable there? If not, run the bundled VB-CABLE installer (UAC prompt;
/// the user clicks "Install Driver"). Returns at once; work is on a thread.
pub fn ensure_cable(device: String) {
    if INSTALLING.swap(true, Ordering::Relaxed) {
        return;
    }
    // Right away, so the UI never sees a stale "no cable" in between.
    STATUS.store(Status::Installing as u8, Ordering::Relaxed);
    std::thread::spawn(move || {
        let _com = Com::init();
        let present = enumerator().is_ok_and(|en| {
            let found = find_cable(&en, &device).is_some();
            set_cable(found);
            if !found {
                remember_defaults(&en);
            }
            found
        });
        if present {
            STATUS.store(Status::Idle as u8, Ordering::Relaxed);
        } else {
            STATUS.store(Status::Installing as u8, Ordering::Relaxed);
            let ok = run_setup().map_err(|e| log(&format!("cable install: {e}"))).is_ok();
            INSTALLED.fetch_or(ok, Ordering::Relaxed);
            // The new device can take a few seconds to show up.
            let mut found = false;
            for _ in 0..10 {
                found = enumerator().is_ok_and(|en| {
                    restore_defaults(&en);
                    find_cable(&en, &device).is_some()
                });
                if found {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            set_cable(found);
            log(&format!("installer done (ok {ok}), cable visible: {found}"));
            STATUS.store(if found { Status::Idle } else { no_cable_status() } as u8, Ordering::Relaxed);
        }
        INSTALLING.store(false, Ordering::Relaxed);
    });
}

/// Open the bundled VB-CABLE setup so the user can click "Remove Driver"
/// (UAC prompt). The relay must be off by then. Returns at once.
pub fn uninstall_cable(device: String) {
    if INSTALLING.load(Ordering::Relaxed) || REMOVING.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(move || {
        let _com = Com::init();
        if let Err(e) = run_setup() {
            log(&format!("cable removal: {e}"));
        }
        // The device can take a moment to go.
        let mut found = true;
        for _ in 0..10 {
            found = enumerator().is_ok_and(|en| find_cable(&en, &device).is_some());
            if !found {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        set_cable(found);
        log(&format!("setup closed, cable still there: {found}"));
        REMOVING.store(false, Ordering::Relaxed);
    });
}

fn wide_path(p: &std::path::Path) -> Vec<u16> {
    p.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect()
}

/// VB-CABLE's own setup window: it has both "Install Driver" and "Remove
/// Driver". Blocks until it's closed.
fn run_setup() -> Result<(), String> {
    let dir = std::env::temp_dir().join("aobs-vbcable");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let zip = dir.join("VBCABLE_Driver_Pack46.zip");
    std::fs::write(&zip, CABLE_ZIP).map_err(|e| e.to_string())?;
    // Windows' own bsdtar unpacks zip files.
    let tar = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join(r"System32\tar.exe");
    let st = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new(tar)
            .arg("-xf")
            .arg(&zip)
            .arg("-C")
            .arg(&dir)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .status()
            .map_err(|e| e.to_string())?
    };
    if !st.success() {
        return Err(format!("unzip failed: {st}"));
    }
    let file = wide_path(&dir.join("VBCABLE_Setup_x64.exe"));
    let cwd = wide_path(&dir);
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(file.as_ptr()),
            lpDirectory: PCWSTR(cwd.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut sei).map_err(|e| format!("setup didn't start: {e}"))?;
        if !sei.hProcess.is_invalid() {
            WaitForSingleObject(sei.hProcess, INFINITE);
            let _ = CloseHandle(sei.hProcess);
        }
    }
    Ok(())
}

// -------------------------------------------------- per-app routing --

/// `Windows.Media.Internal.AudioPolicyConfig` — what the Settings page and
/// EarTrumpet use. Undocumented; the interface id changed in 21H2.
const IID_POLICY_DOWNLEVEL: GUID = GUID::from_u128(0x2a59116d_6c4f_45e0_a74f_707e3fef9258);
const IID_POLICY_21H2: GUID = GUID::from_u128(0xab3d4648_e242_459f_b02f_541c70306324);
/// vtable slots: IUnknown(3) + IInspectable(3) + 19 others.
const SLOT_SET: usize = 25;
const SLOT_GET: usize = 26;

type SetFn = unsafe extern "system" fn(*mut c_void, u32, i32, i32, *mut c_void) -> HRESULT;
type GetFn = unsafe extern "system" fn(*mut c_void, u32, i32, i32, *mut *mut c_void) -> HRESULT;

struct Policy(IUnknown);

impl Policy {
    fn new() -> Option<Self> {
        unsafe {
            let f: IInspectable =
                RoGetActivationFactory(&HSTRING::from("Windows.Media.Internal.AudioPolicyConfig")).ok()?;
            for iid in [IID_POLICY_21H2, IID_POLICY_DOWNLEVEL] {
                let mut p = std::ptr::null_mut();
                if f.query(&iid, &mut p).is_ok() && !p.is_null() {
                    return Some(Self(IUnknown::from_raw(p)));
                }
            }
            None
        }
    }

    unsafe fn slot<T: Copy>(&self, i: usize) -> T {
        let vt = *(self.0.as_raw() as *const *const usize);
        std::mem::transmute_copy(&*vt.add(i))
    }

    /// `device` = MMDevice id, or "" for "Default".
    fn set(&self, pid: u32, device: &str) -> bool {
        let h = if device.is_empty() { HSTRING::new() } else { HSTRING::from(render_path(device)) };
        let mut ok = true;
        for role in [eConsole, eMultimedia, eCommunications] {
            unsafe {
                let f: SetFn = self.slot(SLOT_SET);
                let raw: *mut c_void = std::mem::transmute_copy(&h);
                // E_INVALIDARG until the process has opened audio once.
                let hr = f(self.0.as_raw(), pid, eRender.0, role.0, raw);
                ok &= hr.is_ok() || role == eCommunications; // optional on some builds
            }
        }
        ok
    }

    /// The app's own choice ("" = Default), as an MMDevice id.
    fn get(&self, pid: u32) -> String {
        unsafe {
            let f: GetFn = self.slot(SLOT_GET);
            let mut h = HSTRING::new();
            if f(self.0.as_raw(), pid, eRender.0, eConsole.0, &mut h as *mut HSTRING as *mut *mut c_void).is_err() {
                return String::new();
            }
            mmdevice_id(&h.to_string())
        }
    }
}

const RENDER_IFACE: &str = "{e6327cad-dcec-4949-ae8a-991e976a79d2}";

fn render_path(id: &str) -> String {
    format!(r"\\?\SWD#MMDEVAPI#{id}#{RENDER_IFACE}")
}

fn mmdevice_id(path: &str) -> String {
    let p = path.trim_start_matches(r"\\?\SWD#MMDEVAPI#");
    p.split('#').next().unwrap_or("").to_string()
}

// ---------------------------------------------------------- processes --

/// pid → (parent pid, lower-case exe).
fn processes() -> HashMap<u32, (u32, String)> {
    let mut out = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let exe = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
            out.insert(e.th32ProcessID, (e.th32ParentProcessID, exe));
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// The chosen apps and everything they started (new Teams plays sound from
/// msedgewebview2 / module-host children).
fn app_tree(procs: &HashMap<u32, (u32, String)>, apps: &HashSet<String>) -> Vec<(u32, String)> {
    // Never ourselves: our own playback going into the cable would loop.
    let own = std::process::id();
    let mut picked: HashSet<u32> =
        procs.iter().filter(|(&pid, (_, exe))| pid != own && apps.contains(exe)).map(|(&pid, _)| pid).collect();
    loop {
        let more: Vec<u32> = procs
            .iter()
            .filter(|(pid, (ppid, _))| {
                **pid != own && !picked.contains(*pid) && picked.contains(ppid) && **pid != *ppid
            })
            .map(|(&pid, _)| pid)
            .collect();
        if more.is_empty() {
            break;
        }
        picked.extend(more);
    }
    picked.into_iter().map(|pid| (pid, procs[&pid].1.clone())).collect()
}

// ------------------------------------------- what we have to undo --

/// exe → the device it was set to before we touched it ("" = Default).
fn ledger_path() -> PathBuf {
    crate::config::path().with_file_name("audio-routed.json")
}

fn load_ledger() -> BTreeMap<String, String> {
    std::fs::read_to_string(ledger_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_ledger(l: &BTreeMap<String, String>) {
    if l.is_empty() {
        let _ = std::fs::remove_file(ledger_path());
    } else if let Ok(s) = serde_json::to_string_pretty(l) {
        let _ = std::fs::write(ledger_path(), s);
    }
}

/// Anything left routed from an earlier run (crash, app closed while on)?
pub fn needs_sweep() -> bool {
    ledger_path().exists()
}

/// Put back the routing of apps that are running now and still listed in
/// the ledger. Call only while the relay is off.
pub fn sweep() {
    let mut ledger = load_ledger();
    if ledger.is_empty() {
        return;
    }
    let _com = Com::init();
    let Some(policy) = Policy::new() else { return };
    let mut done = HashSet::new();
    for (pid, (_, exe)) in processes() {
        if let Some(prev) = ledger.get(&exe) {
            if policy.set(pid, prev) {
                done.insert(exe);
            }
        }
    }
    if !done.is_empty() {
        ledger.retain(|exe, _| !done.contains(exe));
        save_ledger(&ledger);
    }
}

// --------------------------------------------------------------- relay --

pub struct Relay {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Relay {
    /// `apps`: lower-case exe names; `device`: output to route through
    /// (name substring, "" = VB-CABLE).
    pub fn start(apps: HashSet<String>, device: String) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::Builder::new()
            .name("aobs-audio".into())
            .spawn(move || run(&s, &apps, &device))
            .ok();
        Self { stop, thread }
    }
}

impl Drop for Relay {
    /// Stops the relay and undoes the routing (blocks a few ms).
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        BYPASS.store(false, Ordering::Relaxed);
        set_status(Status::Idle);
    }
}

/// Per run of the relay thread: who we routed, so we can undo it.
struct Router {
    policy: Option<Policy>,
    apps: HashSet<String>,
    /// pid → exe, routed to `to`.
    routed: HashMap<u32, String>,
    /// pids Windows refused so far (no audio yet): retried, logged once.
    refused: HashSet<u32>,
    /// Every process of the apps seen by the last `update`.
    tree: HashSet<u32>,
    to: String,
    ledger: BTreeMap<String, String>,
}

impl Router {
    fn new(apps: &HashSet<String>) -> Self {
        let policy = Policy::new();
        if policy.is_none() {
            log("per-app routing API not available");
        }
        Self {
            policy,
            apps: apps.clone(),
            routed: HashMap::new(),
            refused: HashSet::new(),
            tree: HashSet::new(),
            to: String::new(),
            ledger: load_ledger(),
        }
    }

    /// Route every (new) process of the apps to `to`.
    fn update(&mut self, to: &str) {
        let Some(policy) = &self.policy else { return };
        if to != self.to {
            self.routed.clear(); // re-route everything to the new device
            self.to = to.to_string();
        }
        let procs = processes();
        self.routed.retain(|pid, exe| procs.get(pid).is_some_and(|(_, e)| e == exe));
        self.refused.retain(|pid| procs.contains_key(pid));
        // Windows only routes a process that has opened audio, and refuses
        // the rest: those are simply tried again next time.
        let tree = app_tree(&procs, &self.apps);
        self.tree = tree.iter().map(|(pid, _)| *pid).collect();
        for (pid, exe) in tree {
            if self.routed.contains_key(&pid) {
                continue;
            }
            let new_entry = !self.ledger.contains_key(&exe);
            if new_entry {
                let prev = policy.get(pid);
                // Never remember the cable as "theirs".
                let prev = if prev == to { String::new() } else { prev };
                self.ledger.insert(exe.clone(), prev);
                save_ledger(&self.ledger); // before routing: survives a crash
            }
            if policy.set(pid, to) {
                log(&format!("routed {exe} ({pid})"));
                self.refused.remove(&pid);
                self.routed.insert(pid, exe);
            } else {
                if new_entry {
                    self.ledger.remove(&exe);
                    save_ledger(&self.ledger);
                }
                if self.refused.insert(pid) {
                    log(&format!("{exe} ({pid}) has no audio yet, will retry"));
                }
            }
        }
    }

    fn undo(&mut self) {
        let Some(policy) = &self.policy else { return };
        let mut done = HashSet::new();
        // Every running process of a ledger exe, not just the ones we saw.
        for (pid, (_, exe)) in processes() {
            if let Some(prev) = self.ledger.get(&exe) {
                if policy.set(pid, prev) {
                    done.insert(exe);
                }
            }
        }
        self.ledger.retain(|exe, _| !done.contains(exe));
        save_ledger(&self.ledger);
        self.routed.clear();
        self.to.clear();
    }
}

/// Loopback is taken after the endpoint volume: keep the cable at 100 %,
/// unmuted, while we use it; put the user's setting back after.
struct LevelGuard {
    vol: IAudioEndpointVolume,
    was_muted: bool,
    was_level: f32,
}

impl LevelGuard {
    fn new(dev: &IMMDevice) -> Option<Self> {
        unsafe {
            let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
            let was_muted = vol.GetMute().ok()?.as_bool();
            let was_level = vol.GetMasterVolumeLevelScalar().ok()?;
            let _ = vol.SetMute(false, std::ptr::null());
            let _ = vol.SetMasterVolumeLevelScalar(1.0, std::ptr::null());
            Some(Self { vol, was_muted, was_level })
        }
    }
}

impl Drop for LevelGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = self.vol.SetMasterVolumeLevelScalar(self.was_level, std::ptr::null());
            let _ = self.vol.SetMute(self.was_muted, std::ptr::null());
        }
    }
}

fn run(stop: &AtomicBool, apps: &HashSet<String>, device: &str) {
    let Some(_com) = Com::init() else { return };
    let mut router = Router::new(apps);
    while !stop.load(Ordering::Relaxed) {
        if let Err(e) = session(stop, &mut router, device) {
            log(&e);
            // Device gone / no cable yet: try again in a moment.
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(1500) && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    router.undo();
}

/// One pass with a fixed pair of devices. Returns Ok when the output to
/// play on changed (caller starts over), Err on device trouble.
fn session(stop: &AtomicBool, router: &mut Router, device: &str) -> Result<(), String> {
    let en = enumerator().map_err(|e| e.to_string())?;
    restore_defaults(&en);
    let found = find_cable(&en, device);
    set_cable(found.is_some());
    let Some(cable) = found else {
        router.undo();
        BYPASS.store(false, Ordering::Relaxed);
        set_status(no_cable_status());
        return Err("no cable to route through".into());
    };
    let listen = pick_listen(&en).ok_or("no default output")?;
    if listen.id == cable.id {
        // Listening on the cable itself: relaying would just feed it back.
        router.undo();
        BYPASS.store(false, Ordering::Relaxed);
        set_status(Status::NoCable);
        return Err("the default output is the cable itself".into());
    }
    log(&format!("{:?} → {} → {}", router.apps, cable.name, listen.name));
    // Pumping only while some routed app is alive; asleep otherwise
    // (one process scan a second).
    let mut pump: Option<(Pump, Option<LevelGuard>)> = None;
    let mut next_check = Instant::now();
    // Seconds in a row an app was / wasn't heard past the cable: a short
    // notification sound shouldn't flip the warning.
    let (mut past, mut clear) = (0u32, 0u32);
    while !stop.load(Ordering::Relaxed) {
        if Instant::now() >= next_check {
            next_check = Instant::now() + Duration::from_secs(1);
            router.update(&cable.id);
            if playing_past(&en, &cable.id, &router.tree) {
                (past, clear) = (past + 1, 0);
            } else {
                (past, clear) = (0, clear + 1);
            }
            if past == 3 {
                log("an app plays past the cable (its own speaker choice)");
                BYPASS.store(true, Ordering::Relaxed);
            } else if clear >= 3 {
                BYPASS.store(false, Ordering::Relaxed);
            }
            // The default moved, the picked output came / went, or the user
            // picked another one: start over on the new pair.
            let now = pick_listen(&en).map(|d| d.id);
            if now.as_deref() != Some(listen.id.as_str()) {
                return Ok(());
            }
            if router.routed.is_empty() {
                pump = None;
            } else if pump.is_none() {
                let level = LevelGuard::new(&cable.dev);
                pump = Some((Pump::new(&cable.dev, &listen.dev).map_err(|e| e.to_string())?, level));
            }
            set_status(if pump.is_some() { Status::Running } else { Status::Idle });
        }
        match pump.as_mut() {
            Some((p, _)) => {
                p.step().map_err(|e| e.to_string())?;
                std::thread::sleep(Duration::from_millis(4));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    Ok(())
}

/// Does any of `pids` have a playing session on a real output (not a
/// cable)? That's an app that picked its own speaker, out of our reach.
fn playing_past(en: &IMMDeviceEnumerator, cable_id: &str, pids: &HashSet<u32>) -> bool {
    if pids.is_empty() {
        return false;
    }
    for d in devices(en, eRender) {
        if d.id == cable_id || is_cable(&d.name) {
            continue;
        }
        unsafe {
            let Ok(mgr) = d.dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(list) = mgr.GetSessionEnumerator() else { continue };
            for i in 0..list.GetCount().unwrap_or(0) {
                let Ok(s) = list.GetSession(i) else { continue };
                if s.GetState().ok() != Some(AudioSessionStateActive) {
                    continue;
                }
                let pid = s.cast::<IAudioSessionControl2>().and_then(|c| c.GetProcessId());
                if pid.is_ok_and(|p| pids.contains(&p)) {
                    return true;
                }
            }
        }
    }
    false
}

/// Loopback of one device → render on another.
struct Pump {
    cap_client: IAudioClient,
    cap: IAudioCaptureClient,
    ren_client: IAudioClient,
    ren: IAudioRenderClient,
    ren_frames: u32,
    block: usize,
    /// Kept in the render buffer as a cushion against jitter.
    cushion: u32,
    /// Above this much queued, drop input (latency would only grow).
    max_queue: u32,
    /// Debug: audible frames relayed since the last report.
    heard: u64,
    dropped: u64,
    peak: f32,
    float: bool,
    report_at: Instant,
}

impl Pump {
    fn new(src: &IMMDevice, dst: &IMMDevice) -> windows::core::Result<Self> {
        Self::open(src, dst, true, 20, 80)
    }

    /// `loopback`: what `src` plays; else what `src` (a mic) hears.
    /// `cushion_ms` / `max_ms`: lead-in and most queued in the output.
    fn open(src: &IMMDevice, dst: &IMMDevice, loopback: bool, cushion_ms: u32, max_ms: u32) -> windows::core::Result<Self> {
        unsafe {
            let cap_client: IAudioClient = src.Activate(CLSCTX_ALL, None)?;
            let fmt = cap_client.GetMixFormat()?;
            let r = Self::init(dst, cap_client, fmt, loopback, cushion_ms, max_ms);
            CoTaskMemFree(Some(fmt as *const c_void));
            r
        }
    }

    unsafe fn init(dst: &IMMDevice, cap_client: IAudioClient, fmt: *mut WAVEFORMATEX, loopback: bool, cushion_ms: u32, max_ms: u32) -> windows::core::Result<Self> {
        const HNS_MS: i64 = 10_000;
        let flags = if loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
        cap_client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200 * HNS_MS, 0, fmt, None)?;
        let cap: IAudioCaptureClient = cap_client.GetService()?;

        let ren_client: IAudioClient = dst.Activate(CLSCTX_ALL, None)?;
        // Same format as the capture; Windows converts rate/channels for us.
        ren_client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            100 * HNS_MS,
            0,
            fmt,
            None,
        )?;
        let ren: IAudioRenderClient = ren_client.GetService()?;
        let ren_frames = ren_client.GetBufferSize()?;
        let rate = (*fmt).nSamplesPerSec;
        let block = (*fmt).nBlockAlign as usize;

        cap_client.Start()?;
        ren_client.Start()?;
        Ok(Self {
            cap_client,
            cap,
            ren_client,
            ren,
            ren_frames,
            block,
            cushion: rate * cushion_ms / 1000,
            max_queue: (rate * max_ms / 1000).min(ren_frames),
            heard: 0,
            dropped: 0,
            peak: 0.0,
            float: (*fmt).wBitsPerSample == 32,
            report_at: Instant::now(),
        })
    }

    fn step(&mut self) -> windows::core::Result<()> {
        unsafe {
            while self.cap.GetNextPacketSize()? > 0 {
                let mut data = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                self.cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let queued = self.ren_client.GetCurrentPadding()?;
                if queued < self.max_queue {
                    let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                    // Starting from empty: lead with a little silence, so
                    // the next packet arrives before this one runs out.
                    let free = self.ren_frames - queued;
                    let lead = if queued == 0 { self.cushion.min(free) } else { 0 };
                    let n = frames.min(free - lead);
                    if lead + n > 0 {
                        let out = self.ren.GetBuffer(lead + n)?;
                        let lead_bytes = lead as usize * self.block;
                        std::ptr::write_bytes(out, 0, lead_bytes);
                        let body = out.add(lead_bytes);
                        if silent {
                            std::ptr::write_bytes(body, 0, n as usize * self.block);
                        } else {
                            std::ptr::copy_nonoverlapping(data, body, n as usize * self.block);
                        }
                        self.ren.ReleaseBuffer(lead + n, 0)?;
                    }
                }
                if queued >= self.max_queue {
                    self.dropped += frames as u64;
                } else if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 {
                    self.heard += frames as u64;
                    if self.float && cfg!(debug_assertions) {
                        let n = frames as usize * self.block / 4;
                        let s = std::slice::from_raw_parts(data as *const f32, n);
                        self.peak = s.iter().fold(self.peak, |m, x| m.max(x.abs()));
                    }
                }
                self.cap.ReleaseBuffer(frames)?;
            }
        }
        if self.report_at.elapsed() >= Duration::from_secs(1) {
            if self.heard + self.dropped > 0 {
                log(&format!("relayed {} frames, dropped {}, peak {:.3}", self.heard, self.dropped, self.peak));
            }
            self.heard = 0;
            self.dropped = 0;
            self.peak = 0.0;
            self.report_at = Instant::now();
        }
        Ok(())
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        unsafe {
            let _ = self.cap_client.Stop();
            let _ = self.ren_client.Stop();
        }
    }
}

// ------------------------------------------------------ hear yourself --

/// "Послушать себя": the microphone, after its effects, into the default
/// output, on its own thread, until dropped.
pub struct Listen {
    stop: Arc<AtomicBool>,
    th: Option<JoinHandle<()>>,
}

impl Listen {
    /// `mic`: MMDevice id ("" = the default communications mic).
    pub fn start(mic: String) -> Listen {
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let th = std::thread::Builder::new()
            .name("aobs-listen".into())
            .spawn(move || {
                let Some(_com) = Com::init() else { return };
                while !st.load(Ordering::Relaxed) {
                    let r = (|| -> Result<(), String> {
                        let en = enumerator().map_err(|e| e.to_string())?;
                        let src = if mic.is_empty() {
                            default_dev(&en, eCapture, eCommunications).ok_or("no mic")?.dev
                        } else {
                            unsafe { en.GetDevice(&HSTRING::from(mic.as_str())) }.map_err(|e| e.to_string())?
                        };
                        let dst = default_dev(&en, eRender, eConsole).ok_or("no output")?;
                        let mut pump = Pump::open(&src, &dst.dev, false, 10, 40).map_err(|e| e.to_string())?;
                        while !st.load(Ordering::Relaxed) {
                            pump.step().map_err(|e| e.to_string())?;
                            std::thread::sleep(Duration::from_millis(4));
                        }
                        Ok(())
                    })();
                    if let Err(e) = r {
                        log(&format!("listen: {e}"));
                        // device gone / audio restarting: try again shortly
                        for _ in 0..10 {
                            if st.load(Ordering::Relaxed) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
            })
            .ok();
        Listen { stop, th }
    }
}

impl Drop for Listen {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.th.take() {
            let _ = t.join();
        }
    }
}

/// Open the mic `id` the way any app would and record for `ms`: Ok(frames
/// captured), or why it wouldn't open. Used after putting the mic effect in,
/// to roll it back when the mic stops working.
pub fn mic_opens(id: &str, ms: u64) -> Result<u64, String> {
    let _com = Com::init();
    unsafe {
        let en = enumerator().map_err(|e| format!("enumerator: {e}"))?;
        let dev = en.GetDevice(&HSTRING::from(id)).map_err(|e| format!("device: {e}"))?;
        let c: IAudioClient = dev.Activate(CLSCTX_ALL, None).map_err(|e| format!("activate: {e}"))?;
        let fmt = c.GetMixFormat().map_err(|e| format!("format: {e}"))?;
        let r = c.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, fmt, None);
        CoTaskMemFree(Some(fmt as *const c_void));
        r.map_err(|e| format!("initialize: {e}"))?;
        let cap: IAudioCaptureClient = c.GetService().map_err(|e| format!("capture: {e}"))?;
        c.Start().map_err(|e| format!("start: {e}"))?;
        let mut frames = 0u64;
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(ms) {
            while cap.GetNextPacketSize().unwrap_or(0) > 0 {
                let mut data = std::ptr::null_mut();
                let (mut n, mut flags) = (0u32, 0u32);
                if cap.GetBuffer(&mut data, &mut n, &mut flags, None, None).is_err() {
                    break;
                }
                frames += n as u64;
                let _ = cap.ReleaseBuffer(n);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = c.Stop();
        Ok(frames)
    }
}

/// Active microphones: (MMDevice id, name, is the default communications mic).
pub fn mics() -> Vec<(String, String, bool)> {
    let Some(_com) = Com::init() else { return Vec::new() };
    let Ok(en) = enumerator() else { return Vec::new() };
    let def = default_dev(&en, eCapture, eCommunications).map(|d| d.id).unwrap_or_default();
    devices(&en, eCapture)
        .into_iter()
        .filter(|d| !is_cable(&d.name))
        .map(|d| {
            let is_def = d.id == def;
            (d.id, d.name, is_def)
        })
        .collect()
}

// --------------------------------------------------------------- probe --

/// `aobs --audio-sweep`: put back what the ledger lists (debug helper).
pub fn sweep_now() {
    sweep();
    println!("ledger now: {:?}", load_ledger());
}

/// `aobs --install-cable`: the installer flow, blocking (debug helper).
pub fn install_cable_now() {
    ensure_cable(String::new());
    std::thread::sleep(Duration::from_millis(200));
    while INSTALLING.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
    }
    println!("status: {:?}", status());
}

/// `aobs --audio-tone`: six 1 s bursts of a quiet 440 Hz tone, each on a
/// fresh stream to "the default output" (a stand-in for Teams in tests).
pub fn tone() {
    let Some(_com) = Com::init() else { return };
    for _ in 0..6 {
        tone_burst();
    }
}

fn tone_burst() {
    unsafe {
        let r = (|| -> windows::core::Result<()> {
            let en = enumerator()?;
            let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
            println!("tone → {:?}", dev_info(dev.clone()).map(|d| d.name));
            let c: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
            let fmt = c.GetMixFormat()?;
            let (rate, ch) = ((*fmt).nSamplesPerSec, (*fmt).nChannels as usize);
            c.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, fmt, None)?;
            CoTaskMemFree(Some(fmt as *const c_void));
            let rc: IAudioRenderClient = c.GetService()?;
            let total = c.GetBufferSize()?;
            c.Start()?;
            let mut ph = 0f32;
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(1) {
                let free = total - c.GetCurrentPadding()?;
                if free > 0 {
                    let p = rc.GetBuffer(free)? as *mut f32;
                    for i in 0..free as usize {
                        let v = 0.05 * (ph * std::f32::consts::TAU).sin();
                        ph = (ph + 440.0 / rate as f32).fract();
                        for k in 0..ch {
                            *p.add(i * ch + k) = v;
                        }
                    }
                    rc.ReleaseBuffer(free, 0)?;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            c.Stop()
        })();
        if let Err(e) = r {
            println!("tone: {e}");
        }
    }
}

/// `aobs --audio-relay-test <exe> <secs>`: run the relay for that long.
pub fn relay_test() {
    let mut args = std::env::args().skip_while(|a| a != "--audio-relay-test").skip(1);
    let exe = args.next().unwrap_or_else(|| "ms-teams.exe".into()).to_lowercase();
    let secs: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(10);
    let r = Relay::start(HashSet::from([exe]), String::new());
    for _ in 0..secs {
        std::thread::sleep(Duration::from_secs(1));
        println!("status: {:?}", status());
    }
    drop(r);
    println!("stopped; ledger now: {:?}", load_ledger());
}

/// `aobs --audio-probe [exe]` (debug build prints to the console): devices,
/// the routing API, and where the exe's processes are routed.
pub fn probe() {
    let Some(_com) = Com::init() else { return println!("COM init failed") };
    let en = enumerator().expect("enumerator");
    for flow in [eRender, eCapture] {
        for role in [eConsole, eCommunications] {
            println!("default {}/{}: {:?}", flow.0, role.0, default_dev(&en, flow, role).map(|d| d.name));
        }
    }
    for d in devices(&en, eRender) {
        println!("  output: {}  [{}]{}", d.name, d.id, if is_cable(&d.name) { "  <- cable" } else { "" });
    }
    let policy = Policy::new();
    println!("routing API: {}", if policy.is_some() { "OK" } else { "MISSING" });
    if let Some(exe) = std::env::args().skip_while(|a| a != "--audio-probe").nth(1) {
        let procs = processes();
        let apps = HashSet::from([exe.to_lowercase()]);
        for (pid, exe) in app_tree(&procs, &apps) {
            println!("  {exe} ({pid}) routed to: {:?}", policy.as_ref().map(|p| p.get(pid)));
        }
    }
    println!("ledger: {:?}", load_ledger());
}
