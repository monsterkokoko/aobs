//! Loudness of pitch variants on a voice WAV (mono, 48 kHz).
//! cargo run --release -p micfx-dsp --example loud -- in.wav st [outdir]
use micfx_dsp::{Chain, DenoiseMode, Params};
use std::ffi::c_void;
extern "C" {
    fn signalsmith_stretch_create(c: i32, b: usize, i: usize) -> *mut c_void;
    fn signalsmith_stretch_set_transpose_factor_semitones(h: *mut c_void, s: f32, t: f32);
    fn signalsmith_stretch_set_formant_factor_semitones(h: *mut c_void, s: f32, c: i32);
    fn signalsmith_stretch_process(h: *mut c_void, i: *mut f32, n: usize, o: *mut f32, m: usize);
}

fn biquad(x: &[f32], b: [f64; 3], a: [f64; 3]) -> Vec<f32> {
    let (mut x1, mut x2, mut y1, mut y2) = (0f64, 0f64, 0f64, 0f64);
    x.iter()
        .map(|&v| {
            let v = v as f64;
            let y = b[0] * v + b[1] * x1 + b[2] * x2 - a[1] * y1 - a[2] * y2;
            x2 = x1;
            x1 = v;
            y2 = y1;
            y1 = y;
            y as f32
        })
        .collect()
}

/// BS.1770 gated loudness, 48 kHz.
fn lufs(x: &[f32]) -> f64 {
    let k = biquad(x, [1.53512485958697, -2.69169618940638, 1.19839281085285], [1.0, -1.69065929318241, 0.73248077421585]);
    let k = biquad(&k, [1.0, -2.0, 1.0], [1.0, -1.99004745483398, 0.99007225036621]);
    let (blk, hop) = (19200, 4800);
    let ms: Vec<f64> = (0..k.len().saturating_sub(blk) / hop)
        .map(|i| k[i * hop..i * hop + blk].iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / blk as f64)
        .filter(|m| -0.691 + 10.0 * m.log10() > -70.0)
        .collect();
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let rel = -0.691 + 10.0 * mean(&ms).log10() - 10.0;
    let g: Vec<f64> = ms.into_iter().filter(|m| -0.691 + 10.0 * m.log10() > rel).collect();
    -0.691 + 10.0 * mean(&g).log10()
}

fn rms_db(x: &[f32]) -> f64 {
    10.0 * (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).log10()
}

/// Energy share (dB) in a band, via a 2nd-order band-pass at fc, Q.
fn band_db(x: &[f32], fc: f64, q: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * fc / 48000.0;
    let al = w.sin() / (2.0 * q);
    let a0 = 1.0 + al;
    let y = biquad(x, [al / a0, 0.0, -al / a0], [1.0, -2.0 * w.cos() / a0, (1.0 - al) / a0]);
    rms_db(&y)
}

fn report(name: &str, x: &[f32], dir: Option<&str>) {
    let norm = std::env::var("NORM").ok().and_then(|v| v.parse::<f64>().ok());
    let owned: Vec<f32>;
    let x = if let Some(t) = norm {
        let g = 10f64.powf((t - lufs(x)) / 20.0) as f32;
        owned = x.iter().map(|v| v * g).collect();
        &owned[..]
    } else {
        x
    };
    let peak = x.iter().fold(0f32, |m, v| m.max(v.abs()));
    println!(
        "{:28} rms {:6.2} dB  LUFS {:6.2}  peak {:.3}  bands 150:{:6.1} 500:{:6.1} 1k:{:6.1} 2.5k:{:6.1} 5k:{:6.1}",
        name, rms_db(x), lufs(x), peak, band_db(x, 150.0, 1.0), band_db(x, 500.0, 1.0), band_db(x, 1000.0, 1.0), band_db(x, 2500.0, 1.0), band_db(x, 5000.0, 1.0)
    );
    if let Some(d) = dir {
        let mut w = hound::WavWriter::create(format!("{d}/{name}.wav"), hound::WavSpec { channels: 1, sample_rate: 48000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }).unwrap();
        for s in x {
            w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).unwrap();
        }
    }
}

fn ss(x: &[f32], st: f32, formant: Option<(f32, i32)>) -> Vec<f32> {
    unsafe {
        let h = signalsmith_stretch_create(1, 2880, 480);
        signalsmith_stretch_set_transpose_factor_semitones(h, st, 0.0);
        if let Some((f, c)) = formant {
            signalsmith_stretch_set_formant_factor_semitones(h, f, c);
        }
        let mut out = vec![0f32; x.len()];
        let mut inp = x.to_vec();
        for (i, o) in inp.chunks_mut(480).zip(out.chunks_mut(480)) {
            signalsmith_stretch_process(h, i.as_mut_ptr(), i.len(), o.as_mut_ptr(), o.len());
        }
        out
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut r = hound::WavReader::open(&a[1]).unwrap();
    let x: Vec<f32> = r.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0).collect();
    let st: f32 = a[2].parse().unwrap();
    let dir = a.get(3).map(|s| s.as_str());
    report("input", &x, dir);
    let chain = |fast: bool| {
        let mut c = Chain::new(48000);
        let p = Params { denoise: DenoiseMode::Off, strength: 1.0, pitch: st, pitch_fast: fast, glitch: 0.0 };
        let mut y = x.clone();
        for b in y.chunks_mut(480) {
            c.process(b, &p);
        }
        y
    };
    report("ours_quality", &chain(false), dir);
    report("ours_fast", &chain(true), dir);
    report("plain_shift", &ss(&x, st, None), dir);
    report("formants_kept", &ss(&x, st, Some((0.0, 1))), dir);
    let (_, f) = micfx_dsp::pitch::voice(st);
    report("voice_map_direct", &ss(&x, st, Some((f, 1))), dir);
}
