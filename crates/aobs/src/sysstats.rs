//! What Task Manager shows (CPU, memory, GPU, disk, network) and the
//! temperatures Windows gives without a driver: the ACPI thermal zone (the
//! CPU on most laptops) and the GPU's own sensor (the same one Task Manager
//! reads, `D3DKMT` adapter perf data).
//!
//! Sampled on a worker thread, only while something shows it: `touch` keeps
//! it going for a few seconds, `get` reads the latest numbers.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::i18n::tr;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW, PDH_FMT,
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_MORE_DATA,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

/// One thing that can be shown.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Stat {
    Cpu,
    Ram,
    Gpu,
    Disk,
    Net,
    CpuTemp,
    GpuTemp,
}

impl Stat {
    pub const ALL: [Stat; 7] = [Stat::Cpu, Stat::Ram, Stat::Gpu, Stat::Disk, Stat::Net, Stat::CpuTemp, Stat::GpuTemp];

    /// Name in the config.
    pub fn key(self) -> &'static str {
        match self {
            Stat::Cpu => "cpu",
            Stat::Ram => "ram",
            Stat::Gpu => "gpu",
            Stat::Disk => "disk",
            Stat::Net => "net",
            Stat::CpuTemp => "cpu_temp",
            Stat::GpuTemp => "gpu_temp",
        }
    }

    pub fn from_key(k: &str) -> Option<Stat> {
        Stat::ALL.into_iter().find(|s| s.key() == k)
    }

    pub fn index(self) -> u8 {
        Stat::ALL.iter().position(|s| *s == self).unwrap_or(0) as u8
    }

    pub fn from_index(i: u8) -> Stat {
        Stat::ALL[i as usize % Stat::ALL.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            Stat::Cpu => tr("Процессор"),
            Stat::Ram => tr("Память"),
            Stat::Gpu => tr("Видеокарта"),
            Stat::Disk => tr("Диск"),
            Stat::Net => tr("Сеть"),
            Stat::CpuTemp => tr("Температура процессора"),
            Stat::GpuTemp => tr("Температура видеокарты"),
        }
    }

    pub fn is_temp(self) -> bool {
        matches!(self, Stat::CpuTemp | Stat::GpuTemp)
    }
}

/// The latest numbers (None: this PC doesn't give it, or not measured yet).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    /// Percent.
    pub cpu: Option<f32>,
    /// Percent, used and total bytes.
    pub ram: Option<(f32, u64, u64)>,
    pub gpu: Option<f32>,
    /// The busiest disk's active time, percent.
    pub disk: Option<f32>,
    /// Bytes per second: received, sent.
    pub net: Option<(f64, f64)>,
    /// °C.
    pub cpu_temp: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub cpu_name: String,
    pub gpu_name: String,
}

impl Stats {
    /// 0..1 for the meter (None: nothing to show).
    pub fn level(&self, s: Stat) -> Option<f32> {
        let v = match s {
            Stat::Cpu => self.cpu? / 100.0,
            Stat::Ram => self.ram?.0 / 100.0,
            Stat::Gpu => self.gpu? / 100.0,
            Stat::Disk => self.disk? / 100.0,
            // Log scale: 10 KB/s … 100 MB/s.
            Stat::Net => {
                let (d, u) = self.net?;
                (((d + u).max(1.0).log10() as f32 - 4.0) / 4.0).max(0.0)
            }
            // 30 … 100 °C.
            Stat::CpuTemp => (self.cpu_temp? - 30.0) / 70.0,
            Stat::GpuTemp => (self.gpu_temp? - 30.0) / 70.0,
        };
        Some(v.clamp(0.0, 1.0))
    }

    /// The value with its unit ("42%", "71 °C", "↓ 2,4 МБ/с").
    pub fn text(&self, s: Stat) -> Option<String> {
        Some(match s {
            Stat::Cpu => format!("{}%", self.cpu?.round()),
            Stat::Ram => format!("{}%", self.ram?.0.round()),
            Stat::Gpu => format!("{}%", self.gpu?.round()),
            Stat::Disk => format!("{}%", self.disk?.round()),
            Stat::Net => format!("↓ {}", rate(self.net?.0)),
            Stat::CpuTemp => format!("{} °C", self.cpu_temp?.round()),
            Stat::GpuTemp => format!("{} °C", self.gpu_temp?.round()),
        })
    }

