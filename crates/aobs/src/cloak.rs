//! A cloak hides one target window from screen capture without touching the
//! target process. Two click-through windows of ours sit directly above it:
//!
//!   mirror  — live DWM thumbnail of the target, EXCLUDED from capture.
//!             The user looks at this and sees the app exactly as usual.
//!   veil    — the animated spoiler. Capture sees through the excluded
//!             mirror and finds the veil instead of the app.
//!   target  — the real app window, receives all clicks through both.
//!
//! The two windows + swapchain form a `Shell`. Shells are pooled and kept
//! warm, so covering a brand-new window (a notification popping up) is just
//! "register thumbnail, resize, position, show" — a few milliseconds.

use aobs_spoiler::{uniforms, FrameParams, Palette, Spring};
use windows::core::w;

use crate::config;
use crate::gpu::{Gpu, VeilSurface};

/// Performance mode's veil: opaque black, fading only as a whole (reveal).
fn solid(reveal: f32) -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0 - reveal.clamp(0.0, 1.0)]
}
use crate::overlay;
use crate::shape::{self, Shaper};
use crate::win::{self, Hwnd, Rect, Thumbnail};

pub const REVEAL_OMEGA: f32 = 4.0;

/// How long to follow a just-restored window frame by frame.
const FOLLOW_AFTER_SHOW: std::time::Duration = std::time::Duration::from_millis(400);

pub struct Shell {
    surface: Option<VeilSurface>,
    pub veil: Hwnd,
    pub mirror: Hwnd,
}

/// Pool shells keep an opaque mist frame of this size ready, so a new cover
/// can appear before its first properly sized frame is drawn.
const WARM_SIZE: u32 = 320;

impl Shell {
    pub fn new(gpu: &Gpu, exclude_mirror: bool, palette: Palette) -> Option<Self> {
        let veil = overlay::create(w!("aobs veil"))?;
        let Some(mirror) = overlay::create(w!("aobs mirror")) else {
            overlay::destroy(veil);
            return None;
        };
        let mut shell = Shell { surface: None, veil, mirror };
        if exclude_mirror && !win::exclude_from_capture(mirror) {
            eprintln!("aobs: SetWindowDisplayAffinity failed — needs Windows 10 2004 or newer");
            return None;
        }
        let mut surface = VeilSurface::new(gpu, veil, WARM_SIZE, WARM_SIZE)?;
        if config::perf() {
            surface.render_solid(gpu, solid(0.0));
            shell.surface = Some(surface);
            return Some(shell);
        }
        let s = WARM_SIZE as f32;
        let u = uniforms(
            &FrameParams {
                size: [s, s],
                time: 0.0,
                scale: 1.0,
                reveal: 0.0,
                origin: [s * 0.5, s * 0.5],
                demo_content: false,
                palette,
            },
            true,
        );
        surface.render(gpu, &u, (0, 0));
        shell.surface = Some(surface);
        Some(shell)
    }

    fn surface(&mut self) -> &mut VeilSurface {
        self.surface.as_mut().expect("shell surface")
    }

    fn hide(&self) {
        win::hide_all(&[self.mirror, self.veil]);
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.surface = None; // swapchain before its window
        overlay::destroy(self.mirror);
        overlay::destroy(self.veil);
    }
}

/// Popups only: a second capture-excluded mirror, between the popup's mirror
/// and its veil, showing the window *under* the popup (for a context menu:
/// the chat). Through the popup's transparent and translucent parts — margins,
/// shadow, a reactions bar fading in — the user then sees what is really
/// beneath instead of the veil. Capture skips both mirrors and still finds
/// the veil, seamless with the veil of the window underneath.
struct Under {
    // Declared first: unregistered before its window goes.
    thumb: Option<Thumbnail>,
    hwnd: Hwnd,
    src: Hwnd,
}

thread_local! {
    /// The last popup's under-mirror, hidden, its thumbnail still registered.
    /// Menus open again and again over the same chat window; a fresh
    /// thumbnail can come up empty for its first frame(s), and through the
    /// popup's transparent margins the user then saw the veil — a rectangle
    /// of mist around the menu. A kept one already has its picture.
    static SPARE_UNDER: std::cell::RefCell<Option<Under>> = const { std::cell::RefCell::new(None) };
}

