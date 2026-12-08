//! micfx.dll: aobs' microphone effect, a system-effect APO that audiodg.exe
//! loads into the chosen microphone (the same slot Clownfish uses: the
//! endpoint's post-mix / GFX effect), so every app hears the processed voice
//! without picking another device.
//!
//! Being heard comes first. The effect passes the microphone through
//! untouched when:
//! - aobs isn't running (no heartbeat in the shared page for 3 s);
//! - a DSP stage panics (caught; the effect stays pass-through for the stream);
//! - processing can't keep up with real time;
//! - the stream isn't 32-bit float;
//! - it crashed audiodg before: a lock-for-process that never reached a
//!   second of healthy processing counts as a crash, and after 3 the effect
//!   goes into safe mode until aobs clears it.
//! Pass-through for an in-place APO means leaving the buffer alone.

#![allow(non_snake_case)]

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, OnceLock};

use micfx_dsp::{Chain, DenoiseMode, Params};
use micfx_shared::{self as shm, flag, Shared};
use windows::core::{implement, IUnknown, Interface, Result, GUID, HRESULT};
use windows::Win32::Foundation::{BOOL, CLASS_E_CLASSNOTAVAILABLE, E_FAIL, E_POINTER, S_FALSE};
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::System::Com::{CoTaskMemAlloc, IClassFactory, IClassFactory_Impl};

const CLSID_MICFX: GUID = GUID::from_u128(shm::CLSID_U128);
/// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

// ---------------------------------------------------------------- DLL exports

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(rclsid: *const GUID, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    if ppv.is_null() || rclsid.is_null() || riid.is_null() {
        return E_POINTER;
    }
    *ppv = std::ptr::null_mut();
    if *rclsid != CLSID_MICFX {
        trace(T_GCO, &format!("DllGetClassObject: other class {:?}", *rclsid));
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let f: IClassFactory = Factory.into();
    let hr = f.query(riid, ppv);
    trace(T_GCO, &format!("DllGetClassObject {:?}: {hr:?}", *riid));
    hr
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE // stay loaded: cheap, and no unload races in audiodg
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Option<&IUnknown>, riid: *const GUID, ppv: *mut *mut c_void) -> Result<()> {
        if ppv.is_null() || riid.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppv = std::ptr::null_mut() };
        // audiodg creates effects aggregated (its own object is the outer
        // one): then only IUnknown may be asked for, and every interface's
        // IUnknown goes to the outer object.
        let hr = unsafe { com::create(outer.map(|o| o.as_raw()), riid, ppv) };
        trace(T_CREATE, &format!("CreateInstance {:?}, aggregated {}: {hr:?}", unsafe { *riid }, outer.is_some()));
        hr.ok()
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------- shared page

fn page() -> Option<&'static Shared> {
    static PAGE: OnceLock<usize> = OnceLock::new();
    static LAST_TRY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(p) = PAGE.get() {
        return Some(unsafe { &*(*p as *const Shared) });
    }
    // not mapped yet: retry at most every 2 s (it's a file open)
    let now = shm::tick();
    let last = LAST_TRY.load(Relaxed);
    if last != 0 && now.saturating_sub(last) < 2000 {
        return None;
    }
    LAST_TRY.store(now.max(1), Relaxed);
    let p = shm::map()?;
    let _ = PAGE.set(p as *const Shared as usize);
    Some(p)
}

fn log(msg: &str) {
    use std::io::Write;
    let path = shm::dir().join("micfx.log");
    if std::fs::metadata(&path).map(|m| m.len() > 256 * 1024).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} pid {} {}", shm::tick(), std::process::id(), msg);
    }
}

/// The first few calls of each entry point go to the log, so a stream that
/// never starts shows how far audiodg got.
const T_GCO: usize = 0;
const T_CREATE: usize = 1;
const T_REG: usize = 2;
const T_INIT: usize = 3;
const T_INFMT: usize = 4;
const T_OUTFMT: usize = 5;
const T_LAT: usize = 6;
const T_CH: usize = 7;
const T_LOCK: usize = 8;

