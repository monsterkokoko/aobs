//! Noise suppression in hops of 10 ms at 48 kHz.
//!
//! - Quality: DeepFilterNet3 (30 ms delay, ~2.5 % of a core).
//! - Fast: RNNoise (10 ms delay, next to nothing).
//!
//! DeepFilterNet's model takes a moment to build, so that happens on a worker
//! thread; RNNoise stands in until it's ready. Switching modes crossfades over
//! 20 ms, so nothing clicks.

use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, TryRecvError};

use deep_filter_rt::tract::DfTract;
use ndarray::{ArrayView2, ArrayViewMut2};
use nnnoiseless::DenoiseState;

use crate::fade;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    Quality,
    Fast,
}

pub const HOP: usize = 480;
const FADE: usize = 2 * HOP;
/// RNNoise puts a hop out one hop after it went in.
pub const RNN_DELAY: usize = HOP;

enum Dfn {
    Idle,
    Loading(Receiver<DfTract>),
    Ready(Box<DfTract>),
    /// Building or running it failed; Fast takes over for good.
    Broken,
}

pub struct Denoiser {
    sr: u32,
    dfn: Dfn,
    dfn_lim: f32,
    rnn: Box<DenoiseState<'static>>,
    inq: VecDeque<f32>,
    outq: VecDeque<f32>,
    /// Extra frames of delay added because the host's buffers don't line up
    /// with our hops.
    prime: usize,
    hop_in: [f32; HOP],
    /// The last two input hops, to line the dry signal up with RNNoise.
    dry_hist: [f32; 2 * HOP],
    a: [f32; HOP],
    b: [f32; HOP],
    cur: Mode,
    prev: Mode,
    fade_pos: usize,
    pub failed: bool,
    /// DeepFilterNet judges "is there speech" on absolute level: below
    /// about -10 dB local SNR it outputs silence, and a quiet mic (-40 dBFS
    /// speech) lands there. So its input is brought up to a normal level and
    /// its output back down by the gain that hop went in with.
    lvl_env: f32,
    lvl_gain: f32,
    lvl_hist: VecDeque<f32>,
}

/// Speech level DeepFilterNet gets to see (RMS), and how far up a quiet mic
/// may be brought for it.
const LVL_TARGET: f32 = 0.05;
const LVL_MAX_GAIN: f32 = 60.0;

impl Denoiser {
    pub fn new(sr: u32) -> Self {
        Denoiser {
            sr,
            dfn: Dfn::Idle,
            dfn_lim: -1.0,
            rnn: DenoiseState::new(),
            inq: VecDeque::with_capacity(8 * HOP),
            outq: VecDeque::with_capacity(8 * HOP),
            prime: 0,
            hop_in: [0.0; HOP],
            dry_hist: [0.0; 2 * HOP],
            a: [0.0; HOP],
            b: [0.0; HOP],
            cur: Mode::Off,
            prev: Mode::Off,
            fade_pos: FADE,
            failed: false,
            lvl_env: 0.0,
            lvl_gain: 0.0,
            lvl_hist: VecDeque::with_capacity(16),
        }
    }

    pub fn quality_ready(&self) -> bool {
        matches!(self.dfn, Dfn::Ready(_))
    }

    /// Start building DeepFilterNet in the background (no-op if under way).
    pub fn preload(&mut self) {
        if let Dfn::Idle = self.dfn {
            let (tx, rx) = channel();
            let spawned = std::thread::Builder::new().name("micfx-dfn".into()).spawn(move || {
                if let Ok(df) = std::panic::catch_unwind(DfTract::default) {
                    let _ = tx.send(df);
                }
            });
            self.dfn = if spawned.is_ok() { Dfn::Loading(rx) } else { Dfn::Broken };
        }
    }

    fn poll_dfn(&mut self) {
        if let Dfn::Loading(rx) = &self.dfn {
            match rx.try_recv() {
                Ok(df) => {
                    self.dfn = Dfn::Ready(Box::new(df));
                    self.dfn_lim = -1.0;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.dfn = Dfn::Broken;
                    self.failed = true;
                }
            }
        }
    }

    fn delay_of(&self, m: Mode) -> usize {
        match (m, &self.dfn) {
            (Mode::Quality, Dfn::Ready(df)) => df.delay(),
            (Mode::Fast, _) => RNN_DELAY,
            _ => 0,
        }
    }

    pub fn latency(&self) -> usize {
        self.delay_of(self.cur) + self.prime
    }

    pub fn process(&mut self, buf: &mut [f32], want: Mode, strength: f32) {
        if want == Mode::Off && self.cur == Mode::Off && self.fade_pos >= FADE && self.inq.is_empty() && self.outq.is_empty() {
            return; // fully idle: no FIFO, no delay
        }
        if want == Mode::Quality {
            self.preload();
        }
        self.poll_dfn();
        self.inq.extend(buf.iter().copied());
        while self.inq.len() >= HOP {
            for s in self.hop_in.iter_mut() {
                *s = self.inq.pop_front().unwrap_or(0.0);
            }
            self.hop(want, strength);
        }
        if self.outq.len() < buf.len() {
            // The host's buffer isn't a multiple of our hop: delay for good
            // by what's missing, once, instead of starving every call.
            let missing = buf.len() - self.outq.len();
            self.prime += missing;
            for _ in 0..missing {
                self.outq.push_front(0.0);
            }
        }
        for s in buf.iter_mut() {
            *s = self.outq.pop_front().unwrap_or(0.0);
        }
        // Back to idle once everything has drained after switching off.
        if want == Mode::Off && self.cur == Mode::Off && self.fade_pos >= FADE && self.inq.is_empty() && self.outq.is_empty() {
            self.prime = 0;
        }
    }

