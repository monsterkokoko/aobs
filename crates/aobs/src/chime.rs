//! Short sounds for a key that flips a microphone effect: each effect has
//! its own voice, rising when it turns on and falling when it turns off.
//! Synthesised here (FM bells, a glide, a click) with the same numbers as
//! the player the sounds were picked in, then played from memory without
//! waiting.

use std::f64::consts::TAU;
use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const SR: u32 = 48_000;
/// Every sound is this long (s), tail included.
const LEN: f64 = 0.35;
/// Loudness: the picker's 60 % volume (squared) on a peak of 0.8.
const GAIN: f64 = 0.8 * 0.36;
/// Silence (s) before the sound: a sleeping output wakes up during it
/// instead of swallowing the sound's start.
const LEAD: f64 = 0.3;

/// What to play.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sound {
    /// Noise suppression: a rolled bell chord / one low knock.
    Denoise(bool),
    /// Voice changer: a glide up / down.
    Pitch(bool),
    /// Bad connection: a click and two notes up / down.
    Glitch(bool),
    /// The switch can't be flipped now: two flat, quiet notes.
    No,
}

impl Sound {
    fn index(self) -> usize {
        match self {
            Sound::Denoise(on) => on as usize,
            Sound::Pitch(on) => 2 + on as usize,
            Sound::Glitch(on) => 4 + on as usize,
            Sound::No => 6,
        }
    }
}