fn trace(tag: usize, msg: &str) {
    use std::sync::atomic::AtomicU32;
    static SEEN: [AtomicU32; 9] = [const { AtomicU32::new(0) }; 9];
    if SEEN[tag].fetch_add(1, Relaxed) < 6 {
        let _ = catch_unwind(|| log(msg));
    }
}

fn fmt_of(t: Option<&IAudioMediaType>) -> String {
    let Some(t) = t else { return "none".into() };
    let mut u = UNCOMPRESSEDAUDIOFORMAT::default();
    match unsafe { t.GetUncompressedAudioFormat(&mut u) } {
        Ok(()) => {
            let kind = if u.guidFormatType == FLOAT { "float" } else { "pcm" };
            format!("{} ch {} Hz {kind}{}", u.dwSamplesPerFrame, u.fFramesPerSecond, u.dwBytesPerSampleContainer * 8)
        }
        Err(e) => format!("? {e:?}"),
    }
}

// ---------------------------------------------------------------- the APO

#[derive(Default)]
struct State {
    locked: bool,
    float: bool,
    channels: usize,
    sr: u32,
    max_frames: usize,
    chain: Option<Chain>,
    mono: Vec<f32>,
    /// Gave up on processing for this stream (panic or overload).
    dead: bool,
    lock_tick: u64,
    confirmed: bool,
    slow: u32,
    heavy_off: bool,
    peak_in: f32,
    peak_out: f32,
    qpf: i64,
}

struct Apo {
    st: Mutex<State>,
    /// Bytes per frame of the locked stream (0 = not locked), for copying
    /// when audiodg hands out separate input and output buffers.
    frame_bytes: std::sync::atomic::AtomicUsize,
    /// APOProcess calls in this lock, and how many reached the DSP.
    calls: std::sync::atomic::AtomicU64,
    ran: std::sync::atomic::AtomicU64,
}

fn params(p: &Shared, s: &State) -> Params {
    let mut out = Params::default();
    if p.enabled.load(Relaxed) == 0 || !p.aobs_alive() {
        return out; // every stage fades out to pass-through
    }
    out.denoise = match p.denoise.load(Relaxed) {
        shm::denoise::QUALITY if !s.heavy_off => DenoiseMode::Quality,
        shm::denoise::QUALITY | shm::denoise::FAST => DenoiseMode::Fast,
        _ => DenoiseMode::Off,
    };
    out.strength = shm::f(&p.strength).clamp(0.0, 1.0);
    let pitch = shm::f(&p.pitch);
    out.pitch = if pitch.is_finite() { pitch.clamp(-12.0, 12.0) } else { 0.0 };
    out.pitch_fast = p.pitch_fast.load(Relaxed) != 0 || s.heavy_off;
    let g = shm::f(&p.glitch);
    out.glitch = if g.is_finite() { g.clamp(0.0, 1.0) } else { 0.0 };
    out
}