/// Drop the kept under-mirror (going to sleep).
pub fn clear_spare_under() {
    SPARE_UNDER.with(|s| s.borrow_mut().take());
}

/// Keep `u` (hidden) for the next popup.
fn keep_spare_under(u: Under) {
    if win::is_window(u.src) && u.thumb.is_some() {
        SPARE_UNDER.with(|s| *s.borrow_mut() = Some(u));
    }
}

/// Get an under-mirror of `src` ready before any popup opens over it, so
/// even the first menu has one with its picture already in place.
pub fn prewarm_under(src: Hwnd) {
    if SPARE_UNDER.with(|s| s.borrow().is_some()) {
        return;
    }
    if let Some(u) = Under::with_src(src) {
        keep_spare_under(u);
    }
}

impl Under {
    fn new(target: Hwnd, bounds: Rect) -> Option<Self> {
        let src = window_under(target, bounds)?;
        let spare = SPARE_UNDER.with(|s| {
            let mut s = s.borrow_mut();
            if s.as_ref().is_some_and(|u| u.src == src) {
                s.take()
            } else {
                None
            }
        });
        let u = match spare {
            Some(u) => u,
            None => Self::with_src(src)?,
        };
        u.update(bounds);
        Some(u)
    }

    /// A hidden under-mirror with its thumbnail of `src` registered.
    fn with_src(src: Hwnd) -> Option<Self> {
        let hwnd = overlay::create(w!("aobs under"))?;
        // AOBS_SHOW_MIRROR=1 (checking what the user sees): keep it capturable.
        if std::env::var_os("AOBS_SHOW_MIRROR").is_none() && !win::exclude_from_capture(hwnd) {
            overlay::destroy(hwnd);
            return None;
        }
        Some(Under { thumb: Thumbnail::register(hwnd, src), hwnd, src })
    }

    /// Show the part of `src` that lies under `b` (popup rect, screen px).
    fn update(&self, b: Rect) {
        let (Some(t), Some(r)) = (&self.thumb, win::window_rect(self.src)) else { return };
        let (l, tp) = (b.x.max(r.x), b.y.max(r.y));
        let (rt, bt) = ((b.x + b.w).min(r.x + r.w), (b.y + b.h).min(r.y + r.h));
        t.update_rects((l - r.x, tp - r.y, rt - r.x, bt - r.y), (l - b.x, tp - b.y, rt - b.x, bt - b.y));
    }
}

impl Drop for Under {
    fn drop(&mut self) {
        self.thumb = None;
        overlay::destroy(self.hwnd);
    }
}

/// The real window right below `target` in z-order that is under the middle
/// of `b` — what the user would see through the popup without aobs.
fn window_under(target: Hwnd, b: Rect) -> Option<Hwnd> {
    let me = std::process::id();
    let (cx, cy) = (b.x + b.w / 2, b.y + b.h / 2);
    let mut next = win::window_below(target);
    for _ in 0..512 {
        let h = next?;
        if win::window_pid(h) != me && win::is_coverable(h) {
            if let Some(r) = win::window_rect(h) {
                if cx >= r.x && cx < r.x + r.w && cy >= r.y && cy < r.y + r.h {
                    return Some(h);
                }
            }
        }
        next = win::window_below(h);
    }
    None
}

pub struct Cloak {
    // Declared first so it is unregistered before the shell can be reused.
    thumb: Option<Thumbnail>,
    shell: Shell,
    pub target: Hwnd,
    pub pid: u32,
    bounds: Rect,
    src_offset: (i32, i32),
    scale: f32,
    pub reveal: Spring,
    /// Fading out; dropped once fully revealed.
    pub dying: bool,
    shown: bool,
    target_hidden: bool,
    /// When the overlays first appeared (for latency tracing).
    pub shown_at: Option<std::time::Instant>,
    /// Just shown again (restored): follow the target every frame until this
    /// moment — it grows from its taskbar size to full size with no event
    /// for ~60 ms.
    follow_until: Option<std::time::Instant>,
    /// Hidden because minimized: `watch` looks for the restore every pass.
    minimized: bool,
    /// The UI's notch for this window (owned by `ui::Ui`); kept directly
    /// above the mirror:  notch → mirror → veil → target.
    pub notch: Option<Hwnd>,
    /// Translucent popups: veil clipped to the visible shape.
    shaper: Option<Shaper>,
    /// Translucent popups: what lies beneath, for the user's eyes only.
    /// Stack: notch → mirror → under → veil → target.
    under: Option<Under>,
}