    /// The number alone, as short as it gets (a tray icon has room for
    /// three characters): "42", "71", "2.4" (MB/s).
    pub fn short(&self, s: Stat) -> Option<String> {
        Some(match s {
            Stat::Net => {
                let mb = self.net?.0 / 1e6;
                if mb < 0.05 {
                    "0".into()
                } else if mb < 9.95 {
                    format!("{mb:.1}")
                } else {
                    format!("{}", mb.round().min(999.0))
                }
            }
            Stat::Ram => format!("{}", self.ram?.0.round()),
            _ => {
                let v = match s {
                    Stat::Cpu => self.cpu?,
                    Stat::Gpu => self.gpu?,
                    Stat::Disk => self.disk?,
                    Stat::CpuTemp => self.cpu_temp?,
                    _ => self.gpu_temp?,
                };
                format!("{}", v.round().min(999.0))
            }
        })
    }

    /// One line with the details (settings subtitle, tooltip).
    pub fn detail(&self, s: Stat) -> Option<String> {
        Some(match s {
            Stat::Ram => {
                let (pct, used, total) = self.ram?;
                tf!("{}% · {} из {} ГБ", pct.round(), gb(used), gb(total))
            }
            Stat::Net => {
                let (d, u) = self.net?;
                format!("↓ {} · ↑ {}", rate(d), rate(u))
            }
            _ => return self.text(s),
        })
    }
}

fn gb(b: u64) -> String {
    comma(format!("{:.1}", b as f64 / (1u64 << 30) as f64))
}

/// Bytes per second → "2,4 МБ/с", "310 КБ/с".
pub fn rate(b: f64) -> String {
    if b >= 1e6 {
        tf!("{} МБ/с", comma(format!("{:.1}", b / 1e6)))
    } else {
        tf!("{} КБ/с", (b / 1e3).round())
    }
}

/// A decimal comma, as Russian and Ukrainian write it; English keeps the point.
pub fn comma(s: String) -> String {
    if crate::i18n::get() == crate::i18n::Lang::En {
        s
    } else {
        s.replace('.', ",")
    }
}

// ------------------------------------------------------------ the worker --

/// Keep sampling this long after the last `touch`.
const KEEP: Duration = Duration::from_secs(6);
const EVERY: Duration = Duration::from_millis(1500);
/// Idle this long: let go of the counters.
const RELEASE: Duration = Duration::from_secs(60);

struct Shared {
    stats: Mutex<Stats>,
    touched: Mutex<Option<Instant>>,
}

static SHARED: OnceLock<Shared> = OnceLock::new();
/// Bumped each sample (to see that something changed).
static VERSION: AtomicU64 = AtomicU64::new(0);

fn shared() -> &'static Shared {
    SHARED.get_or_init(|| {
        let _ = std::thread::Builder::new().name("aobs-stats".into()).spawn(worker);
        Shared { stats: Mutex::new(Stats::default()), touched: Mutex::new(None) }
    })
}

/// Something shows the numbers: keep them fresh for a few seconds.
pub fn touch() {
    if let Ok(mut t) = shared().touched.lock() {
        *t = Some(Instant::now());
    }
}

pub fn get() -> Stats {
    SHARED.get().and_then(|s| s.stats.lock().ok().map(|s| s.clone())).unwrap_or_default()
}

pub fn version() -> u64 {
    VERSION.load(Ordering::Relaxed)
}

