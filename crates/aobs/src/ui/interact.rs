//! Immediate-mode hit testing with per-item hover/press springs.
//! Each frame the painter records hit rects; mouse events are matched against
//! the rects of the last painted frame.

use std::collections::HashMap;
use std::hash::Hash;

use super::anim::Anim;
use super::gfx::R;

pub struct Interact<H: Copy + Eq + Hash> {
    pub mouse: Option<(f32, f32)>,
    pub hover: Option<H>,
    pub press: Option<H>,
    hits: Vec<(R, H)>,
    next: Vec<(R, H)>,
    anims: HashMap<H, (Anim, Anim)>,
}

impl<H: Copy + Eq + Hash> Default for Interact<H> {
    fn default() -> Self {
        Self { mouse: None, hover: None, press: None, hits: Vec::new(), next: Vec::new(), anims: HashMap::new() }
    }
}

impl<H: Copy + Eq + Hash> Interact<H> {
    /// Record a hit area while painting.
    pub fn hit(&mut self, r: R, h: H) {
        self.next.push((r, h));
    }

    /// Call after painting: the recorded rects become current.
    pub fn end_frame(&mut self) {
        std::mem::swap(&mut self.hits, &mut self.next);
        self.next.clear();
        self.hover = self.mouse.and_then(|p| self.at(p));
    }

    pub fn at(&self, p: (f32, f32)) -> Option<H> {
        self.hits.iter().rev().find(|(r, _)| r.contains(p)).map(|(_, h)| *h)
    }

    pub fn on_move(&mut self, x: f32, y: f32) {
        self.mouse = Some((x, y));
        self.hover = self.at((x, y));
    }

    pub fn on_leave(&mut self) {
        self.mouse = None;
        self.hover = None;
    }

    pub fn on_down(&mut self, x: f32, y: f32) -> Option<H> {
        self.on_move(x, y);
        self.press = self.hover;
        if let Some(h) = self.press {
            self.entry(h).1.set(1.0);
        }
        self.press
    }

    /// Mouse released: returns the item when it was a click on it.
    pub fn on_up(&mut self, x: f32, y: f32) -> Option<H> {
        self.on_move(x, y);
        let p = self.press.take();
        if let Some(h) = p {
            // Release with a little spring-back pop.
            let e = self.entry(h);
            e.1.set(0.0);
        }
        p.filter(|h| Some(*h) == self.hover)
    }

    fn entry(&mut self, h: H) -> &mut (Anim, Anim) {
        self.anims.entry(h).or_insert_with(|| (Anim::new(0.0, 0.22, 1.0), Anim::new(0.0, 0.32, 0.62)))
    }

    pub fn hover_v(&self, h: H) -> f32 {
        self.anims.get(&h).map_or(0.0, |a| a.0.c01())
    }

    pub fn press_v(&self, h: H) -> f32 {
        self.anims.get(&h).map_or(0.0, |a| a.1.v)
    }

    pub fn is_pressed(&self, h: H) -> bool {
        self.press == Some(h)
    }

    /// Advance springs; returns true while anything moves.
    pub fn step(&mut self, dt: f32) -> bool {
        if let Some(h) = self.hover {
            self.entry(h);
        }
        let (hover, press) = (self.hover, self.press);
        let mut moving = false;
        for (h, (hv, pr)) in self.anims.iter_mut() {
            hv.set_bool(hover == Some(*h));
            if press == Some(*h) {
                pr.set_bool(hover == Some(*h));
            }
            moving |= hv.step(dt);
            moving |= pr.step(dt);
        }
        moving
    }
}
