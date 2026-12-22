//! Pitch shifting. One slider in semitones drives both the pitch and the
//! formants (the "size" of the throat). Up, the formants move little near
//! the middle, so a woman's or a child's voice sounds like a person, and
//! catch up at the end for a cartoon chipmunk. Down, they move with the
//! pitch, a plain shift: a bigger, lower person, with no spectral-envelope
//! guesswork to warble (the envelope follows a detected f0 and flutters).
//! The shifted voice is then brought back to the input's loudness.
//!
//! Two engines: quality (Signalsmith's spectral shifter, vendored C++, MIT,
//! 60 ms: shorter blocks lose a low male voice altogether, measured) and fast
//! (our TD-PSOLA, about 2.5 voice periods, ≈ 25 ms). Bypassed at 0 semitones,
//! so it costs nothing then.

use std::ffi::c_void;

use crate::fade;
use crate::psola::Psola;

#[allow(non_camel_case_types)]
type handle = *mut c_void;

extern "C" {
    fn signalsmith_stretch_create(channel_count: i32, block_length: usize, interval: usize) -> handle;
    fn signalsmith_stretch_destroy(h: handle);
    fn signalsmith_stretch_reset(h: handle);
    fn signalsmith_stretch_input_latency(h: handle) -> usize;
    fn signalsmith_stretch_output_latency(h: handle) -> usize;
    fn signalsmith_stretch_set_transpose_factor_semitones(h: handle, semitones: f32, tonality_limit: f32);
    fn signalsmith_stretch_set_formant_factor_semitones(h: handle, semitones: f32, compensate_pitch: i32);
    fn signalsmith_stretch_set_formant_base(h: handle, frequency: f32);
    fn signalsmith_stretch_process(h: handle, input: *mut f32, input_length: usize, output: *mut f32, output_length: usize);
}

struct Engine {
    h: handle,
    lat: usize,
    st: f32,
}

unsafe impl Send for Engine {}

impl Engine {
    fn new(block: usize, interval: usize) -> Engine {
        let h = unsafe { signalsmith_stretch_create(1, block, interval) };
        let lat = unsafe { signalsmith_stretch_input_latency(h) + signalsmith_stretch_output_latency(h) };
        unsafe { signalsmith_stretch_set_formant_base(h, 0.0) }; // 0 = detect the voice
        Engine { h, lat, st: f32::NAN }
    }

    fn set(&mut self, st: f32) {
        if self.st == st {
            return;
        }
        self.st = st;
        let (p, f) = voice(st);
        unsafe {
            signalsmith_stretch_set_transpose_factor_semitones(self.h, p, 0.0);
            if f == p {
                // formants ride with the pitch: no formant pass at all
                signalsmith_stretch_set_formant_factor_semitones(self.h, 0.0, 0);
            } else {
                signalsmith_stretch_set_formant_factor_semitones(self.h, f, 1);
            }
        }
    }

    fn reset(&mut self) {
        unsafe { signalsmith_stretch_reset(self.h) };
        self.st = f32::NAN;
    }

    fn run(&mut self, input: &mut [f32], output: &mut [f32]) {
        unsafe { signalsmith_stretch_process(self.h, input.as_mut_ptr(), input.len(), output.as_mut_ptr(), output.len()) };
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { signalsmith_stretch_destroy(self.h) }
    }
}

/// Slider semitones → (pitch semitones, formant shift in semitones relative
/// to the original voice).
pub fn voice(st: f32) -> (f32, f32) {
    let st = st.clamp(-12.0, 12.0);
    let f = if st >= 0.0 {
        // ты → женщина (+5) → ребёнок (+9): formants follow at ~⅓;
        // ребёнок → бурундук (+12): they catch up with the pitch.
        if st <= 9.0 {
            st * 0.35
        } else {
            let t = (st - 9.0) / 3.0;
            9.0 * 0.35 * (1.0 - t) + 12.0 * t
        }
    } else {
        // ты → бас → великан: the formants go down with the pitch
        st
    };
    (st, f)
}

/// BS.1770 K-weighting (the ear's loudness curve), one channel.
#[derive(Clone, Copy)]
struct KWeight {
    c: [[f32; 5]; 2],
    z: [[f32; 2]; 2],
}

