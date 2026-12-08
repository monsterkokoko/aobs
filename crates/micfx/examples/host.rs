//! Loads micfx.dll the way audiodg does (DllGetClassObject → APO) and runs a
//! WAV through APOProcess in 10 ms buffers. Scenarios:
//!   host <dll> <in.wav> <out.wav> <scenario>
//!   scenario: on | stale | safe | nopage
//! Uses a private %ProgramData% (set by the caller) for the shared page.
use std::ffi::c_void;
use std::sync::atomic::Ordering::Relaxed;
use micfx_shared as shm;
use windows::core::{implement, Interface, Result, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::BOOL;
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::Media::Audio::WAVEFORMATEX;
use windows::Win32::System::Com::{CoTaskMemFree, IClassFactory};

#[implement(IAudioMediaType)]
struct Fmt(UNCOMPRESSEDAUDIOFORMAT, WAVEFORMATEX);
impl IAudioMediaType_Impl for Fmt_Impl {
    fn IsCompressedFormat(&self) -> Result<BOOL> { Ok(false.into()) }
    fn IsEqual(&self, _o: Option<&IAudioMediaType>) -> Result<u32> { Ok(0) }
    fn GetAudioFormat(&self) -> *mut WAVEFORMATEX { &self.1 as *const _ as *mut _ }
    fn GetUncompressedAudioFormat(&self, p: *mut UNCOMPRESSEDAUDIOFORMAT) -> Result<()> { unsafe { *p = self.0 }; Ok(()) }
}

/// A minimal outer object, like audiodg's: answers IUnknown, forwards the
/// rest to the inner (aggregated) effect.
#[repr(C)]
struct Outer {
    vt: &'static windows::core::IUnknown_Vtbl,
    refs: std::sync::atomic::AtomicU32,
    inner: *mut c_void,
}
static OUTER_VT: windows::core::IUnknown_Vtbl = windows::core::IUnknown_Vtbl { QueryInterface: o_qi, AddRef: o_addref, Release: o_release };
unsafe extern "system" fn o_qi(this: *mut c_void, iid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    let o = &*(this as *const Outer);
    if *iid == windows::core::IUnknown::IID {
        *ppv = this;
        o_addref(this);
        return HRESULT(0);
    }
    let vt = &**(o.inner as *const *const windows::core::IUnknown_Vtbl);
    (vt.QueryInterface)(o.inner, iid, ppv)
}
unsafe extern "system" fn o_addref(this: *mut c_void) -> u32 {
    (*(this as *const Outer)).refs.fetch_add(1, Relaxed) + 1
}
unsafe extern "system" fn o_release(this: *mut c_void) -> u32 {
    let o = &*(this as *const Outer);
    let n = o.refs.fetch_sub(1, Relaxed) - 1;
    if n == 0 {
        let vt = &**(o.inner as *const *const windows::core::IUnknown_Vtbl);
        (vt.Release)(o.inner);
        println!("outer gone, inner released");
    }
    n
}

type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let scenario = a[4].as_str();
    // shared page in the private ProgramData
    let dir = shm::dir();
    std::fs::create_dir_all(&dir).unwrap();
    if scenario != "nopage" {
        std::fs::write(shm::path(), vec![0u8; shm::SIZE]).unwrap();
    } else {
        let _ = std::fs::remove_file(shm::path());
    }
    let page = shm::map();
    if let Some(p) = page {
        p.magic.store(shm::MAGIC, Relaxed);
        p.version.store(shm::VERSION, Relaxed);
        p.enabled.store(1, Relaxed);
        p.denoise.store(shm::denoise::QUALITY, Relaxed);
        shm::set_f(&p.strength, 1.0);
        shm::set_f(&p.pitch, a.get(5).and_then(|s| s.parse().ok()).unwrap_or(0.0));
        shm::set_f(&p.glitch, 0.0);
        p.aobs_tick.store(if scenario == "stale" { 1 } else { shm::tick() }, Relaxed);
        if scenario == "safe" { p.pending.store(2, Relaxed); }
    }
    unsafe {
        let dll: Vec<u16> = a[1].encode_utf16().chain([0]).collect();
        let h = windows::Win32::System::LibraryLoader::LoadLibraryW(PCWSTR(dll.as_ptr()))?;
        let f = windows::Win32::System::LibraryLoader::GetProcAddress(h, windows::core::s!("DllGetClassObject")).expect("export");
        let get: GetClassObject = std::mem::transmute(f);
        let clsid = GUID::from_u128(shm::CLSID_U128);
        let mut cf: *mut c_void = std::ptr::null_mut();
        get(&clsid, &IClassFactory::IID, &mut cf).ok()?;
        let cf = IClassFactory::from_raw(cf);
        // `agg` as the 6th argument: create it aggregated, the way audiodg does
        let apo: IAudioProcessingObject = if a.get(6).map(|s| s.as_str()) == Some("agg") {
            let outer = Box::into_raw(Box::new(Outer { vt: &OUTER_VT, refs: std::sync::atomic::AtomicU32::new(1), inner: std::ptr::null_mut() }));
            let mut inner = std::ptr::null_mut();
            // asking for anything but IUnknown must be refused
            let mut bad = std::ptr::null_mut();
            let hr = (cf.vtable().CreateInstance)(cf.as_raw(), outer as *mut c_void, &IAudioProcessingObject::IID, &mut bad);
            println!("aggregated, asking for the APO: {hr:?} (want CLASS_E_NOAGGREGATION)");
            (cf.vtable().CreateInstance)(cf.as_raw(), outer as *mut c_void, &windows::core::IUnknown::IID, &mut inner).ok()?;
            (*outer).inner = inner;
            let unk = windows::core::IUnknown::from_raw(outer as *mut c_void);
            let apo: IAudioProcessingObject = unk.cast()?;
            let back: windows::core::IUnknown = apo.cast()?;
            println!("aggregated: identity is the outer {}, outer refs {}", back.as_raw() == outer as *mut c_void, (*outer).refs.load(Relaxed));
            apo
        } else {
            cf.CreateInstance(None)?
        };
        let rt: IAudioProcessingObjectRT = apo.cast()?;
        let cfg: IAudioProcessingObjectConfiguration = apo.cast()?;
        let _sfx: IAudioSystemEffects = apo.cast()?;
        let reg = apo.GetRegistrationProperties()?;
        let name = String::from_utf16_lossy(&(*reg).szFriendlyName).trim_end_matches('\0').to_string();
        println!("reg: '{}' flags {} ifaces {} iid ok {}", name, (*reg).Flags.0, (*reg).u32NumAPOInterfaces, (*reg).iidAPOInterfaceList[0] == IAudioProcessingObject::IID);
        CoTaskMemFree(Some(reg as *const c_void));
        apo.Initialize(&[])?;

        let mut r = hound::WavReader::open(&a[2]).unwrap();
        let sr = r.spec().sample_rate;
        let x: Vec<f32> = r.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect();
        let u = UNCOMPRESSEDAUDIOFORMAT { guidFormatType: GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71), dwSamplesPerFrame: 2, dwBytesPerSampleContainer: 4, dwValidBitsPerSample: 32, fFramesPerSecond: sr as f32, dwChannelMask: 3 };
        let fmt: IAudioMediaType = Fmt(u, WAVEFORMATEX::default()).into();
        let sup = apo.IsInputFormatSupported(None, &fmt)?;
        println!("format accepted as is: {}", sup.as_raw() == fmt.as_raw());
        let mut buf = vec![0f32; 480 * 2];
        // `split` as the 7th argument: separate input and output buffers
        let split = a.get(7).map(|s| s.as_str()) == Some("split");
        let mut obuf = vec![0f32; 480 * 2];
        let d = APO_CONNECTION_DESCRIPTOR { Type: APO_CONNECTION_BUFFER_TYPE(0), pBuffer: buf.as_mut_ptr() as usize, u32MaxFrameCount: 480, pFormat: std::mem::ManuallyDrop::new(Some(fmt.clone())), u32Signature: 0 };
        let dp: *const APO_CONNECTION_DESCRIPTOR = &d;
        cfg.LockForProcess(&[dp], &[dp])?;
        if let Some(p) = page { println!("after lock: pending {} live {} flags {}", p.pending.load(Relaxed), p.live.load(Relaxed), p.flags.load(Relaxed)); }
        // the model loads in the background, as live
        std::thread::sleep(std::time::Duration::from_millis(600));
        let mut out = Vec::with_capacity(x.len());
        let t = std::time::Instant::now();
        for (i, c) in x.chunks(480).enumerate() {
            if c.len() < 480 { break; }
            for (j, s) in c.iter().enumerate() { buf[2 * j] = *s; buf[2 * j + 1] = *s; }
            if let Some(p) = page { if scenario != "stale" { p.aobs_tick.store(shm::tick(), Relaxed); } }
            let pi = APO_CONNECTION_PROPERTY { pBuffer: buf.as_mut_ptr() as usize, u32ValidFrameCount: 480, u32BufferFlags: BUFFER_VALID, u32Signature: 0 };
            let mut po = APO_CONNECTION_PROPERTY { pBuffer: if split { obuf.as_mut_ptr() as usize } else { buf.as_mut_ptr() as usize }, u32ValidFrameCount: 0, u32BufferFlags: BUFFER_INVALID, u32Signature: 0 };
            let pin: *const APO_CONNECTION_PROPERTY = &pi;
            let mut pout: *mut APO_CONNECTION_PROPERTY = &mut po;
            rt.APOProcess(1, &pin, 1, &mut pout);
            let res = if split { &obuf } else { &buf };
            for j in 0..480 { out.push(res[2 * j]); assert_eq!(res[2 * j], res[2 * j + 1]); }
            if i == 150 { std::thread::sleep(std::time::Duration::from_millis(1100)); } // pass the 1 s health mark
        }
        println!("processed {:.1}s in {:?}, latency {} hns", x.len() as f32 / sr as f32, t.elapsed(), apo.GetLatency()?);
        if let Some(p) = page { println!("before unlock: pending {} live {} flags {} lat {} ms level in {:.3} out {:.3}", p.pending.load(Relaxed), p.live.load(Relaxed), p.flags.load(Relaxed), p.latency_ms.load(Relaxed), shm::f(&p.level_in), shm::f(&p.level_out)); }
        cfg.UnlockForProcess()?;
        if let Some(p) = page { println!("after unlock: pending {} live {}", p.pending.load(Relaxed), p.live.load(Relaxed)); }
        let same = out.iter().zip(&x).filter(|(a, b)| (*a - *b).abs() < 1e-6).count();
        println!("samples identical to input: {:.1}%", 100.0 * same as f32 / out.len() as f32);
        let mut w = hound::WavWriter::create(&a[3], hound::WavSpec { channels: 1, sample_rate: sr, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }).unwrap();
        for s in out { w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).unwrap(); }
    }
    Ok(())
}