impl Apo {
    fn process(&self, frames: usize, buf: *mut f32, silent: bool) {
        let Ok(mut guard) = self.st.try_lock() else { return };
        let s = &mut *guard;
        if !s.locked || !s.float || s.channels == 0 || buf.is_null() || frames == 0 || frames > s.max_frames {
            return;
        }
        let Some(p) = page() else { return };
        let now = shm::tick();
        p.apo_tick.store(now, Relaxed);
        self.ran.fetch_add(1, Relaxed);

        // leave safe mode when aobs asks (the user turned it back on)
        let rs = p.reset_safe.load(Relaxed);
        if p.reset_seen.load(Relaxed) != rs {
            p.reset_seen.store(rs, Relaxed);
            p.pending.store(0, Relaxed);
            p.flags.fetch_and(!(flag::SAFE | flag::FAILED | flag::OVERLOAD), Relaxed);
            s.dead = false;
            s.heavy_off = false;
            s.slow = 0;
        }
        // a second of healthy processing: this lock didn't crash anything
        if !s.confirmed && now.saturating_sub(s.lock_tick) > 1000 {
            s.confirmed = true;
            dec_sat(&p.pending);
        }
        if s.dead || p.flags.load(Relaxed) & flag::SAFE != 0 {
            return;
        }
        let ch = s.channels;
        let data = unsafe { std::slice::from_raw_parts_mut(buf, frames * ch) };
        let prm = params(p, s);
        let Some(chain) = s.chain.as_mut() else { return };
        let idle = prm == Params::default() && chain.latency() == 0;

        // meter (raw)
        let mut pin = 0f32;
        for (i, m) in s.mono[..frames].iter_mut().enumerate() {
            let mut acc = 0.0;
            if !silent {
                for c in 0..ch {
                    acc += data[i * ch + c];
                }
            }
            *m = acc / ch as f32;
            pin = pin.max(m.abs());
        }
        s.peak_in = pin.max(s.peak_in * 0.9);
        shm::set_f(&p.level_in, s.peak_in);
        if idle {
            s.peak_out = s.peak_in;
            shm::set_f(&p.level_out, s.peak_out);
            p.latency_ms.store(0, Relaxed);
            return;
        }

        let mut t0 = 0i64;
        unsafe {
            let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut t0);
        }
        let mono = &mut s.mono[..frames];
        let ok = catch_unwind(AssertUnwindSafe(|| chain.process(mono, &prm))).is_ok();
        if !ok {
            s.dead = true;
            p.flags.fetch_or(flag::FAILED, Relaxed);
            p.failures.fetch_add(1, Relaxed);
            log("dsp panicked: passing the mic through");
            if let Some(c) = s.chain.take() {
                let _ = catch_unwind(AssertUnwindSafe(move || drop(c)));
            }
            return; // buffer untouched = the raw mic
        }
        let mut t1 = 0i64;
        unsafe {
            let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut t1);
        }
        if s.qpf > 0 {
            let spent = (t1 - t0) as f64 / s.qpf as f64;
            let budget = frames as f64 / s.sr.max(1) as f64;
            if spent > budget * 0.7 {
                s.slow += 1;
            } else {
                s.slow = s.slow.saturating_sub(1);
            }
            if s.slow > 25 {
                s.slow = 0;
                p.flags.fetch_or(flag::OVERLOAD, Relaxed);
                if !s.heavy_off {
                    s.heavy_off = true;
                    log("overload: noise suppression to fast, pitch to fast");
                } else {
                    s.dead = true;
                    p.failures.fetch_add(1, Relaxed);
                    log("overload: passing the mic through");
                    return;
                }
            }
        }
        if let Some(c) = s.chain.as_ref() {
            if c.failed() {
                p.flags.fetch_or(flag::FAILED, Relaxed);
            }
            p.latency_ms.store((c.latency() as u64 * 1000 / s.sr.max(1) as u64) as u32, Relaxed);
        }
        let mut pout = 0f32;
        for (i, m) in s.mono[..frames].iter().enumerate() {
            let v = if m.is_finite() { m.clamp(-1.0, 1.0) } else { 0.0 };
            pout = pout.max(v.abs());
            for c in 0..ch {
                data[i * ch + c] = v;
            }
        }
        s.peak_out = pout.max(s.peak_out * 0.9);
        shm::set_f(&p.level_out, s.peak_out);
    }

    fn lock(&self, d: &APO_CONNECTION_DESCRIPTOR) -> Result<()> {
        let mut u = UNCOMPRESSEDAUDIOFORMAT::default();
        let fmt_ok = match (*d.pFormat).as_ref() {
            Some(f) => unsafe { f.GetUncompressedAudioFormat(&mut u).is_ok() },
            None => false,
        };
        let mut guard = self.st.lock().map_err(|_| windows::core::Error::from(E_FAIL))?;
        let s = &mut *guard;
        s.float = fmt_ok && u.guidFormatType == FLOAT && u.dwBytesPerSampleContainer == 4;
        s.channels = u.dwSamplesPerFrame as usize;
        s.sr = u.fFramesPerSecond as u32;
        s.max_frames = d.u32MaxFrameCount as usize;
        self.frame_bytes.store(if fmt_ok { (u.dwBytesPerSampleContainer * u.dwSamplesPerFrame) as usize } else { 0 }, Relaxed);
        self.calls.store(0, Relaxed);
        self.ran.store(0, Relaxed);
        s.mono = vec![0.0; s.max_frames];
        s.dead = false;
        s.slow = 0;
        s.heavy_off = false;
        s.confirmed = false;
        s.lock_tick = shm::tick();
        unsafe {
            let _ = windows::Win32::System::Performance::QueryPerformanceFrequency(&mut s.qpf);
        }
        let p = page();
        if let Some(p) = p {
            let pending = p.pending.fetch_add(1, Relaxed) + 1;
            p.live.fetch_add(1, Relaxed);
            p.sample_rate.store(s.sr, Relaxed);
            if pending >= 3 {
                p.flags.fetch_or(flag::SAFE, Relaxed);
                log("safe mode: earlier streams didn't survive, passing the mic through");
            }
            if !s.float {
                p.flags.fetch_or(flag::FORMAT, Relaxed);
            } else {
                p.flags.fetch_and(!flag::FORMAT, Relaxed);
            }
            if s.sr != 48_000 {
                p.flags.fetch_or(flag::RATE, Relaxed);
            } else {
                p.flags.fetch_and(!flag::RATE, Relaxed);
            }
        }
        let sr = s.sr;
        s.chain = if s.float && s.channels > 0 && sr > 0 {
            catch_unwind(|| Chain::new(sr)).ok()
        } else {
            None
        };
        if let (Some(c), Some(p)) = (s.chain.as_mut(), p) {
            if p.denoise.load(Relaxed) == shm::denoise::QUALITY && sr == 48_000 {
                c.preload();
            }
        }
        s.locked = true;
        log(&format!(
            "lock: {} ch, {} Hz, float {}, max {} frames, page {}",
            s.channels,
            s.sr,
            s.float,
            s.max_frames,
            p.is_some()
        ));
        Ok(())
    }
}