impl Cloak {
    /// Put a warm shell over `target` and show it already covered.
    pub fn attach(
        shell: Shell,
        gpu: &Gpu,
        target: Hwnd,
        reveal: Spring,
        time: f32,
        palette: Palette,
    ) -> Option<Self> {
        let t0 = std::time::Instant::now();
        let lap = |what: &str| {
            if std::env::var_os("AOBS_TRACE").is_some() {
                crate::trace(&format!("    {what}: {:.2} ms", t0.elapsed().as_secs_f64() * 1000.0));
            }
        };
        let bounds = win::visible_bounds(target)?;
        let wr = win::window_rect(target)?;
        lap("bounds");
        let src_offset = (bounds.x - wr.x, bounds.y - wr.y);
        let thumb = Thumbnail::register(shell.mirror, target)?;
        thumb.update(src_offset, (bounds.w, bounds.h));
        lap("thumbnail");
        let veil = shell.veil;
        let mut c = Cloak {
            thumb: Some(thumb),
            shell,
            target,
            pid: win::window_pid(target),
            bounds,
            src_offset,
            scale: win::dpi_scale(target),
            reveal,
            dying: false,
            shown: false,
            target_hidden: false,
            shown_at: None,
            follow_until: None,
            minimized: false,
            notch: None,
            // Only when the veil and the window coincide (no DWM frame), so
            // window-space shapes are veil-space shapes.
            shaper: (src_offset == (0, 0) && (bounds.w, bounds.h) == (wr.w, wr.h) && shape::wants_shape(target))
                .then(|| Shaper::new(target, veil, (bounds.w, bounds.h))),
            under: None,
        };
        if c.shaper.is_some() {
            c.under = Under::new(target, bounds);
        } else if !win::is_auxiliary(target) {
            // A main window: its menus will want an under-mirror of it.
            prewarm_under(target);
        }
        // Appear immediately with the warm (stretched) mist frame — speed
        // matters more than sharpness for this one frame — then draw properly.
        // A fresh shell has never been shown, so it may still be empty only
        // if its warm render failed; render() below covers that case too.
        if c.reveal.value == 0.0 {
            c.show(false);
        }
        lap("shown");
        c.shell.surface().resize(gpu, bounds.w as u32, bounds.h as u32);
        lap("resized");
        c.render(gpu, time, palette, false);
        lap("rendered");
        Some(c)
    }

    /// Give the shell back (hidden, thumbnail released) for reuse.
    pub fn detach(mut self) -> Shell {
        // Hide first: an emptied mirror (thumbnail gone) would show the veil.
        self.hide_all();
        self.thumb = None;
        self.notch = None;
        if let Some(u) = self.under.take() {
            keep_spare_under(u);
        }
        if self.shaper.take().is_some() {
            shape::clear_region(self.shell.veil);
        }
        if win::is_topmost(self.shell.mirror) {
            win::set_topmost(self.shell.mirror, false);
            win::set_topmost(self.shell.veil, false);
        }
        self.shell
    }

    /// Per-window "show it on the stream": blow the veil away but keep the
    /// cloak alive (capture then sees the real window through the transparent
    /// veil); `false` gathers the mist back.
    #[allow(dead_code)] // wired up by the UI (notch eye button)
    pub fn set_user_revealed(&mut self, revealed: bool) {
        self.dying = false;
        if revealed {
            self.reveal.set_target(1.0, 1.3);
        } else {
            self.reveal.set_target(0.0, 0.5);
        }
    }

    /// Target's visible bounds (physical px) and DPI scale.
    pub fn bounds(&self) -> (Rect, f32) {
        (self.bounds, self.scale)
    }

    /// The target is minimized and our overlays are down.
    pub fn is_minimized(&self) -> bool {
        self.minimized
    }

    /// Overlays are up over an on-screen target.
    pub fn is_shown(&self) -> bool {
        self.shown && !self.target_hidden
    }

    pub fn veil_hwnd(&self) -> Hwnd {
        self.shell.veil
    }

    pub fn mirror_hwnd(&self) -> Hwnd {
        self.shell.mirror
    }