impl KWeight {
    fn new(sr: u32) -> KWeight {
        let sr = sr as f64;
        let pi = std::f64::consts::PI;
        // high shelf, +4 dB above ~1.7 kHz
        let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
        let k = (pi * f0 / sr).tan();
        let vh = 10f64.powf(g / 20.0);
        let vb = vh.powf(0.4996667741545416);
        let a0 = 1.0 + k / q + k * k;
        let s1 = [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
        // high pass at ~38 Hz
        let (f0, q) = (38.13547087602444, 0.5003270373238773);
        let k = (pi * f0 / sr).tan();
        let a0 = 1.0 + k / q + k * k;
        let s2 = [1.0, -2.0, 1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
        let f = |s: [f64; 5]| s.map(|v| v as f32);
        KWeight { c: [f(s1), f(s2)], z: [[0.0; 2]; 2] }
    }

    /// Mean square of the K-weighted block.
    fn energy(&mut self, x: &[f32]) -> f32 {
        let mut e = 0.0;
        for &v in x {
            let mut y = v;
            for (c, z) in self.c.iter().zip(self.z.iter_mut()) {
                // transposed direct form II
                let o = c[0] * y + z[0];
                z[0] = c[1] * y - c[3] * o + z[1];
                z[1] = c[2] * y - c[4] * o;
                y = o;
            }
            e += y * y;
        }
        if !self.z.iter().flatten().all(|v| v.is_finite()) {
            self.z = [[0.0; 2]; 2];
        }
        e / x.len().max(1) as f32
    }
}

/// Brings the shifted voice back to the loudness it went in with: shifting
/// loses 1–3 dB (the vocoder's phases, the formant pass, and a lower voice
/// sits where the ear hears less). Slow, and only while someone speaks.
struct Loudness {
    sr: f32,
    kin: KWeight,
    kout: KWeight,
    ein: f32,
    eout: f32,
    gain: f32,
}

impl Loudness {
    /// ≈ +1.6 dB until it has heard the voice: about what shifting loses.
    const PRIOR: f32 = 1.2;
    /// Seconds of speech the loudness is averaged over.
    const TAU: f32 = 2.0;
    /// −50 dB: quieter than this is not speech.
    const GATE: f32 = 1e-5;

    fn new(sr: u32) -> Loudness {
        Loudness { sr: sr as f32, kin: KWeight::new(sr), kout: KWeight::new(sr), ein: 1e-4 * Self::PRIOR * Self::PRIOR, eout: 1e-4, gain: Self::PRIOR }
    }

    /// Learn from a block (dry input, wet output before gain); the gain to
    /// apply, ramping from the last one: (from, to).
    fn update(&mut self, dry: &[f32], wet: &[f32]) -> (f32, f32) {
        let ei = self.kin.energy(dry);
        let eo = self.kout.energy(wet);
        // either side, so the wet's delayed onset and tail both count
        if ei.max(eo) > Self::GATE {
            let a = (dry.len() as f32 / (Self::TAU * self.sr)).min(1.0);
            self.ein += (ei - self.ein) * a;
            self.eout += (eo - self.eout) * a;
        }
        let from = self.gain;
        let to = (self.ein / self.eout.max(1e-12)).sqrt();
        self.gain = if to.is_finite() { to.clamp(0.7, 2.0) } else { from };
        (from, self.gain)
    }
}

const FADE_MS: u32 = 20;

pub struct Pitch {
    quality: Engine,
    fast: Psola,
    /// None = bypass, Some(true) = fast engine.
    cur: Option<bool>,
    prev: Option<bool>,
    /// Frames the newly started engine still needs before its output is real.
    warm: usize,
    fade_pos: usize,
    fade_len: usize,
    inp: Vec<f32>,
    a: Vec<f32>,
    b: Vec<f32>,
    loud: Loudness,
}

impl Pitch {
    pub fn new(sr: u32) -> Pitch {
        let ms = |m: u32| (sr * m / 1000) as usize;
        Pitch {
            quality: Engine::new(ms(60), ms(10)),
            fast: Psola::new(sr),
            cur: None,
            prev: None,
            warm: 0,
            fade_pos: usize::MAX,
            fade_len: ms(FADE_MS).max(1),
            inp: vec![0.0; crate::Chain::MAX_BLOCK],
            a: vec![0.0; crate::Chain::MAX_BLOCK],
            b: vec![0.0; crate::Chain::MAX_BLOCK],
            loud: Loudness::new(sr),
        }
    }

    pub fn latency(&self) -> usize {
        match self.cur {
            None => 0,
            Some(true) => self.fast.latency(),
            Some(false) => self.quality.lat,
        }
    }

    /// Latency of each engine, in frames: (quality, fast).
    pub fn latencies(&self) -> (usize, usize) {
        (self.quality.lat, self.fast.latency())
    }

    fn render(&mut self, which: Option<bool>, st: f32, n: usize, into_a: bool) {
        let mut out = std::mem::take(if into_a { &mut self.a } else { &mut self.b });
        match which {
            None => out[..n].copy_from_slice(&self.inp[..n]),
            Some(true) => {
                out[..n].copy_from_slice(&self.inp[..n]);
                let (p, f) = voice(st);
                self.fast.process(&mut out[..n], 2f32.powf(p / 12.0), 2f32.powf(f / 12.0));
            }
            Some(false) => {
                let mut inp = std::mem::take(&mut self.inp);
                self.quality.set(st);
                self.quality.run(&mut inp[..n], &mut out[..n]);
                self.inp = inp;
            }
        }
        if into_a {
            self.a = out;
        } else {
            self.b = out;
        }
    }

    pub fn process(&mut self, buf: &mut [f32], st: f32, fast: bool) {
        let n = buf.len().min(self.inp.len());
        let target = if st.abs() < 0.05 { None } else { Some(fast) };
        let idle = self.fade_pos >= self.fade_len && self.warm == 0;
        if target != self.cur && idle {
            self.prev = self.cur;
            self.cur = target;
            match target {
                Some(true) => {
                    self.fast.reset();
                    self.warm = self.fast.warmup();
                }
                Some(false) => {
                    self.quality.reset();
                    self.warm = self.quality.lat;
                }
                None => {}
            }
            self.fade_pos = 0;
        }
        if self.cur.is_none() && self.fade_pos >= self.fade_len {
            return; // bypass
        }
        self.inp[..n].copy_from_slice(&buf[..n]);
        self.render(self.cur, st, n, true);
        // loudness: learn from the live engine once it is warm, apply to
        // whichever wet sound is playing (never to the dry one)
        let (g0, g1) = if self.cur.is_some() && self.warm == 0 {
            self.loud.update(&self.inp[..n], &self.a[..n])
        } else {
            (self.loud.gain, self.loud.gain)
        };
        let step = (g1 - g0) / n.max(1) as f32;
        if self.cur.is_some() {
            for (i, s) in self.a[..n].iter_mut().enumerate() {
                *s *= g0 + step * (i + 1) as f32;
            }
        }
        let fading = self.fade_pos < self.fade_len || self.warm > 0;
        if fading {
            self.render(self.prev, st, n, false);
            if self.prev.is_some() {
                for s in self.b[..n].iter_mut() {
                    *s *= g1;
                }
            }
            for i in 0..n {
                let w = if self.warm > 0 {
                    self.warm -= 1;
                    0.0
                } else {
                    let w = fade(self.fade_pos, self.fade_len);
                    self.fade_pos = (self.fade_pos + 1).min(self.fade_len);
                    w
                };
                buf[i] = self.a[i] * w + self.b[i] * (1.0 - w);
            }
        } else {
            buf[..n].copy_from_slice(&self.a[..n]);
        }
        for s in buf[..n].iter_mut() {
            if !s.is_finite() {
                *s = 0.0;
            }
            // the loudness gain may push a shout past full scale: round the
            // peaks off softly above 0.9 instead of the hard clip downstream
            let a = s.abs();
            if a > 0.9 {
                *s = s.signum() * (0.9 + 0.1 * ((a - 0.9) / 0.1).tanh());
            }
        }
    }
}