impl Apo {
    fn Reset(&self) -> Result<()> {
        Ok(())
    }

    fn GetLatency(&self) -> Result<i64> {
        trace(T_LAT, "GetLatency");
        let s = self.st.lock().map_err(|_| windows::core::Error::from(E_FAIL))?;
        let frames = s.chain.as_ref().map(|c| c.latency()).unwrap_or(0) as i64;
        Ok(if s.sr > 0 { frames * 10_000_000 / s.sr as i64 } else { 0 })
    }

    fn GetRegistrationProperties(&self) -> Result<*mut APO_REG_PROPERTIES> {
        trace(T_REG, "GetRegistrationProperties");
        unsafe {
            let p = CoTaskMemAlloc(std::mem::size_of::<APO_REG_PROPERTIES>()) as *mut APO_REG_PROPERTIES;
            if p.is_null() {
                return Err(windows::Win32::Foundation::E_OUTOFMEMORY.into());
            }
            let mut r = APO_REG_PROPERTIES::default();
            r.clsid = CLSID_MICFX;
            r.Flags = APO_FLAG(15); // in place; frames, rate and bits must match
            copy_w(&mut r.szFriendlyName, "aobs mic");
            copy_w(&mut r.szCopyrightInfo, "aobs, MIT");
            r.u32MajorVersion = 1;
            r.u32MinorVersion = 0;
            r.u32MinInputConnections = 1;
            r.u32MaxInputConnections = 1;
            r.u32MinOutputConnections = 1;
            r.u32MaxOutputConnections = 1;
            r.u32MaxInstances = u32::MAX;
            r.u32NumAPOInterfaces = 1;
            r.iidAPOInterfaceList = [IAudioProcessingObject::IID];
            p.write(r);
            Ok(p)
        }
    }

    fn Initialize(&self, cbdatasize: u32, _pbydata: *const u8) -> Result<()> {
        trace(T_INIT, &format!("Initialize {cbdatasize} bytes"));
        Ok(())
    }