    /// Follow the target's position/size. Returns false when it is gone.
    /// (Following the real window beats predicting from the cursor: the app
    /// itself trails the cursor, so prediction overshot — measured 8–13 px
    /// ahead vs. median 0 / p95 5 px behind when simply following.)
    pub fn sync(&mut self, gpu: &Gpu, hold_topmost: bool) -> bool {
        let ok = self.place(hold_topmost);
        self.fit_surface(gpu);
        ok
    }

    /// The veil's swapchain to the window size (a resize costs ~10–15 ms;
    /// until then the old frame is shown stretched — mist either way).
    fn fit_surface(&mut self, gpu: &Gpu) {
        let (w, h) = (self.bounds.w.max(1) as u32, self.bounds.h.max(1) as u32);
        let s = self.shell.surface();
        if (s.width, s.height) != (w, h) {
            s.resize(gpu, w, h);
        }
    }

    /// Follow the target's position/size with our windows (not the swapchain).
    fn place(&mut self, hold_topmost: bool) -> bool {
        if !win::is_window(self.target) {
            return false;
        }
        if win::is_iconic(self.target) {
            // Minimizing: don't shrink to the taskbar button — the restore
            // would then have to grow the swapchain back (~10–15 ms with the
            // window already fully up). Kept at full size, the cover is back
            // the moment the window is.
            return true;
        }
        let (Some(b), Some(wr)) = (win::visible_bounds(self.target), win::window_rect(self.target)) else {
            return true;
        };
        let src_offset = (b.x - wr.x, b.y - wr.y);
        if b != self.bounds || src_offset != self.src_offset {
            let resized = (b.w, b.h) != (self.bounds.w, self.bounds.h);
            if resized {
                if let Some(s) = self.shaper.as_mut() {
                    s.resized(self.shell.veil, (b.w, b.h));
                }
            }
            win::place_all(&[self.shell.veil, self.shell.mirror], b);
            if let Some(u) = &self.under {
                win::place_all(&[u.hwnd], b);
                u.update(b);
            }
            // Thumbnail rects are relative to the windows: a plain move
            // doesn't change them, so skip the extra compositor round-trip.
            if resized || src_offset != self.src_offset {
                if let Some(t) = &self.thumb {
                    t.update(src_offset, (b.w, b.h));
                }
            }
            self.bounds = b;
            self.src_offset = src_offset;
            self.scale = win::dpi_scale(self.target);
        }
        self.restack(hold_topmost);
        true
    }

    /// Keep the order  mirror → veil → target  with nothing in between.
    /// `hold_topmost`: the user just clicked the target from another app; keep
    /// our windows above everything until it has come to the front, so it
    /// can't flash through for a frame while being raised.
    pub fn restack(&self, hold_topmost: bool) {
        // Just restored: the app comes to the front on its own a moment
        // later — stay above it meanwhile, like the click-guard does.
        self.restack_shell(hold_topmost || self.following());
        self.restack_notch();
    }

    fn following(&self) -> bool {
        self.follow_until.is_some_and(|t| std::time::Instant::now() < t)
    }

