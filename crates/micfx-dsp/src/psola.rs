//! Low-latency pitch shifting for speech: TD-PSOLA with formant control.
//!
//! The voice is cut into two-period grains around marks one period apart
//! (period found by YIN on a 12 kHz copy of the past 33 ms), and the grains
//! are laid down again closer together (higher pitch) or further apart
//! (lower). Each grain keeps its own shape, so the formants stay put; to move
//! them, the grain is squeezed or stretched by the formant factor.
//!
//! Latency follows the voice: about 2.5 periods (≈ 25 ms for a 100 Hz male
//! voice, less for higher voices and for unvoiced sounds).

const RING: usize = 1 << 13;
const MASK: usize = RING - 1;
const DEC: usize = 4;
/// YIN at 12 kHz: 60..600 Hz.
const TAU_MIN: usize = 20;
const TAU_MAX: usize = 200;
const YIN_W: usize = 200;
const DRING: usize = 1 << 10;
const DMASK: usize = DRING - 1;

pub struct Psola {
    sr: f32,
    n: u64,
    x: Vec<f32>,
    acc: Vec<f32>,
    dec: Vec<f32>,
    dn: u64,
    dsum: f32,
    dcnt: usize,
    /// Current analysis period in samples, and voicing.
    period: f32,
    voiced: bool,
    unvoiced_period: f32,
    since_yin: usize,
    /// Analysis marks: (position, period, voiced).
    marks: Vec<(f64, f32, bool)>,
    mark_head: usize,
    next_mark: f64,
    /// Next synthesis mark (absolute, input timeline) and output delay.
    next_syn: f64,
    delay: usize,
    yin_buf: Vec<f32>,
    energy: f32,
}

impl Psola {
    pub fn new(sr: u32) -> Psola {
        let sr_f = sr as f32;
        let delay = (sr_f * 0.040) as usize; // grains may reach 40 ms around their mark
        Psola {
            sr: sr_f,
            n: 0,
            x: vec![0.0; RING],
            acc: vec![0.0; RING],
            dec: vec![0.0; DRING],
            dn: 0,
            dsum: 0.0,
            dcnt: 0,
            period: sr_f * 0.005,
            voiced: false,
            unvoiced_period: sr_f * 0.005,
            since_yin: 0,
            marks: vec![(0.0, sr_f * 0.005, false); 64],
            mark_head: 0,
            next_mark: 0.0,
            next_syn: 0.0,
            delay,
            yin_buf: vec![0.0; TAU_MAX + 1],
            energy: 0.0,
        }
    }

    pub fn reset(&mut self) {
        let sr = self.sr as u32;
        *self = Psola::new(sr);
    }

    /// Typical delay for the current voice, in frames.
    /// Frames before the first real output after a reset.
    pub fn warmup(&self) -> usize {
        self.delay
    }

    pub fn latency(&self) -> usize {
        (self.period * 2.5) as usize
    }

    fn yin(&mut self) {
        // need YIN_W + TAU_MAX decimated samples of history
        if self.dn < (YIN_W + TAU_MAX) as u64 {
            return;
        }
        let start = self.dn as usize - (YIN_W + TAU_MAX);
        let at = |i: usize| self.dec[(start + i) & DMASK];
        let mut e = 0.0;
        for i in 0..YIN_W {
            e += at(i) * at(i);
        }
        self.energy = e / YIN_W as f32;
        if self.energy < 1e-6 {
            // below ~ −60 dBFS: silence
            self.voiced = false;
            return;
        }
        let d = &mut self.yin_buf;
        d[0] = 1.0;
        let mut run = 0.0;
        let mut best = (0usize, f32::MAX);
        let mut found = 0usize;
        for tau in 1..=TAU_MAX {
            let mut s = 0.0;
            for i in 0..YIN_W {
                let v = self.dec[(start + i) & DMASK] - self.dec[(start + i + tau) & DMASK];
                s += v * v;
            }
            run += s;
            let dn = if run > 0.0 { s * tau as f32 / run } else { 1.0 };
            d[tau] = dn;
            if tau >= TAU_MIN {
                if dn < best.1 {
                    best = (tau, dn);
                }
                if found == 0 && dn < 0.15 {
                    found = tau;
                }
            }
        }
        let mut tau = if found > 0 {
            // walk down to the local minimum
            let mut t = found;
            while t < TAU_MAX && d[t + 1] < d[t] {
                t += 1;
            }
            t
        } else {
            best.0
        };
        let ok = d[tau] < 0.35;
        self.voiced = ok;
        if !ok {
            return;
        }
        // parabolic refinement, then back to the full rate
        let mut t = tau as f32;
        if tau > 1 && tau < TAU_MAX {
            let (a, b, c) = (d[tau - 1], d[tau], d[tau + 1]);
            let den = a - 2.0 * b + c;
            if den.abs() > 1e-9 {
                t += 0.5 * (a - c) / den;
            }
        }
        tau = tau.max(1);
        let _ = tau;
        let p = t * DEC as f32;
        // gentle smoothing unless it jumped (new note / octave)
        self.period = if (p / self.period - 1.0).abs() < 0.15 { 0.7 * self.period + 0.3 * p } else { p };
    }