fn worker() {
    let mut sampler: Option<Sampler> = None;
    let mut idle_since = Instant::now();
    loop {
        let wanted = SHARED
            .get()
            .and_then(|s| s.touched.lock().ok().and_then(|t| *t))
            .is_some_and(|t| t.elapsed() < KEEP);
        if !wanted {
            if sampler.is_some() && idle_since.elapsed() > RELEASE {
                sampler = None;
            }
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        idle_since = Instant::now();
        let s = sampler.get_or_insert_with(Sampler::new);
        let stats = s.sample();
        if let Some(sh) = SHARED.get() {
            if let Ok(mut m) = sh.stats.lock() {
                *m = stats;
            }
        }
        VERSION.fetch_add(1, Ordering::Relaxed);
        std::thread::sleep(EVERY);
    }
}

struct Sampler {
    query: isize,
    gpu: isize,
    disk: isize,
    rx: isize,
    tx: isize,
    zone: isize,
    zone_k: isize,
    cpu_last: Option<(u64, u64)>,
    cpu_name: String,
    /// GPU names by LUID, with their own memory (the biggest one is the
    /// discrete card: its temperature is the one shown).
    gpu_names: Vec<((u32, i32), String, u64)>,
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

impl Sampler {
    fn new() -> Self {
        let mut s = Sampler {
            query: 0,
            gpu: 0,
            disk: 0,
            rx: 0,
            tx: 0,
            zone: 0,
            zone_k: 0,
            cpu_last: None,
            cpu_name: cpu_name(),
            gpu_names: gpu_names(),
        };
        unsafe {
            let mut q = 0isize;
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut q) == 0 {
                s.query = q;
                let add = |path: PCWSTR| {
                    let mut c = 0isize;
                    if PdhAddEnglishCounterW(q, path, 0, &mut c) == 0 {
                        c
                    } else {
                        0
                    }
                };
                s.gpu = add(w!("\\GPU Engine(*)\\Utilization Percentage"));
                s.disk = add(w!("\\PhysicalDisk(*)\\% Idle Time"));
                s.rx = add(w!("\\Network Interface(*)\\Bytes Received/sec"));
                s.tx = add(w!("\\Network Interface(*)\\Bytes Sent/sec"));
                s.zone = add(w!("\\Thermal Zone Information(*)\\High Precision Temperature"));
                s.zone_k = add(w!("\\Thermal Zone Information(*)\\Temperature"));
                // Rates need two samples: the first one now.
                PdhCollectQueryData(q);
            }
        }
        s.cpu_times();
        std::thread::sleep(Duration::from_millis(400));
        s
    }

    /// CPU busy share since the last call.
    fn cpu_times(&mut self) -> Option<f32> {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()? };
        let (idle, total) = (ft(idle), ft(kernel) + ft(user));
        let last = self.cpu_last.replace((idle, total));
        let (i0, t0) = last?;
        let dt = total.saturating_sub(t0);
        if dt == 0 {
            return None;
        }
        let busy = dt.saturating_sub(idle.saturating_sub(i0));
        Some((busy as f32 / dt as f32 * 100.0).clamp(0.0, 100.0))
    }

    fn sample(&mut self) -> Stats {
        let mut st = Stats { cpu: self.cpu_times(), cpu_name: self.cpu_name.clone(), ..Default::default() };
        unsafe {
            let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut m).is_ok() && m.ullTotalPhys > 0 {
                let used = m.ullTotalPhys - m.ullAvailPhys;
                st.ram = Some((used as f32 / m.ullTotalPhys as f32 * 100.0, used, m.ullTotalPhys));
            }
        }
        let mut adapters: Vec<((u32, i32), f32)> = Vec::new();
        if self.query != 0 && unsafe { PdhCollectQueryData(self.query) } == 0 {
            // GPU: per engine, all processes summed; an adapter is as busy
            // as its busiest engine (Task Manager's number).
            let mut engines: Vec<(String, f64)> = Vec::new();
            for (name, v) in values(self.gpu) {
                let Some(at) = name.find("luid_") else { continue };
                let key = name[at..].to_string();
                match engines.iter_mut().find(|(k, _)| *k == key) {
                    Some(e) => e.1 += v,
                    None => engines.push((key, v)),
                }
            }
            for (k, v) in &engines {
                let Some(luid) = parse_luid(k) else { continue };
                let v = (*v as f32).clamp(0.0, 100.0);
                match adapters.iter_mut().find(|(l, _)| *l == luid) {
                    Some(a) => a.1 = a.1.max(v),
                    None => adapters.push((luid, v)),
                }
            }
            if self.gpu != 0 {
                st.gpu = Some(adapters.iter().map(|a| a.1).fold(0.0, f32::max));
            }
            let disks: Vec<f64> = values(self.disk).into_iter().filter(|(n, _)| n != "_Total").map(|(_, v)| v).collect();
            if !disks.is_empty() {
                let idle = disks.iter().copied().fold(f64::MAX, f64::min);
                st.disk = Some((100.0 - idle).clamp(0.0, 100.0) as f32);
            }
            if self.rx != 0 {
                let sum = |c| values(c).iter().map(|(_, v)| v.max(0.0)).sum::<f64>();
                st.net = Some((sum(self.rx), sum(self.tx)));
            }
            // Tenths of a kelvin (older builds: whole kelvins).
            let zones = values(self.zone);
            let c = if !zones.is_empty() {
                zones.iter().map(|(_, v)| *v / 10.0 - 273.15).fold(f64::MIN, f64::max)
            } else {
                values(self.zone_k).iter().map(|(_, v)| *v - 273.15).fold(f64::MIN, f64::max)
            };
            if (5.0..130.0).contains(&c) {
                st.cpu_temp = Some(c as f32);
            }
        }
        // GPU temperature: the card with the most memory of its own (the
        // discrete one; an APU's graphics report the CPU die). Asleep, it
        // tells nothing.
        let temps = gpu_temps();
        let main = self.gpu_names.iter().max_by_key(|g| g.2);
        match main {
            Some((luid, name, _)) => {
                st.gpu_name = name.clone();
                st.gpu_temp = temps.iter().find(|t| t.0 == *luid).map(|t| t.1);
            }
            None => st.gpu_temp = temps.iter().map(|t| t.1).reduce(f32::max),
        }
        st
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe { PdhCloseQuery(self.query) };
        }
    }
}