    fn hop(&mut self, want: Mode, strength: f32) {
        let target = match want {
            Mode::Quality if self.quality_ready() => Mode::Quality,
            Mode::Quality if !matches!(self.dfn, Dfn::Broken) => Mode::Fast, // stand-in while loading
            Mode::Quality => Mode::Fast,
            m => m,
        };
        if target != self.cur && self.fade_pos >= FADE {
            self.prev = self.cur;
            self.cur = target;
            self.fade_pos = 0;
        }
        // keep the dry history (for RNNoise's dry mix)
        self.dry_hist.copy_within(HOP.., 0);
        self.dry_hist[HOP..].copy_from_slice(&self.hop_in);

        let db = strength_db(strength);
        let fading = self.fade_pos < FADE;
        let cur = self.cur;
        let prev = self.prev;
        let mut a = self.a;
        self.render(cur, db, &mut a);
        if fading {
            let mut b = self.b;
            self.render(prev, db, &mut b);
            for i in 0..HOP {
                let w = fade(self.fade_pos + i, FADE);
                a[i] = a[i] * w + b[i] * (1.0 - w);
            }
            self.fade_pos += HOP;
        }
        self.outq.extend(a.iter().copied());
    }

    fn render(&mut self, m: Mode, db: f32, out: &mut [f32; HOP]) {
        match m {
            Mode::Off => out.copy_from_slice(&self.hop_in),
            Mode::Fast => {
                let mut inp = [0.0f32; HOP];
                for (d, s) in inp.iter_mut().zip(self.hop_in.iter()) {
                    *d = s * 32768.0;
                }
                self.rnn.process_frame(out, &inp);
                // RNNoise can't be told how far to go: mix the (aligned)
                // dry signal back in to limit it like DeepFilterNet's limit.
                let g = if db >= 100.0 { 0.0 } else { 10f32.powf(-db / 20.0) };
                let dry = &self.dry_hist[HOP - RNN_DELAY..][..HOP];
                for (o, d) in out.iter_mut().zip(dry.iter()) {
                    let w = *o / 32768.0;
                    *o = w + g * (d - w);
                }
            }
            Mode::Quality => {
                let lim_changed = (self.dfn_lim - db).abs() > 0.05;
                let ok = match &mut self.dfn {
                    Dfn::Ready(df) => {
                        if lim_changed {
                            df.set_atten_lim(db);
                        }
                        let delay = df.delay();
                        let g_in = level_gain(&self.hop_in, &mut self.lvl_env, &mut self.lvl_gain);
                        // the hop coming out went in `delay` samples ago
                        self.lvl_hist.push_back(g_in);
                        let back = (delay + HOP / 2) / HOP;
                        while self.lvl_hist.len() > back + 1 {
                            self.lvl_hist.pop_front();
                        }
                        let g_out = if self.lvl_hist.len() == back + 1 { self.lvl_hist[0] } else { g_in };
                        let mut scaled = [0.0f32; HOP];
                        for (d, s) in scaled.iter_mut().zip(self.hop_in.iter()) {
                            *d = s * g_in;
                        }
                        let inp = ArrayView2::from_shape((1, HOP), &scaled[..]).unwrap();
                        let o = ArrayViewMut2::from_shape((1, HOP), &mut out[..]).unwrap();
                        let ok = df.process(inp, o).is_ok();
                        let k = 1.0 / g_out;
                        for v in out.iter_mut() {
                            *v *= k;
                        }
                        ok
                    }
                    _ => false,
                };
                if lim_changed {
                    self.dfn_lim = db;
                }
                if !ok {
                    self.dfn = Dfn::Broken;
                    self.failed = true;
                    out.copy_from_slice(&self.hop_in);
                }
            }
        }
        for s in out.iter_mut() {
            if !s.is_finite() {
                *s = 0.0;
            }
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sr
    }
}

/// The gain for this hop going into DeepFilterNet: follows the speech
/// level (fast up, slower down) and moves at most 0.2 dB a hop, except that
/// it starts right where it should and drops at once when a loud hop would
/// overshoot. `gain` 0 = not started.
fn level_gain(hop: &[f32], env: &mut f32, gain: &mut f32) -> f32 {
    let rms = (hop.iter().map(|s| s * s).sum::<f32>() / hop.len() as f32).sqrt();
    let rms = if rms.is_finite() { rms } else { 0.0 };
    let first = *gain == 0.0;
    *env = if first {
        rms
    } else if rms > *env {
        *env + (rms - *env) * 0.3
    } else {
        (*env * 0.993).max(rms) // ~6 dB a second down
    };
    *env = env.max(1e-5);
    let target = (LVL_TARGET / *env).clamp(1.0, LVL_MAX_GAIN);
    const STEP: f32 = 1.023; // 0.2 dB
    *gain = if first { target } else { target.clamp(*gain / STEP, *gain * STEP) };
    if rms * *gain > 4.0 * LVL_TARGET {
        *gain = (4.0 * LVL_TARGET / rms).max(1.0);
    }
    *gain
}

/// Strength 0..1 → attenuation limit in dB: 0 → 6 dB, ½ → ~25 dB, 1 → no limit.
pub fn strength_db(s: f32) -> f32 {
    let s = s.clamp(0.0, 1.0);
    if s >= 0.999 {
        100.0
    } else {
        6.0 * (100.0f32 / 6.0).powf(s)
    }
}