    fn latest_mark(&self, avail: f64) -> (f64, f32, bool) {
        // the newest mark whose whole grain (±period) is in the past
        let mut best = self.marks[(self.mark_head + 63) & 63];
        for k in 0..64 {
            let m = self.marks[(self.mark_head + 63 - k) & 63];
            if m.0 + m.1 as f64 <= avail {
                best = m;
                break;
            }
        }
        best
    }

    #[inline]
    fn x_at(&self, pos: f64) -> f32 {
        let i = pos.floor();
        let f = (pos - i) as f32;
        let i = i as i64;
        if i < 0 {
            return 0.0;
        }
        let a = self.x[(i as usize) & MASK];
        let b = self.x[((i + 1) as usize) & MASK];
        a + f * (b - a)
    }

    /// `ratio` = pitch factor, `formant` = formant factor (both > 0).
    pub fn process(&mut self, buf: &mut [f32], ratio: f32, formant: f32) {
        let ratio = ratio.clamp(0.25, 4.0);
        let k = formant.clamp(0.25, 4.0);
        let hop = (self.sr * 0.005) as usize;
        for s in buf.iter_mut() {
            let n = self.n;
            self.x[(n as usize) & MASK] = *s;
            // decimated copy for YIN
            self.dsum += *s;
            self.dcnt += 1;
            if self.dcnt == DEC {
                self.dec[(self.dn as usize) & DMASK] = self.dsum / DEC as f32;
                self.dn += 1;
                self.dsum = 0.0;
                self.dcnt = 0;
            }
            self.since_yin += 1;
            if self.since_yin >= hop {
                self.since_yin = 0;
                self.yin();
            }
            // analysis marks, one period apart
            let pa = if self.voiced { self.period } else { self.unvoiced_period };
            while self.next_mark <= n as f64 {
                self.marks[self.mark_head] = (self.next_mark, pa, self.voiced);
                self.mark_head = (self.mark_head + 1) & 63;
                self.next_mark += pa as f64;
            }
            // synthesis: lay grains down just before the output reaches them
            let c = n as f64 - self.delay as f64;
            loop {
                let (a, ta, voiced) = self.latest_mark(n as f64);
                let kk = k;
                let lout = (ta / kk).min(self.delay as f32 * 0.9);
                if self.next_syn - lout as f64 > c {
                    break;
                }
                let r = if voiced { ratio } else { 1.0 };
                let gain = (kk / r).sqrt();
                let sc = self.next_syn;
                let l = lout as i64;
                for j in -l..=l {
                    let w = 0.5 + 0.5 * (std::f32::consts::PI * j as f32 / (lout + 1.0)).cos();
                    let src = a + j as f64 * kk as f64;
                    let pos = sc + j as f64;
                    if pos < 0.0 {
                        continue;
                    }
                    self.acc[(pos as usize) & MASK] += self.x_at(src) * w * gain;
                }
                self.next_syn += (ta / r).max(16.0) as f64;
            }
            // output the delayed accumulator
            let out = if c >= 0.0 {
                let i = (c as usize) & MASK;
                let v = self.acc[i];
                self.acc[i] = 0.0;
                v
            } else {
                0.0
            };
            *s = if out.is_finite() { out } else { 0.0 };
            self.n += 1;
        }
    }
}