/// "luid_0x00000000_0x0000D1E5_phys_0_…" → (low, high).
fn parse_luid(k: &str) -> Option<(u32, i32)> {
    let mut it = k.strip_prefix("luid_")?.split('_');
    let hi = u32::from_str_radix(it.next()?.trim_start_matches("0x"), 16).ok()?;
    let lo = u32::from_str_radix(it.next()?.trim_start_matches("0x"), 16).ok()?;
    Some((lo, hi as i32))
}

/// A wildcard counter's instances and values.
fn values(counter: isize) -> Vec<(String, f64)> {
    if counter == 0 {
        return Vec::new();
    }
    // Double, and no clamping at 100 (GPU engines are summed).
    let fmt = PDH_FMT(0x200 | 0x8000);
    unsafe {
        let (mut size, mut count) = (0u32, 0u32);
        let r = PdhGetFormattedCounterArrayW(counter, fmt, &mut size, &mut count, None);
        if r != PDH_MORE_DATA || size == 0 {
            return Vec::new();
        }
        // u64-aligned buffer of `size` bytes.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
        if PdhGetFormattedCounterArrayW(counter, fmt, &mut size, &mut count, Some(items)) != 0 {
            return Vec::new();
        }
        let items = std::slice::from_raw_parts(items, count as usize);
        items
            .iter()
            .filter(|it| it.FmtValue.CStatus <= 1) // valid or new data
            .map(|it| (it.szName.to_string().unwrap_or_default(), it.FmtValue.Anonymous.doubleValue))
            .collect()
    }
}