    /// Call every loop pass. While the target is minimized: notice the very
    /// moment it isn't any more (no event comes for ~40–80 ms while the
    /// restored window is already fully up). Just after: follow its size.
    /// Returns whether to come back soon.
    pub fn watch(&mut self, gpu: &Gpu) -> bool {
        if self.minimized {
            if win::is_on_screen(self.target) {
                // It leaves the iconic state still taskbar-sized and jumps to
                // full size 2–4 ms later: wait for that (briefly), so the
                // cover comes up at the right size at once.
                let t0 = std::time::Instant::now();
                let r0 = win::window_rect(self.target);
                while t0.elapsed() < std::time::Duration::from_millis(12) && win::window_rect(self.target) == r0 {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                self.on_target_shown(gpu);
            }
            return true;
        }
        if self.following() {
            self.sync(gpu, false);
            return true;
        }
        self.follow_until = None;
        false
    }

    fn restack_notch(&self) {
        let (Some(n), m) = (self.notch, self.shell.mirror) else { return };
        let top = win::is_topmost(m);
        if win::is_topmost(n) != top {
            win::set_topmost(n, top);
        }
        if win::window_below(n) == Some(m) {
            return;
        }
        match win::window_above(m) {
            Some(a) if a != n && win::is_topmost(a) == top => win::place_below(n, a),
            _ => win::place_top(n, top),
        }
    }

    /// Our windows over the target, top to bottom: mirror, (under,) veil.
    fn chain(&self) -> ([Hwnd; 3], usize) {
        let (m, v) = (self.shell.mirror, self.shell.veil);
        match &self.under {
            Some(u) => ([m, u.hwnd, v], 3),
            None => ([m, v, 0], 2),
        }
    }

    /// Every z-order change below moves the whole chain in ONE transaction:
    /// moved one by one, the compositor could show a frame with the veil
    /// above its mirror — a flash of mist over the whole window (a maximized
    /// Telegram: the whole screen) right when a context menu opened.
    fn restack_shell(&self, hold_topmost: bool) {
        let (arr, n) = self.chain();
        let chain = &arr[..n];
        let (t, v) = (self.target, self.shell.veil);
        let target_top = win::is_topmost(t);
        let want_top = target_top || hold_topmost;
        let band_ok = chain.iter().all(|&w| win::is_topmost(w) == want_top);
        let chain_ok = chain.windows(2).all(|p| win::window_below(p[0]) == Some(p[1]));
        if hold_topmost {
            // The click-guard lifted us to the top of the topmost band.
            if !band_ok || !chain_ok {
                win::stack_chain(None, true, chain);
            }
            return;
        }
        if band_ok && chain_ok && win::window_below(v) == Some(t) {
            return;
        }
        let mut above = win::window_above(t);
        while let Some(a) = above {
            if chain.contains(&a) || Some(a) == self.notch {
                above = win::window_above(a);
            } else {
                break;
            }
        }
        let after = above.filter(|&a| win::is_topmost(a) == target_top);
        win::stack_chain(after, target_top, chain);
    }

    fn hide_all(&self) {
        let (arr, n) = self.chain();
        win::hide_all(&arr[..n]);
    }

    pub fn on_target_hidden(&mut self) {
        self.target_hidden = true;
        if self.shown {
            self.hide_all();
            self.shown = false;
        }
        // Telegram often hides a menu without destroying it (yet): hand the
        // under-mirror to the next popup now, not only when this one dies.
        if let Some(u) = self.under.take() {
            keep_spare_under(u);
        }
    }

    pub fn on_target_minimized(&mut self) {
        self.on_target_hidden();
        self.minimized = true;
    }

    pub fn on_target_shown(&mut self, gpu: &Gpu) {
        self.target_hidden = false;
        self.minimized = false;
        self.follow_until = Some(std::time::Instant::now() + FOLLOW_AFTER_SHOW);
        if self.shaper.is_some() && self.under.is_none() {
            if let Some(b) = win::visible_bounds(self.target) {
                self.under = Under::new(self.target, b);
            }
        }
        // The veil still holds its last frame at the last size (kept while
        // minimized), so it can appear instantly — in ONE batch. Following
        // a changed size/place comes after: each window-manager call there
        // waits for the compositor, and before showing they cost ~15 ms of
        // the restored window on stream.
        self.show(false);
        self.sync(gpu, false);
    }

    fn show(&mut self, hold_topmost: bool) {
        if !self.shown && !self.target_hidden {
            // Placed, stacked right above the target and shown at once —
            // never appearing above unrelated windows, and a popup's veil is
            // never seen through its margins before the under-mirror is up.
            // Click-guard's / restore's hold: straight to the top of the
            // topmost band (the app is about to come to the front).
            let hold = hold_topmost || self.following();
            let (arr, n) = self.chain();
            win::stack_show(self.target, &arr[..n], self.bounds, hold);
            self.restack_notch();
            self.shown = true;
            self.shown_at.get_or_insert_with(std::time::Instant::now);
        }
    }

    /// Something else (Win+M, a "hide all windows" tool…) minimized or hid our
    /// overlays while the target is still up: put them back right away.
    fn guard(&mut self, hold_topmost: bool) {
        if !self.shown || !win::is_on_screen(self.target) {
            return;
        }
        let (arr, n) = self.chain();
        if arr[..n].iter().any(|&w| !win::is_on_screen(w)) {
            win::stack_show(self.target, &arr[..n], self.bounds, hold_topmost || self.following());
        }
        self.restack(hold_topmost);
    }

    pub fn render(&mut self, gpu: &Gpu, time: f32, palette: Palette, hold_topmost: bool) {
        if self.target_hidden {
            return;
        }
        self.guard(hold_topmost);
        if let Some(s) = self.shaper.as_mut() {
            s.tick(self.shell.veil);
        }
        let surface = self.shell.surface();
        if config::perf() {
            if surface.render_solid(gpu, solid(self.reveal.value)) {
                self.show(hold_topmost);
            }
            return;
        }
        let (w, h) = (surface.width as f32, surface.height as f32);
        let u = uniforms(
            &FrameParams {
                size: [w, h],
                time,
                scale: self.scale,
                reveal: self.reveal.value,
                origin: [w * 0.5, h * 0.5],
                demo_content: false,
                palette,
            },
            true,
        );
        // Only once a frame is in place do the windows appear.
        if surface.render(gpu, &u, (self.bounds.x, self.bounds.y)) {
            self.show(hold_topmost);
        }
    }
}

/// A veil over a fixed screen rect of someone else's surface — a taskbar
/// preview card. Same trick as a cloak: the mirror (excluded from capture)
/// shows the user that part of `src` as it is, capture finds the veil.
/// Both sit at the top of the topmost band, above the popup.
pub struct Patch {
    // Declared first so it is unregistered before the shell can be reused.
    thumb: Option<Thumbnail>,
    shell: Shell,
    src: Hwnd,
    src_rect: Rect,
    pub rect: Rect,
    scale: f32,
}

impl Patch {
    pub fn attach(shell: Shell, gpu: &Gpu, src: Hwnd, src_rect: Rect, rect: Rect, time: f32, palette: Palette) -> Option<Self> {
        let thumb = Thumbnail::register(shell.mirror, src)?;
        let mut p = Patch { thumb: Some(thumb), shell, src, src_rect, rect, scale: win::dpi_scale(src) };
        p.update_thumb();
        // Warm mist first (instant), then a properly sized frame.
        win::place_all(&[p.shell.veil, p.shell.mirror], rect);
        p.raise();
        win::show_all(&[p.shell.mirror, p.shell.veil]);
        p.shell.surface().resize(gpu, rect.w as u32, rect.h as u32);
        p.render(gpu, time, palette);
        Some(p)
    }

