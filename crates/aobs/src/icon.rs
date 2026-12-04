//! Procedural tray icon: an eye drawn with signed distances, anti-aliased, in a
//! cool violet → pink gradient. `openness` 1 = open (everything visible),
//! 0 = closed (hidden): the upper lid sinks onto the lower one, forming a
//! sleeping arc with lashes.
//!
//! Also included by `build.rs` to bake the exe's .ico, so std only.
#![allow(dead_code)]

const VIOLET: [f32; 3] = [0.56, 0.49, 1.0]; // #8f7dff
const PINK: [f32; 3] = [0.95, 0.48, 0.82]; // #f27ad1
const PUPIL: [f32; 3] = [0.09, 0.075, 0.14];
const WHITE: [f32; 3] = [1.0, 1.0, 1.0];
const MUTED: [f32; 3] = [0.62, 0.61, 0.66];

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (pax, pay) = (p.0 - a.0, p.1 - a.1);
    let (bax, bay) = (b.0 - a.0, b.1 - a.1);
    let t = ((pax * bax + pay * bay) / (bax * bax + bay * bay)).clamp(0.0, 1.0);
    ((pax - bax * t).powi(2) + (pay - bay * t).powi(2)).sqrt()
}

fn over(c: &mut [f32; 3], a: &mut f32, src: [f32; 3], sa: f32) {
    for i in 0..3 {
        c[i] = src[i] * sa + c[i] * (1.0 - sa);
    }
    *a = sa + *a * (1.0 - sa);
}