    fn IsInputFormatSupported(&self, opposite: Option<&IAudioMediaType>, requested: Option<&IAudioMediaType>) -> Result<IAudioMediaType> {
        // Anything goes: a format we can't process is passed through.
        trace(T_INFMT, &format!("IsInputFormatSupported {} (opposite {})", fmt_of(requested), fmt_of(opposite)));
        requested.cloned().ok_or_else(|| E_POINTER.into())
    }

    fn IsOutputFormatSupported(&self, opposite: Option<&IAudioMediaType>, requested: Option<&IAudioMediaType>) -> Result<IAudioMediaType> {
        trace(T_OUTFMT, &format!("IsOutputFormatSupported {} (opposite {})", fmt_of(requested), fmt_of(opposite)));
        requested.cloned().ok_or_else(|| E_POINTER.into())
    }

    fn GetInputChannelCount(&self) -> Result<u32> {
        trace(T_CH, "GetInputChannelCount");
        let s = self.st.lock().map_err(|_| windows::core::Error::from(E_FAIL))?;
        Ok(s.channels as u32)
    }
}

impl Apo {
    fn APOProcess(&self, nin: u32, pin: *const *const APO_CONNECTION_PROPERTY, nout: u32, pout: *mut *mut APO_CONNECTION_PROPERTY) {
        if nin == 0 || nout == 0 || pin.is_null() || pout.is_null() {
            return;
        }
        unsafe {
            let (i, o) = (*pin, *pout);
            if i.is_null() || o.is_null() {
                return;
            }
            let (i, o) = (&*i, &mut *o);
            if self.calls.fetch_add(1, Relaxed) == 0 {
                log(&format!(
                    "first buffer: in place {}, flags {}, {} frames",
                    i.pBuffer == o.pBuffer,
                    i.u32BufferFlags.0,
                    i.u32ValidFrameCount
                ));
            }
            o.u32ValidFrameCount = i.u32ValidFrameCount;
            o.u32BufferFlags = i.u32BufferFlags;
            if i.u32BufferFlags == BUFFER_INVALID {
                return;
            }
            let silent = i.u32BufferFlags == BUFFER_SILENT;
            let frames = i.u32ValidFrameCount as usize;
            let buf = o.pBuffer as *mut f32;
            // "In place" lets audiodg share one buffer, it doesn't promise
            // to: with two, the voice has to be copied over first.
            if i.pBuffer != o.pBuffer {
                let fb = self.frame_bytes.load(Relaxed);
                if fb == 0 || i.pBuffer == 0 || o.pBuffer == 0 {
                    o.u32BufferFlags = BUFFER_SILENT;
                    return;
                }
                if !silent {
                    std::ptr::copy_nonoverlapping(i.pBuffer as *const u8, o.pBuffer as *mut u8, frames * fb);
                } else {
                    std::ptr::write_bytes(o.pBuffer as *mut u8, 0, frames * fb);
                }
            }
            let ok = catch_unwind(AssertUnwindSafe(|| self.process(frames, buf, silent))).is_ok();
            if ok && silent {
                // we may have put sound into a silent buffer (glitch tails, pitch tails)
                o.u32BufferFlags = BUFFER_VALID;
            }
        }
    }
}

impl Apo {
    fn LockForProcess(&self, nin: u32, pin: *const *const APO_CONNECTION_DESCRIPTOR, nout: u32, pout: *const *const APO_CONNECTION_DESCRIPTOR) -> Result<()> {
        trace(T_LOCK, &format!("LockForProcess {nin} in, {nout} out"));
        if nin != 1 || nout != 1 || pin.is_null() || pout.is_null() {
            return Err(E_POINTER.into());
        }
        let d = unsafe { &**pin };
        match catch_unwind(AssertUnwindSafe(|| self.lock(d))) {
            Ok(r) => r,
            Err(_) => {
                // still lock, as a plain pass-through
                if let Ok(mut s) = self.st.lock() {
                    s.locked = true;
                    s.float = false;
                }
                Ok(())
            }
        }
    }