    fn update_thumb(&self) {
        if let Some(t) = &self.thumb {
            t.update((self.rect.x - self.src_rect.x, self.rect.y - self.src_rect.y), (self.rect.w, self.rect.h));
        }
    }

    pub fn move_to(&mut self, gpu: &Gpu, src_rect: Rect, rect: Rect) {
        if rect == self.rect && src_rect == self.src_rect {
            return;
        }
        if (rect.w, rect.h) != (self.rect.w, self.rect.h) {
            self.shell.surface().resize(gpu, rect.w as u32, rect.h as u32);
        }
        win::place_all(&[self.shell.veil, self.shell.mirror], rect);
        self.rect = rect;
        self.src_rect = src_rect;
        self.update_thumb();
    }

    /// mirror → veil on top of everything topmost (the popup gets raised
    /// again whenever the pointer moves to another button).
    pub fn raise(&self) {
        let (v, m) = (self.shell.veil, self.shell.mirror);
        if win::window_below(m) == Some(v) && win::is_above(v, self.src) {
            return;
        }
        // One step (veil then mirror separately left the veil above its
        // mirror for a moment: a blur flash over the preview card).
        win::stack_chain(None, true, &[m, v]);
    }

    pub fn render(&mut self, gpu: &Gpu, time: f32, palette: Palette) {
        self.raise();
        let scale = self.scale;
        let surface = self.shell.surface();
        if config::perf() {
            surface.render_solid(gpu, solid(0.0));
            return;
        }
        let (w, h) = (surface.width as f32, surface.height as f32);
        let u = uniforms(
            &FrameParams {
                size: [w, h],
                time,
                scale,
                reveal: 0.0,
                origin: [w * 0.5, h * 0.5],
                demo_content: false,
                palette,
            },
            true,
        );
        surface.render(gpu, &u, (self.rect.x, self.rect.y));
    }

    pub fn mirror_hwnd(&self) -> Hwnd {
        self.shell.mirror
    }

    pub fn detach(mut self) -> Shell {
        self.thumb = None;
        self.shell.hide();
        win::set_topmost(self.shell.mirror, false);
        win::set_topmost(self.shell.veil, false);
        self.shell
    }
}
