//! Pitch shifting. One slider in semitones drives both the pitch and the
//! formants (the "size" of the throat): near the middle the formants move
//! little, so a woman's or a child's voice sounds like a person; at the ends
//! they move with the pitch, for a cartoon chipmunk or a giant.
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
            signalsmith_stretch_set_formant_factor_semitones(self.h, f, 1);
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
    } else if st >= -5.0 {
        // ты → бас (−5): formants at ½
        st * 0.5
    } else {
        // бас → великан (−12): most of the way
        let t = (-st - 5.0) / 7.0;
        -2.5 * (1.0 - t) - 10.0 * t
    };
    (st, f)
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
        let fading = self.fade_pos < self.fade_len || self.warm > 0;
        if fading {
            self.render(self.prev, st, n, false);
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
        }
    }
}