/// Plays it and returns at once (cuts one still sounding).
pub fn play(s: Sound) {
    static WAVS: [OnceLock<Vec<u8>>; 7] = [const { OnceLock::new() }; 7];
    let wav = WAVS[s.index()].get_or_init(|| wav(&render(s)));
    // The buffer is static, so it outlives the asynchronous playback.
    unsafe {
        let _ = PlaySoundW(PCWSTR(wav.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

fn samples() -> usize {
    (SR as f64 * LEN).round() as usize
}

fn env(t: f64, a: f64, tau: f64) -> f64 {
    if t < a {
        t / a
    } else {
        (-(t - a) / tau).exp()
    }
}

/// An FM bell note.
#[derive(Clone, Copy)]
struct Bell {
    ratio: f64,
    idx: f64,
    ti: f64,
    a: f64,
    tau: f64,
    oct: f64,
    oct_tau: f64,
    sub: f64,
    bend: f64,
    bt: f64,
    amp: f64,
}

const BELL: Bell = Bell { ratio: 1.0, idx: 0.0, ti: 0.03, a: 0.003, tau: 0.08, oct: 0.0, oct_tau: 0.03, sub: 0.0, bend: 0.0, bt: 0.012, amp: 1.0 };

fn bell(b: &mut [f64], t0: f64, f: f64, o: Bell) {
    let start = (t0 * SR as f64).floor() as usize;
    for (i, v) in b.iter_mut().enumerate().skip(start) {
        let t = i as f64 / SR as f64 - t0;
        if t < 0.0 {
            continue;
        }
        let ph = TAU * f * (t - o.bend * o.bt * (1.0 - (-t / o.bt).exp()));
        let mut s = (ph + o.idx * (-t / o.ti).exp() * (o.ratio * ph).sin()).sin();
        s += o.oct * (-t / o.oct_tau).exp() * (2.0 * ph).sin();
        s += o.sub * (ph / 2.0).sin();
        *v += o.amp * env(t, o.a, o.tau) * s;
    }
}

/// A tone sliding from `f0` to `f1` over `len` s, then holding.
fn glide(b: &mut [f64], f0: f64, f1: f64, len: f64, tau: f64, oct: f64, idx: f64) {
    let (a, lr) = (0.01, (f1 / f0).ln());
    for (i, v) in b.iter_mut().enumerate() {
        let t = i as f64 / SR as f64;
        let ph = if t < len {
            TAU * f0 * len / lr * ((lr * t / len).exp() - 1.0)
        } else {
            TAU * (f0 * len / lr * (f1 / f0 - 1.0) + f1 * (t - len))
        };
        let s = (ph + idx * ph.sin()).sin() + oct * (2.0 * ph).sin();
        *v += env(t, a, tau) * s;
    }
}

/// A switch's click: 8 ms of high-passed noise, always the same.
fn click(b: &mut [f64]) {
    let (mut x, mut pv) = (12345u32, 0.0);
    let end = b.len().min((0.008 * SR as f64).floor() as usize);
    for (i, v) in b.iter_mut().enumerate().take(end) {
        let t = i as f64 / SR as f64;
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        let n = x as f64 / 4294967296.0 * 2.0 - 1.0;
        let h = n - pv;
        pv = n;
        *v += 0.6 * h * (-t / 0.0015).exp();
    }
}

fn voice(s: Sound, b: &mut [f64]) {
    match s {
        Sound::Denoise(true) => {
            for (k, f) in [1046.5, 1318.5, 1568.0].into_iter().enumerate() {
                bell(b, k as f64 * 0.02, f, Bell { ratio: 3.5, idx: 0.35, ti: 0.08, tau: 0.2, oct: 0.15, amp: 0.6, ..BELL });
            }
        }
        Sound::Denoise(false) => bell(b, 0.0, 392.0, Bell { idx: 2.2, ti: 0.012, a: 0.002, tau: 0.07, sub: 0.35, ..BELL }),
        Sound::Pitch(true) => glide(b, 520.0, 900.0, 0.14, 0.14, 0.3, 0.4),
        Sound::Pitch(false) => glide(b, 900.0, 480.0, 0.16, 0.12, 0.08, 0.15),
        Sound::Glitch(on) => {
            click(b);
            let (f, oct) = if on { ([880.0, 1318.5], 0.2) } else { ([659.3, 440.0], 0.1) };
            bell(b, 0.008, f[0], Bell { idx: 0.9, tau: 0.06, oct, ..BELL });
            bell(b, 0.058, f[1], Bell { idx: 0.9, tau: 0.09, oct, ..BELL });
        }
        Sound::No => {
            for t0 in [0.0, 0.11] {
                bell(b, t0, 330.0, Bell { idx: 0.6, tau: 0.05, sub: 0.2, ..BELL });
            }
        }
    }
}

/// The sound with its short tail (two feedback combs), faded out at the
/// end and brought to the common loudness.
fn render(s: Sound) -> Vec<f64> {
    let n = samples();
    let mut b = vec![0.0; n];
    voice(s, &mut b);
    let delays = [(0.0297 * SR as f64).round() as usize, (0.0371 * SR as f64).round() as usize];
    let mut combs = [vec![0.0; n], vec![0.0; n]];
    let mut o = vec![0.0; n];
    for i in 0..n {
        let mut w = 0.0;
        for (c, &d) in combs.iter_mut().zip(&delays) {
            c[i] = if i >= d { b[i - d] + 0.5 * c[i - d] } else { 0.0 };
            w += c[i];
        }
        o[i] = b[i] + 0.14 * w;
    }
    let fade = (0.025 * SR as f64).round() as usize;
    for i in 0..fade {
        o[n - 1 - i] *= i as f64 / fade as f64;
    }
    let peak = o.iter().fold(0.0f64, |p, v| p.max(v.abs()));
    let g = if peak > 0.0 { GAIN / peak } else { 0.0 };
    o.iter_mut().for_each(|v| *v *= g);
    o
}

fn lead() -> usize {
    (SR as f64 * LEAD).round() as usize
}

/// 16-bit mono PCM in a WAV file, after `LEAD` of silence.
fn wav(x: &[f64]) -> Vec<u8> {
    let data = ((lead() + x.len()) * 2) as u32;
    let mut w = Vec::with_capacity(44 + data as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&SR.to_le_bytes());
    w.extend_from_slice(&(SR * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data.to_le_bytes());
    w.resize(w.len() + lead() * 2, 0);
    for v in x {
        w.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Sound; 7] = [Sound::Denoise(true), Sound::Denoise(false), Sound::Pitch(true), Sound::Pitch(false), Sound::Glitch(true), Sound::Glitch(false), Sound::No];

    #[test]
    fn short_and_loud_enough() {
        for s in ALL {
            let x = render(s);
            assert_eq!(x.len(), samples());
            let peak = x.iter().fold(0.0f64, |p, v| p.max(v.abs()));
            assert!((peak - GAIN).abs() < 1e-9, "{s:?}: peak {peak}");
            assert!(x[x.len() - 1].abs() < 1e-9, "{s:?} ends with a click");
            assert_eq!(wav(&x).len(), 44 + 2 * (lead() + x.len()));
        }
    }

    #[test]
    fn every_sound_differs() {
        let r: Vec<Vec<f64>> = ALL.iter().map(|s| render(*s)).collect();
        for i in 0..r.len() {
            for j in i + 1..r.len() {
                let d: f64 = r[i].iter().zip(&r[j]).map(|(a, b)| (a - b).abs()).sum();
                assert!(d > 1.0, "{:?} = {:?}", ALL[i], ALL[j]);
            }
        }
    }

    #[test]
    fn indices_are_distinct() {
        let mut v: Vec<usize> = ALL.iter().map(|s| s.index()).collect();
        v.sort();
        v.dedup();
        assert_eq!(v.len(), ALL.len());
    }
}