/// `vivid` 1 = full colour, 0 = muted gray (protection switched off).
pub fn eye_rgba(size: u32, openness: f32, vivid: f32) -> Vec<u8> {
    let vivid = vivid.clamp(0.0, 1.0);
    let s = size as f32;
    let px = 2.6 / s; // one pixel in eye units
    let open = openness.clamp(0.0, 1.0);
    let w = 1.08;
    let k = 1.0 / (w * w);
    let lower = -0.42;
    let upper = lower + (0.62 - lower) * open;
    let half = (s * 0.08).max(1.25) * 0.5 * px;
    let closed = {
        let c = ((0.35 - open) / 0.35).clamp(0.0, 1.0);
        c * c * (3.0 - 2.0 * c)
    };
    let cov = |d: f32| (d / px + 0.5).clamp(0.0, 1.0);

    let mut out = vec![0u8; (size * size * 4) as usize];
    for j in 0..size {
        for i in 0..size {
            let x = (i as f32 + 0.5 - s * 0.5) * px;
            let y = -(j as f32 + 0.5 - s * 0.5) * px + 0.04;

            // Lids are the band between two almonds (parabola pairs meeting at
            // sharp corners): the outer one reaches a little past the eye
            // corners, the inner one stops short, so the outline tapers to a
            // point instead of ending in round caps.
            let almond = |cw: f32, up: f32, lo: f32| {
                let kk = 1.0 / (cw * cw);
                let base = 1.0 - x * x * kk;
                let (su, sl) = (-2.0 * up * x * kk, -2.0 * lo * x * kk);
                let du = (y - up * base) / (1.0 + su * su).sqrt();
                let dl = (lo * base - y) / (1.0 + sl * sl).sqrt();
                du.max(dl) // signed distance, negative inside
            };
            let d_out = almond(w + half * 1.2, upper + half, lower - half);
            let d_in = almond(w - half * 2.2, upper - half, lower + half);
            let d_in = if upper - lower > 2.0 * half { d_in } else { f32::MAX };
            let lid_a = cov(-d_out) * (1.0 - cov(-d_in));

            let clip = cov(half * 0.5 - d_in);
            let dc = (x * x + (y - 0.08).powi(2)).sqrt();
            let iris = cov(0.40 - dc) * clip;
            let pupil = cov(0.16 - dc) * clip;
            let glint = cov(0.07 - ((x - 0.13).powi(2) + (y - 0.21).powi(2)).sqrt()) * clip;

            let mut lash: f32 = 0.0;
            if closed > 0.0 {
                for lx in [-0.58f32, 0.0, 0.58] {
                    let ly = lower * (1.0 - lx * lx * k) - half;
                    let (dx, dy) = (lx * 0.55, -1.0f32);
                    let n = (dx * dx + dy * dy).sqrt();
                    let b = (lx + dx / n * 0.32, ly + dy / n * 0.32);
                    lash = lash.max(cov(half * 0.85 - seg_dist((x, y), (lx, ly), b)));
                }
                lash *= closed;
            }

            let g = ((x - y * 0.35) / 2.4 + 0.5).clamp(0.0, 1.0);
            let col = lerp3(MUTED, lerp3(VIOLET, PINK, g), vivid);
            let mut c = [0.0f32; 3];
            let mut a = 0.0f32;
            over(&mut c, &mut a, lerp3(col, WHITE, 0.12), iris * 0.95);
            over(&mut c, &mut a, PUPIL, pupil);
            over(&mut c, &mut a, WHITE, glint * 0.9);
            over(&mut c, &mut a, col, lid_a.max(lash));

            let o = ((j * size + i) * 4) as usize;
            if a > 0.0 {
                for ch in 0..3 {
                    out[o + ch] = ((c[ch] / a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                }
                out[o + 3] = (a * 255.0 + 0.5) as u8;
            }
        }
    }
    out
}

/// App icon (exe, desktop shortcut, taskbar): the open eye on a dark
/// iOS-style squircle tile. Straight RGBA, `size`×`size`.
pub fn app_rgba(size: u32) -> Vec<u8> {
    const TOP: [f32; 3] = [0.20, 0.17, 0.30]; // #332b4d
    const BOTTOM: [f32; 3] = [0.07, 0.06, 0.11]; // #120f1c
    const GLOW: [f32; 3] = [0.45, 0.36, 0.85];
    let s = size as f32;
    let margin = if size <= 20 { 0.0 } else { s * 0.03 };
    let r = s * 0.5 - margin;
    let n = 5.0f32; // superellipse exponent: squircle
    let mut out = vec![0u8; (size * size * 4) as usize];
    for j in 0..size {
        for i in 0..size {
            let x = (i as f32 + 0.5 - s * 0.5) / r;
            let y = (j as f32 + 0.5 - s * 0.5) / r;
            let f = (x.abs().powf(n) + y.abs().powf(n)).powf(1.0 / n) - 1.0;
            let a = (0.5 - f * r).clamp(0.0, 1.0);
            if a <= 0.0 {
                continue;
            }
            let t = ((y + 1.0) * 0.5).clamp(0.0, 1.0);
            let mut c = lerp3(TOP, BOTTOM, t);
            let g = (1.0 - (x * x + (y + 0.1).powi(2)).sqrt() / 0.9).clamp(0.0, 1.0);
            c = lerp3(c, GLOW, g * g * 0.35);
            // Faint rim light along the top edge.
            let rim = (1.0 - (-f * r) / (s * 0.03).max(1.0)).clamp(0.0, 1.0) * (1.0 - t) * 0.25;
            c = lerp3(c, WHITE, rim);
            let o = ((j * size + i) * 4) as usize;
            for ch in 0..3 {
                out[o + ch] = (c[ch].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
            out[o + 3] = (a * 255.0 + 0.5) as u8;
        }
    }
    // Eye on top, centred.
    let e = ((s * 0.78).round() as u32).max(8);
    let eye = eye_rgba(e, 1.0, 1.0);
    let off = (size - e) / 2;
    for j in 0..e {
        for i in 0..e {
            let si = ((j * e + i) * 4) as usize;
            let sa = eye[si + 3] as f32 / 255.0;
            if sa <= 0.0 {
                continue;
            }
            let o = (((j + off) * size + i + off) * 4) as usize;
            let da = out[o + 3] as f32 / 255.0;
            let oa = sa + da * (1.0 - sa);
            for ch in 0..3 {
                let v = (eye[si + ch] as f32 * sa + out[o + ch] as f32 * da * (1.0 - sa)) / oa;
                out[o + ch] = (v + 0.5) as u8;
            }
            out[o + 3] = (oa * 255.0 + 0.5) as u8;
        }
    }
    out
}

/// A Windows .ico holding 32-bit BMP images of `app_rgba` at the usual sizes.
pub fn app_ico() -> Vec<u8> {
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 96, 128, 256];
    let images: Vec<Vec<u8>> = sizes.iter().map(|&sz| bmp_entry(&app_rgba(sz), sz)).collect();
    let mut ico = Vec::new();
    ico.extend_from_slice(&[0, 0, 1, 0]);
    ico.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&sz, img) in sizes.iter().zip(&images) {
        let b = if sz >= 256 { 0 } else { sz as u8 };
        ico.extend_from_slice(&[b, b, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&(img.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in images {
        ico.extend_from_slice(&img);
    }
    ico
}

fn bmp_entry(rgba: &[u8], size: u32) -> Vec<u8> {
    let mask_row = (size + 31) / 32 * 4;
    let mut v = Vec::new();
    for x in [40u32, size, size * 2] {
        v.extend_from_slice(&x.to_le_bytes());
    }
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&32u16.to_le_bytes());
    for _ in 0..6 {
        v.extend_from_slice(&0u32.to_le_bytes());
    }
    for j in (0..size).rev() {
        for i in 0..size {
            let o = ((j * size + i) * 4) as usize;
            v.extend_from_slice(&[rgba[o + 2], rgba[o + 1], rgba[o], rgba[o + 3]]);
        }
    }
    for j in (0..size).rev() {
        let mut row = vec![0u8; mask_row as usize];
        for i in 0..size {
            if rgba[((j * size + i) * 4 + 3) as usize] == 0 {
                row[(i / 8) as usize] |= 0x80 >> (i % 8);
            }
        }
        v.extend_from_slice(&row);
    }
    v
}
