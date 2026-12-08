//! The microphone effect chain, mono, in place:
//! noise suppression → pitch → bad-connection glitches.
//! Real-time safe once built: no allocation in `process` except the one-off
//! hand-over of the DeepFilterNet model, which is built on a worker thread.

pub mod denoise;
pub mod glitch;
pub mod pitch;
pub mod psola;

pub use denoise::Mode as DenoiseMode;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub denoise: DenoiseMode,
    /// 0..1: how much noise to take away (1 = all it can).
    pub strength: f32,
    /// Semitones, −12 (giant) .. +12 (chipmunk).
    pub pitch: f32,
    pub pitch_fast: bool,
    /// 0..1: how bad the "connection" is.
    pub glitch: f32,
}

impl Default for Params {
    fn default() -> Self {
        Params { denoise: DenoiseMode::Off, strength: 1.0, pitch: 0.0, pitch_fast: false, glitch: 0.0 }
    }
}

pub struct Chain {
    pub sr: u32,
    denoise: denoise::Denoiser,
    pitch: pitch::Pitch,
    glitch: glitch::Glitch,
}

impl Chain {
    /// Max frames per `process` call; longer buffers are split.
    pub const MAX_BLOCK: usize = 4096;

    pub fn new(sr: u32) -> Chain {
        Chain {
            sr,
            denoise: denoise::Denoiser::new(sr),
            pitch: pitch::Pitch::new(sr),
            glitch: glitch::Glitch::new(sr),
        }
    }

    /// Noise suppression needs 48 kHz.
    pub fn denoise_supported(&self) -> bool {
        self.sr == 48_000
    }

    /// Process `buf` (mono) in place.
    pub fn process(&mut self, buf: &mut [f32], p: &Params) {
        for chunk in buf.chunks_mut(Self::MAX_BLOCK) {
            if self.denoise_supported() {
                self.denoise.process(chunk, p.denoise, p.strength);
            }
            self.pitch.process(chunk, p.pitch, p.pitch_fast);
            self.glitch.process(chunk, p.glitch);
        }
    }

    /// Current delay through the chain, in frames.
    pub fn latency(&self) -> usize {
        self.denoise.latency() + self.pitch.latency()
    }

    /// Start building DeepFilterNet in the background.
    pub fn preload(&mut self) {
        if self.denoise_supported() {
            self.denoise.preload();
        }
    }

    /// A stage failed and fell back (DeepFilterNet couldn't load or run).
    pub fn failed(&self) -> bool {
        self.denoise.failed
    }

    /// Pitch engine latencies in frames: (quality, fast).
    pub fn pitch_latencies(&self) -> (usize, usize) {
        self.pitch.latencies()
    }

    /// The DeepFilterNet model is ready (it loads in the background).
    pub fn denoise_ready(&self) -> bool {
        self.denoise.quality_ready()
    }
}

/// Equal-power-ish crossfade weight for step `i` of `n`.
#[inline]
pub(crate) fn fade(i: usize, n: usize) -> f32 {
    let x = (i as f32 + 0.5) / n as f32;
    0.5 - 0.5 * (std::f32::consts::PI * x).cos()
}
