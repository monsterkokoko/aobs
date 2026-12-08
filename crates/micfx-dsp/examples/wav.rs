//! Offline check: run a WAV (mono, 48 kHz) through the chain in 10 ms buffers.
//! cargo run --release -p micfx-dsp --example wav -- in.wav out.wav [denoise=q|f|off] [strength] [pitch] [fast] [glitch]
use micfx_dsp::{Chain, DenoiseMode, Params};
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut r = hound::WavReader::open(&a[1]).unwrap();
    let spec = r.spec();
    let sr = spec.sample_rate;
    let x: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Int => r.samples::<i32>().map(|s| s.unwrap() as f32 / (1 << (spec.bits_per_sample - 1)) as f32).collect(),
        hound::SampleFormat::Float => r.samples::<f32>().map(|s| s.unwrap()).collect(),
    };
    let ch = spec.channels as usize;
    let mut mono: Vec<f32> = x.chunks(ch).map(|c| c.iter().sum::<f32>() / ch as f32).collect();
    let denoise = match a.get(3).map(|s| s.as_str()) {
        Some("q") => DenoiseMode::Quality,
        Some("f") => DenoiseMode::Fast,
        _ => DenoiseMode::Off,
    };
    let p = Params {
        denoise,
        strength: a.get(4).and_then(|s| s.parse().ok()).unwrap_or(1.0),
        pitch: a.get(5).and_then(|s| s.parse().ok()).unwrap_or(0.0),
        pitch_fast: a.get(6).map(|s| s == "1").unwrap_or(false),
        glitch: a.get(7).and_then(|s| s.parse().ok()).unwrap_or(0.0),
    };
    let mut c = Chain::new(sr);
    // let DeepFilterNet load like it would in a live stream
    if denoise == DenoiseMode::Quality {
        let mut warm = vec![0.0; 480];
        let t = Instant::now();
        while !c.denoise_ready() && t.elapsed().as_secs() < 20 {
            c.process(&mut warm, &p);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        eprintln!("dfn ready after {:?}", t.elapsed());
    }
    let blk = (sr / 100) as usize;
    let t = Instant::now();
    let mut worst = 0f64;
    for chunk in mono.chunks_mut(blk) {
        let t0 = Instant::now();
        c.process(chunk, &p);
        worst = worst.max(t0.elapsed().as_secs_f64());
    }
    let el = t.elapsed().as_secs_f64();
    let dur = mono.len() as f64 / sr as f64;
    eprintln!(
        "{:?}: {:.1}s audio in {:.3}s = {:.2}% of real time, worst block {:.2} ms, latency {:.1} ms",
        p, dur, el, 100.0 * el / dur, worst * 1000.0, c.latency() as f64 * 1000.0 / sr as f64
    );
    let mut w = hound::WavWriter::create(&a[2], hound::WavSpec { channels: 1, sample_rate: sr, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }).unwrap();
    for s in mono {
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).unwrap();
    }
}