    fn UnlockForProcess(&self) -> Result<()> {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let Ok(mut s) = self.st.lock() else { return };
            if !s.locked {
                return;
            }
            s.locked = false;
            if let Some(c) = s.chain.take() {
                let _ = catch_unwind(AssertUnwindSafe(move || drop(c)));
            }
            if let Some(p) = page() {
                dec_sat(&p.live);
                if !s.confirmed {
                    // a clean, short stream: not a crash
                    dec_sat(&p.pending);
                }
            }
            s.confirmed = true;
            log(&format!("unlock: {} buffers, {} processed", self.calls.load(Relaxed), self.ran.load(Relaxed)));
        }));
        Ok(())
    }
}

fn dec_sat(a: &std::sync::atomic::AtomicU32) {
    let mut v = a.load(Relaxed);
    while v > 0 {
        match a.compare_exchange_weak(v, v - 1, Relaxed, Relaxed) {
            Ok(_) => break,
            Err(x) => v = x,
        }
    }
}

fn copy_w(dst: &mut [u16], s: &str) {
    for (d, c) in dst.iter_mut().zip(s.encode_utf16().chain([0])) {
        *d = c;
    }
}

/// For the test harness: is the export table sane.
#[doc(hidden)]
pub fn clsid() -> GUID {
    CLSID_MICFX
}

// ------------------------------------------------- the COM object, by hand
//
// windows-rs' #[implement] can't be aggregated, and audiodg aggregates every
// effect it loads (CoCreateInstance with an outer IUnknown). So the object
// is laid out by hand: a non-delegating IUnknown (slot 0) that owns the
// refcount and answers QueryInterface, and the effect's interfaces (slots
// 1..4) whose IUnknown methods go to the controlling ("outer") object —
// audiodg's when aggregated, slot 0 otherwise.

mod com {
    use super::*;
    use std::sync::atomic::AtomicU32;
    use windows::core::IUnknown_Vtbl;

    #[repr(C)]
    struct Obj {
        nd: &'static IUnknown_Vtbl,
        apo: &'static IAudioProcessingObject_Vtbl,
        rt: &'static IAudioProcessingObjectRT_Vtbl,
        cfg: &'static IAudioProcessingObjectConfiguration_Vtbl,
        sfx: &'static IAudioSystemEffects_Vtbl,
        refs: AtomicU32,
        /// The controlling IUnknown (not AddRef'd: it owns us).
        outer: *mut c_void,
        apo_: Apo,
    }

    const S_OK: HRESULT = HRESULT(0);
    const E_NOINTERFACE: HRESULT = HRESULT(0x80004002u32 as i32);
    const E_UNEXPECTED: HRESULT = HRESULT(0x8000FFFFu32 as i32);
    const CLASS_E_NOAGGREGATION: HRESULT = HRESULT(0x80040110u32 as i32);

    unsafe fn obj<'a, const SLOT: usize>(this: *mut c_void) -> &'a Obj {
        &*((this as *mut *const c_void).sub(SLOT) as *const Obj)
    }

    fn slot(o: &Obj, i: usize) -> *mut c_void {
        unsafe { (o as *const Obj as *mut *const c_void).add(i) as *mut c_void }
    }

    unsafe fn outer_vt(o: &Obj) -> &IUnknown_Vtbl {
        &**(o.outer as *const *const IUnknown_Vtbl)
    }

    /// No panic may unwind into audiodg.
    fn guard(f: impl FnOnce() -> HRESULT) -> HRESULT {
        catch_unwind(AssertUnwindSafe(f)).unwrap_or(E_UNEXPECTED)
    }

    pub unsafe fn create(outer: Option<*mut c_void>, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
        if outer.is_some() && *riid != IUnknown::IID {
            return CLASS_E_NOAGGREGATION;
        }
        let b = Box::new(Obj {
            nd: &ND_VT,
            apo: &APO_VT,
            rt: &RT_VT,
            cfg: &CFG_VT,
            sfx: &SFX_VT,
            refs: AtomicU32::new(1),
            outer: std::ptr::null_mut(),
            apo_: Apo {
                st: Mutex::new(State::default()),
                frame_bytes: Default::default(),
                calls: Default::default(),
                ran: Default::default(),
            },
        });
        let o = Box::into_raw(b);
        (*o).outer = outer.unwrap_or(o as *mut c_void);
        let nd = o as *mut c_void;
        let hr = nd_qi(nd, riid, ppv);
        nd_release(nd);
        hr
    }