fn cpu_name() -> String {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let mut buf = [0u16; 128];
    let mut len = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as _),
            Some(&mut len),
        )
    };
    if ok.is_err() {
        return String::new();
    }
    let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..n]);
    // "AMD Ryzen 5 5600H with Radeon Graphics" → "AMD Ryzen 5 5600H".
    let s = s.split(" with ").next().unwrap_or(&s);
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The graphics adapters' names by LUID (software ones left out).
fn gpu_names() -> Vec<((u32, i32), String, u64)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
    let mut out = Vec::new();
    unsafe {
        let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else { return out };
        let mut i = 0;
        while let Ok(a) = f.EnumAdapters1(i) {
            i += 1;
            let Ok(d) = a.GetDesc1() else { continue };
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let n = d.Description.iter().position(|c| *c == 0).unwrap_or(d.Description.len());
            let name = String::from_utf16_lossy(&d.Description[..n]);
            let name = name.replace("(TM)", "").replace("(R)", "").replace(" Laptop GPU", "");
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            out.push(((d.AdapterLuid.LowPart, d.AdapterLuid.HighPart), name, d.DedicatedVideoMemory as u64));
        }
    }
    out
}

// ---------------------------------------------- GPU temperature (D3DKMT) --

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct KmtAdapterInfo {
    h: u32,
    luid_lo: u32,
    luid_hi: i32,
    sources: u32,
    precise: i32,
}

#[repr(C)]
struct KmtEnumAdapters2 {
    count: u32,
    adapters: *mut KmtAdapterInfo,
}

#[repr(C)]
struct KmtQueryAdapterInfo {
    h: u32,
    kind: i32,
    data: *mut std::ffi::c_void,
    size: u32,
}

#[repr(C)]
#[derive(Default)]
struct KmtAdapterPerfData {
    phys: u32,
    mem_freq: u64,
    mem_freq_max: u64,
    mem_freq_max_oc: u64,
    mem_bandwidth: u64,
    pcie_bandwidth: u64,
    fan_rpm: u32,
    power: u32,
    /// Tenths of a degree Celsius.
    temperature: u32,
    power_state_override: u8,
}

#[repr(C)]
struct KmtCloseAdapter {
    h: u32,
}

#[link(name = "gdi32")]
extern "system" {
    fn D3DKMTEnumAdapters2(p: *mut KmtEnumAdapters2) -> i32;
    fn D3DKMTQueryAdapterInfo(p: *const KmtQueryAdapterInfo) -> i32;
    fn D3DKMTCloseAdapter(p: *const KmtCloseAdapter) -> i32;
}

/// KMTQAITYPE_ADAPTERPERFDATA
const KMT_ADAPTER_PERF: i32 = 62;

/// Each adapter that reports a temperature: (LUID, °C).
fn gpu_temps() -> Vec<((u32, i32), f32)> {
    let mut out = Vec::new();
    unsafe {
        let mut e = KmtEnumAdapters2 { count: 0, adapters: std::ptr::null_mut() };
        if D3DKMTEnumAdapters2(&mut e) != 0 || e.count == 0 {
            return out;
        }
        let mut list = vec![KmtAdapterInfo::default(); e.count as usize];
        e.adapters = list.as_mut_ptr();
        if D3DKMTEnumAdapters2(&mut e) != 0 {
            return out;
        }
        for a in &list[..(e.count as usize).min(list.len())] {
            let mut perf = KmtAdapterPerfData::default();
            let q = KmtQueryAdapterInfo {
                h: a.h,
                kind: KMT_ADAPTER_PERF,
                data: &mut perf as *mut _ as *mut _,
                size: std::mem::size_of::<KmtAdapterPerfData>() as u32,
            };
            if D3DKMTQueryAdapterInfo(&q) == 0 && perf.temperature > 0 {
                let c = perf.temperature as f32 / 10.0;
                if (5.0..130.0).contains(&c) {
                    out.push(((a.luid_lo, a.luid_hi), c));
                }
            }
            D3DKMTCloseAdapter(&KmtCloseAdapter { h: a.h });
        }
    }
    out
}

/// Debug (`--stats`): print a few samples.
pub fn debug_print() {
    println!("temps {:?}
names {:?}", gpu_temps(), gpu_names());
    for _ in 0..4 {
        touch();
        std::thread::sleep(Duration::from_millis(1600));
        let s = get();
        println!("{s:?}");
        for k in Stat::ALL {
            println!("  {:<24} {:>12}  short {:>5}  level {:.2}", k.label(), s.text(k).unwrap_or("—".into()), s.short(k).unwrap_or_default(), s.level(k).unwrap_or(-1.0));
        }
    }
}
