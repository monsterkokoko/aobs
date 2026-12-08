//! "Bad connection": one knob, 0..1.
//!
//! A two-state (Gilbert–Elliott) model decides every 10 ms whether the line
//! is good or in a burst of loss, like real packet loss. A burst is heard as
//! one of what call apps do with lost packets: a dropout, a robotic buzz
//! (the last 10 ms repeated, as concealment does) or a crushed, low-bitrate
//! sound. Higher settings make bursts more frequent and longer, and past the
//! middle the good stretches get a cheap-codec crunch as well.

const FRAME_MS: u32 = 10;
const XFADE_MS: f32 = 2.0;

#[derive(Clone, Copy, PartialEq)]
enum Burst {
    Drop,
    Robot,
    Crush,
}

pub struct Glitch {
    frame: usize,
    pos: usize,
    rng: u64,
    bad: Option<Burst>,
    /// Last good 10 ms, replayed by the robot.
    last: Vec<f32>,
    rec: Vec<f32>,
    rep: usize,
    rep_gain: f32,
    /// Blend toward the burst sound, smoothed (0 = good).
    w: f32,
    w_step: f32,
    hold: f32,
    hold_n: u32,
    lp: f32,
}

impl Glitch {
    pub fn new(sr: u32) -> Glitch {
        let frame = (sr * FRAME_MS / 1000) as usize;
        Glitch {
            frame,
            pos: 0,
            rng: 0x9E37_79B9_7F4A_7C15,
            bad: None,
            last: vec![0.0; frame],
            rec: vec![0.0; frame],
            rep: 0,
            rep_gain: 1.0,
            w: 0.0,
            w_step: 1.0 / (sr as f32 * XFADE_MS / 1000.0),
            hold: 0.0,
            hold_n: 0,
            lp: 0.0,
        }
    }

    fn rand(&mut self) -> f32 {
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        ((self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32) / (1u64 << 24) as f32
    }

    fn next_frame(&mut self, g: f32) {
        // the frame just finished was good → keep it for the robot
        if self.bad.is_none() {
            std::mem::swap(&mut self.last, &mut self.rec);
        }
        if g <= 0.001 {
            self.bad = None;
            return;
        }
        match self.bad {
            None => {
                // chance per 10 ms to start a burst: ~0.1 % … 10 %
                let p = g * g * 0.10 + g * 0.01;
                if self.rand() < p {
                    let r = self.rand();
                    let drop = 0.45 + 0.2 * g;
                    self.bad = Some(if r < drop {
                        Burst::Drop
                    } else if r < drop + 0.3 {
                        Burst::Robot
                    } else {
                        Burst::Crush
                    });
                    self.rep = 0;
                    self.rep_gain = 1.0;
                }
            }
            Some(_) => {
                // bursts last ~20 ms at low settings, ~120 ms at the top
                let p_end = 0.5 - 0.42 * g;
                if self.rand() < p_end {
                    self.bad = None;
                }
            }
        }
    }

    pub fn process(&mut self, buf: &mut [f32], g: f32) {
        let g = g.clamp(0.0, 1.0);
        if g <= 0.001 && self.bad.is_none() && self.w <= 0.0 {
            self.pos = 0;
            return;
        }
        let codec = ((g - 0.55) / 0.45).clamp(0.0, 1.0);
        for s in buf.iter_mut() {
            if self.pos == 0 {
                self.next_frame(g);
            }
            let x = *s;
            self.rec[self.pos] = x;
            self.pos += 1;
            if self.pos >= self.frame {
                self.pos = 0;
            }

            // good path, with a growing cheap-codec crunch at high settings
            let good = if codec > 0.0 { self.crunch(x, codec * 0.6) } else { x };

            let target = if self.bad.is_some() { 1.0 } else { 0.0 };
            if self.w < target {
                self.w = (self.w + self.w_step).min(1.0);
            } else if self.w > target {
                self.w = (self.w - self.w_step).max(0.0);
            }
            let burst = match self.bad {
                None | Some(Burst::Drop) => 0.0,
                Some(Burst::Robot) => {
                    let y = self.last[self.rep] * self.rep_gain;
                    self.rep += 1;
                    if self.rep >= self.frame {
                        self.rep = 0;
                        self.rep_gain *= 0.85;
                    }
                    y
                }
                Some(Burst::Crush) => self.crunch(x, 1.0),
            };
            *s = good * (1.0 - self.w) + burst * self.w;
        }
    }

    /// Sample-and-hold, few bits and a dull low-pass: a starved codec.
    fn crunch(&mut self, x: f32, amt: f32) -> f32 {
        let hold_len = 1 + (amt * 7.0) as u32;
        if self.hold_n == 0 {
            self.hold = x;
        }
        self.hold_n = (self.hold_n + 1) % hold_len;
        let bits = 16.0 - amt * 12.0;
        let q = (2.0f32).powf(bits - 1.0);
        let y = (self.hold * q).round() / q;
        let a = 1.0 - amt * 0.7;
        self.lp += a * (y - self.lp);
        x * (1.0 - amt) + self.lp * amt * 0.9
    }
}