    // ---- non-delegating IUnknown (slot 0)

    static ND_VT: IUnknown_Vtbl = IUnknown_Vtbl { QueryInterface: nd_qi, AddRef: nd_addref, Release: nd_release };

    unsafe extern "system" fn nd_qi(this: *mut c_void, iid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
        if ppv.is_null() || iid.is_null() {
            return E_POINTER;
        }
        *ppv = std::ptr::null_mut();
        let o = obj::<0>(this);
        let iid = *iid;
        if iid == IUnknown::IID {
            *ppv = slot(o, 0);
            nd_addref(this);
            return S_OK;
        }
        let i = if iid == IAudioProcessingObject::IID {
            1
        } else if iid == IAudioProcessingObjectRT::IID {
            2
        } else if iid == IAudioProcessingObjectConfiguration::IID {
            3
        } else if iid == IAudioSystemEffects::IID {
            4
        } else {
            return E_NOINTERFACE;
        };
        *ppv = slot(o, i);
        // through the interface: aggregated, that's the outer's count
        (outer_vt(o).AddRef)(o.outer);
        S_OK
    }

    unsafe extern "system" fn nd_addref(this: *mut c_void) -> u32 {
        obj::<0>(this).refs.fetch_add(1, Relaxed) + 1
    }

    unsafe extern "system" fn nd_release(this: *mut c_void) -> u32 {
        let o = obj::<0>(this);
        let n = o.refs.fetch_sub(1, Relaxed) - 1;
        if n == 0 {
            std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
            let p = this as *mut Obj;
            let _ = catch_unwind(AssertUnwindSafe(|| drop(Box::from_raw(p))));
        }
        n
    }

    // ---- delegating IUnknown (slots 1..4)

    unsafe extern "system" fn d_qi<const SLOT: usize>(this: *mut c_void, iid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
        let o = obj::<SLOT>(this);
        (outer_vt(o).QueryInterface)(o.outer, iid, ppv)
    }
    unsafe extern "system" fn d_addref<const SLOT: usize>(this: *mut c_void) -> u32 {
        let o = obj::<SLOT>(this);
        (outer_vt(o).AddRef)(o.outer)
    }
    unsafe extern "system" fn d_release<const SLOT: usize>(this: *mut c_void) -> u32 {
        let o = obj::<SLOT>(this);
        (outer_vt(o).Release)(o.outer)
    }
    const fn base<const SLOT: usize>() -> IUnknown_Vtbl {
        IUnknown_Vtbl { QueryInterface: d_qi::<SLOT>, AddRef: d_addref::<SLOT>, Release: d_release::<SLOT> }
    }

    fn hr(r: Result<()>) -> HRESULT {
        match r {
            Ok(()) => S_OK,
            Err(e) => e.code(),
        }
    }

    // ---- IAudioProcessingObject (slot 1)

    static APO_VT: IAudioProcessingObject_Vtbl = IAudioProcessingObject_Vtbl {
        base__: base::<1>(),
        Reset: apo_reset,
        GetLatency: apo_latency,
        GetRegistrationProperties: apo_reg,
        Initialize: apo_init,
        IsInputFormatSupported: apo_in_fmt,
        IsOutputFormatSupported: apo_out_fmt,
        GetInputChannelCount: apo_channels,
    };

