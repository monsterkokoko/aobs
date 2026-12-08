//! Signalsmith settings sweep on a synthetic voice: f0 accuracy per block size.
extern crate micfx_dsp;
use std::ffi::c_void;
extern "C" {
    fn signalsmith_stretch_create(c: i32, b: usize, i: usize) -> *mut c_void;
    fn signalsmith_stretch_input_latency(h: *mut c_void) -> usize;
    fn signalsmith_stretch_output_latency(h: *mut c_void) -> usize;
    fn signalsmith_stretch_set_transpose_factor_semitones(h: *mut c_void, s: f32, t: f32);
    fn signalsmith_stretch_set_formant_factor_semitones(h: *mut c_void, s: f32, c: i32);
    fn signalsmith_stretch_set_formant_base(h: *mut c_void, f: f32);
    fn signalsmith_stretch_process(h: *mut c_void, i: *mut f32, n: usize, o: *mut f32, m: usize);
}
fn f0(x: &[f32], sr: f32) -> f32 {
    let mut est = vec![];
    for w in x.chunks(4096).skip(2) {
        if w.len() < 4096 { break; }
        let ac = |k: usize| w[..4096 - k].iter().zip(&w[k..]).map(|(a, b)| a * b).sum::<f32>();
        let (lo, hi) = ((sr / 1000.0) as usize, (sr / 30.0) as usize);
        let mut best = (0, f32::MIN);
        for k in lo..hi { let v = ac(k); if v > best.1 { best = (k, v); } }
        est.push(sr / best.0 as f32);
    }
    est.sort_by(|a, b| a.partial_cmp(b).unwrap());
    est[est.len() / 2]
}
fn main() {
    let sr = 48000.0f32;
    let f = 100.0;
    // glottal-ish pulse train through two formant resonators (~700, 1200 Hz)
    let n = 48000 * 2;
    let mut x = vec![0f32; n];
    let mut ph = 0f32;
    let (mut y1, mut y2, mut z1, mut z2) = (0f32, 0f32, 0f32, 0f32);
    let res = |fc: f32, bw: f32| { let r = (-std::f32::consts::PI * bw / sr).exp(); (2.0 * r * (2.0 * std::f32::consts::PI * fc / sr).cos(), -r * r) };
    let (a1, a2) = res(700.0, 100.0);
    let (b1, b2) = res(1200.0, 120.0);
    for s in x.iter_mut() {
        ph += f / sr; let p = if ph >= 1.0 { ph -= 1.0; 1.0 } else { 0.0 };
        let v = p + a1 * y1 + a2 * y2; y2 = y1; y1 = v;
        let w = v + b1 * z1 + b2 * z2; z2 = z1; z1 = w;
        *s = w * 0.02;
    }
    println!("input f0 {:.1}", f0(&x, sr));
    for st in [-12.0f32, -5.0, 5.0, 9.0, 12.0] {
        for (fr, label) in [(0.0f32, "formant kept"), (micfx_dsp::pitch::voice(st).1, "voice map")] {
            let mut p = micfx_dsp::psola::Psola::new(48000);
            let mut y = x.clone();
            for c in y.chunks_mut(480) { p.process(c, 2f32.powf(st / 12.0), 2f32.powf(fr / 12.0)); }
            println!("PSOLA st {:+3} {:12} → ratio {:.3} (want {:.3}) latency {:.1} ms rms {:.4}/{:.4}", st, label, f0(&y, sr) / f, 2f32.powf(st / 12.0), p.latency() as f32 / 48.0,
                (y[48000..].iter().map(|v| v*v).sum::<f32>()/48000.0).sqrt(), (x[48000..].iter().map(|v| v*v).sum::<f32>()/48000.0).sqrt());
        }
    }
    if std::env::args().nth(1).as_deref() == Some("psola") { return; }
    for (blk, int) in [(960, 240), (1440, 240), (1920, 480), (1920, 240), (2400, 480), (2880, 480), (3840, 960), (5760, 1440)] {
        for st in [-12.0f32, -5.0, 5.0, 12.0] {
            for comp in [0, 1] {
                unsafe {
                    let h = signalsmith_stretch_create(1, blk, int);
                    signalsmith_stretch_set_transpose_factor_semitones(h, st, 0.0);
                    if comp == 1 { signalsmith_stretch_set_formant_factor_semitones(h, 0.0, 1); signalsmith_stretch_set_formant_base(h, 0.0); }
                    let mut out = vec![0f32; n];
                    let mut inp = x.clone();
                    for (i, o) in inp.chunks_mut(480).zip(out.chunks_mut(480)) { signalsmith_stretch_process(h, i.as_mut_ptr(), i.len(), o.as_mut_ptr(), o.len()); }
                    let lat = signalsmith_stretch_input_latency(h) + signalsmith_stretch_output_latency(h);
                    print!("blk {:4} int {:4} lat {:5.1}ms st {:+3} comp {} → ratio {:.3} (want {:.3})   ", blk, int, lat as f32 / 48.0, st, comp, f0(&out, sr) / f, 2f32.powf(st / 12.0));
                    println!();
                }
            }
        }
    }
}
// (see psola_sweep below)
