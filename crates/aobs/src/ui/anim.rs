//! iOS-style springs, parametrised the way SwiftUI does it: `response` is the
//! period of the oscillation in seconds, `damping` 1.0 = no overshoot,
//! ~0.7-0.85 = the slight, lively bounce iOS uses everywhere.

use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug)]
pub struct Anim {
    pub v: f32,
    vel: f32,
    pub to: f32,
    k: f32,
    c: f32,
}

impl Anim {
    pub fn new(v: f32, response: f32, damping: f32) -> Self {
        let w = TAU / response;
        Self { v, vel: 0.0, to: v, k: w * w, c: 2.0 * damping * w }
    }

    pub fn set(&mut self, to: f32) {
        self.to = to;
    }

    pub fn set_bool(&mut self, on: bool) {
        self.to = if on { 1.0 } else { 0.0 };
    }

    /// Advance; returns true while still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if !self.moving() {
            return false;
        }
        // Performance mode: no motion, jump straight to the end.
        if crate::config::perf() {
            self.v = self.to;
            self.vel = 0.0;
            return true; // changed this frame: repaint once
        }
        // Semi-implicit Euler in small substeps: stable for any frame time.
        let n = (dt / (1.0 / 480.0)).ceil().clamp(1.0, 64.0) as usize;
        let h = dt / n as f32;
        for _ in 0..n {
            let a = -self.k * (self.v - self.to) - self.c * self.vel;
            self.vel += a * h;
            self.v += self.vel * h;
        }
        if (self.v - self.to).abs() < 5e-4 && self.vel.abs() < 5e-3 {
            self.v = self.to;
            self.vel = 0.0;
        }
        self.moving()
    }

    pub fn moving(&self) -> bool {
        self.v != self.to || self.vel != 0.0
    }

    /// Value clamped to 0..1 (for opacities after an overshoot).
    pub fn c01(&self) -> f32 {
        self.v.clamp(0.0, 1.0)
    }
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Smooth 0..1 ramp of `t` between `a` and `b`.
pub fn ramp(t: f32, a: f32, b: f32) -> f32 {
    let x = ((t - a) / (b - a)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}