    unsafe extern "system" fn apo_reset(this: *mut c_void) -> HRESULT {
        guard(|| hr(obj::<1>(this).apo_.Reset()))
    }
    unsafe extern "system" fn apo_latency(this: *mut c_void, out: *mut i64) -> HRESULT {
        guard(|| {
            if out.is_null() {
                return E_POINTER;
            }
            match obj::<1>(this).apo_.GetLatency() {
                Ok(v) => {
                    *out = v;
                    S_OK
                }
                Err(e) => e.code(),
            }
        })
    }
    unsafe extern "system" fn apo_reg(this: *mut c_void, out: *mut *mut APO_REG_PROPERTIES) -> HRESULT {
        guard(|| {
            if out.is_null() {
                return E_POINTER;
            }
            match obj::<1>(this).apo_.GetRegistrationProperties() {
                Ok(v) => {
                    *out = v;
                    S_OK
                }
                Err(e) => e.code(),
            }
        })
    }
    unsafe extern "system" fn apo_init(this: *mut c_void, n: u32, data: *const u8) -> HRESULT {
        guard(|| hr(obj::<1>(this).apo_.Initialize(n, data)))
    }
    unsafe fn fmt(this: *mut c_void, opposite: *mut c_void, requested: *mut c_void, out: *mut *mut c_void, input: bool) -> HRESULT {
        guard(|| {
            if out.is_null() {
                return E_POINTER;
            }
            *out = std::ptr::null_mut();
            let opp = IAudioMediaType::from_raw_borrowed(&opposite);
            let req = IAudioMediaType::from_raw_borrowed(&requested);
            let a = &obj::<1>(this).apo_;
            let r = if input { a.IsInputFormatSupported(opp, req) } else { a.IsOutputFormatSupported(opp, req) };
            match r {
                Ok(t) => {
                    *out = t.into_raw();
                    S_OK
                }
                Err(e) => e.code(),
            }
        })
    }
    unsafe extern "system" fn apo_in_fmt(this: *mut c_void, opposite: *mut c_void, requested: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        fmt(this, opposite, requested, out, true)
    }
    unsafe extern "system" fn apo_out_fmt(this: *mut c_void, opposite: *mut c_void, requested: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        fmt(this, opposite, requested, out, false)
    }
    unsafe extern "system" fn apo_channels(this: *mut c_void, out: *mut u32) -> HRESULT {
        guard(|| {
            if out.is_null() {
                return E_POINTER;
            }
            match obj::<1>(this).apo_.GetInputChannelCount() {
                Ok(v) => {
                    *out = v;
                    S_OK
                }
                Err(e) => e.code(),
            }
        })
    }

    // ---- IAudioProcessingObjectRT (slot 2)

    static RT_VT: IAudioProcessingObjectRT_Vtbl = IAudioProcessingObjectRT_Vtbl {
        base__: base::<2>(),
        APOProcess: rt_process,
        CalcInputFrames: rt_in_frames,
        CalcOutputFrames: rt_out_frames,
    };

    unsafe extern "system" fn rt_process(this: *mut c_void, nin: u32, pin: *const *const APO_CONNECTION_PROPERTY, nout: u32, pout: *mut *mut APO_CONNECTION_PROPERTY) {
        let _ = catch_unwind(AssertUnwindSafe(|| obj::<2>(this).apo_.APOProcess(nin, pin, nout, pout)));
    }
    unsafe extern "system" fn rt_in_frames(_this: *mut c_void, n: u32) -> u32 {
        n
    }
    unsafe extern "system" fn rt_out_frames(_this: *mut c_void, n: u32) -> u32 {
        n
    }

    // ---- IAudioProcessingObjectConfiguration (slot 3)

    static CFG_VT: IAudioProcessingObjectConfiguration_Vtbl = IAudioProcessingObjectConfiguration_Vtbl {
        base__: base::<3>(),
        LockForProcess: cfg_lock,
        UnlockForProcess: cfg_unlock,
    };

    unsafe extern "system" fn cfg_lock(this: *mut c_void, nin: u32, pin: *const *const APO_CONNECTION_DESCRIPTOR, nout: u32, pout: *const *const APO_CONNECTION_DESCRIPTOR) -> HRESULT {
        guard(|| hr(obj::<3>(this).apo_.LockForProcess(nin, pin, nout, pout)))
    }
    unsafe extern "system" fn cfg_unlock(this: *mut c_void) -> HRESULT {
        guard(|| hr(obj::<3>(this).apo_.UnlockForProcess()))
    }

    // ---- IAudioSystemEffects (slot 4): a marker, IUnknown only

    static SFX_VT: IAudioSystemEffects_Vtbl = IAudioSystemEffects_Vtbl { base__: base::<4>() };
}
