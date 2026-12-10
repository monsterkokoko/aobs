//! The "Микрофон" page: the effect inside the microphone (see `micfx`) —
//! noise suppression, the voice slider with its pictures, bad connection,
//! hearing yourself; putting the effect in and taking it out.

use super::*;
use crate::config::MicCfg;
use crate::i18n::tr;
use crate::micfx::Status as FxStatus;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MicHit {
    /// The row on the main page.
    Open,
    On,
    Install,
    Retry,
    Remove,
    /// A microphone of the list.
    Mic(u8),
    Denoise,
    DnMode(u8),
    Strength,
    Pitch,
    /// The voice card's title row (for the pin's hover).
    PitchRow,
    /// A voice picture: jump to it.
    Voice(u8),
    PitchMode(u8),
    PitchReset,
    Glitch,
    GlitchLevel,
    Listen,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drag {
    Strength,
    Pitch,
    Glitch,
}

/// Where the sliders were last painted (their tracks).
#[derive(Clone, Copy, Default)]
pub struct Layout {
    pub strength: R,
    pub pitch: R,
    pub glitch: R,
}

pub struct MicUi {
    pub on: Anim,
    pub dn: Anim,
    pub glitch: Anim,
    pub listen: Anim,
    pub dn_mode: Anim,
    pub pitch_mode: Anim,
    /// Shown semitones, −12..12.
    pub pitch: Anim,
    pub strength: Anim,
    pub glitch_v: Anim,
    pub drag: Option<Drag>,
    /// The value while a slider is held (the config is saved on release).
    pub draft: Option<MicCfg>,
    pub layout: Layout,
    pub meter: Anim,
}

/// Height of the pitch slider and its semitone marks.
const MARKS_H: f32 = 58.0;

fn sw(on: bool) -> Anim {
    Anim::new(if on { 1.0 } else { 0.0 }, 0.34, 0.8)
}

/// Semitones ↔ slider position: the six pictures stand evenly along it,
/// and between two neighbours it runs straight.
fn st_to_t(st: f32) -> f32 {
    let v = widgets::VOICES;
    let st = st.clamp(v[0].0, v[5].0);
    for k in 0..5 {
        let (a, b) = (v[k].0, v[k + 1].0);
        if st <= b {
            return (k as f32 + (st - a) / (b - a)) / 5.0;
        }
    }
    1.0
}
fn t_to_st(t: f32) -> f32 {
    let v = widgets::VOICES;
    let u = (t.clamp(0.0, 1.0) * 5.0).min(4.9999);
    let k = u.floor() as usize;
    let st = v[k].0 + (u - k as f32) * (v[k + 1].0 - v[k].0);
    // a little magnet on the pictures, and a clear zero
    for (v, _) in widgets::VOICES {
        if (st - v).abs() < 0.45 {
            return v;
        }
    }
    (st * 2.0).round() / 2.0
}

impl MicUi {
    pub fn new(state: &UiState) -> Self {
        let m = &state.mic;
        Self {
            on: sw(m.on),
            dn: sw(m.denoise),
            glitch: sw(m.glitch_on),
            listen: sw(state.listening),
            dn_mode: Anim::new(if m.denoise_fast { 1.0 } else { 0.0 }, 0.38, 0.78),
            pitch_mode: Anim::new(if m.pitch_fast { 1.0 } else { 0.0 }, 0.38, 0.78),
            pitch: Anim::new(m.pitch, 0.32, 0.82),
            strength: Anim::new(m.strength, 0.3, 0.9),
            glitch_v: Anim::new(m.glitch, 0.3, 0.9),
            drag: None,
            draft: None,
            layout: Layout::default(),
            meter: Anim::new(0.0, 0.12, 1.0),
        }
    }

    pub fn cfg(&self, state: &UiState) -> MicCfg {
        self.draft.clone().unwrap_or_else(|| state.mic.clone())
    }

    /// Follow the real state; returns whether anything moves.
    pub fn step(&mut self, dt: f32, state: &UiState, ix: &Interact<Hit>) -> bool {
        let m = self.cfg(state);
        let pressed = |h: MicHit| ix.is_pressed(Hit::Mic(h));
        if !pressed(MicHit::On) {
            self.on.set_bool(m.on);
        }
        if !pressed(MicHit::Denoise) {
            self.dn.set_bool(m.denoise);
        }
        if !pressed(MicHit::Glitch) {
            self.glitch.set_bool(m.glitch_on);
        }
        if !pressed(MicHit::Listen) {
            self.listen.set_bool(state.listening);
        }
        self.dn_mode.set(if m.denoise_fast { 1.0 } else { 0.0 });
        self.pitch_mode.set(if m.pitch_fast { 1.0 } else { 0.0 });
        if self.drag == Some(Drag::Pitch) {
            self.pitch = Anim::new(m.pitch, 0.32, 0.82);
        } else {
            self.pitch.set(m.pitch);
        }
        if self.drag == Some(Drag::Strength) {
            self.strength = Anim::new(m.strength, 0.3, 0.9);
        } else {
            self.strength.set(m.strength);
        }
        if self.drag == Some(Drag::Glitch) {
            self.glitch_v = Anim::new(m.glitch, 0.3, 0.9);
        } else {
            self.glitch_v.set(m.glitch);
        }
        self.meter.set(state.mic_view.level_out.clamp(0.0, 1.0).sqrt());
        let mut moving = false;
        for a in [&mut self.on, &mut self.dn, &mut self.glitch, &mut self.listen, &mut self.dn_mode, &mut self.pitch_mode, &mut self.pitch, &mut self.strength, &mut self.glitch_v, &mut self.meter] {
            moving |= a.step(dt);
        }
        moving
    }

    /// A slider was grabbed at x.
    pub fn start_drag(&mut self, h: MicHit, x: f32, state: &UiState) -> Option<UiAction> {
        let d = match h {
            MicHit::Strength => Drag::Strength,
            MicHit::Pitch => Drag::Pitch,
            MicHit::GlitchLevel => Drag::Glitch,
            _ => return None,
        };
        if !state.mic_view.slot.ours {
            return None;
        }
        self.drag = Some(d);
        self.draft = Some(state.mic.clone());
        self.drag_to(x)
    }

    pub fn drag_to(&mut self, x: f32) -> Option<UiAction> {
        let d = self.drag?;
        let mut m = self.draft.clone()?;
        match d {
            Drag::Strength => m.strength = (widgets::slider_at(self.layout.strength, x) * 20.0).round() / 20.0,
            Drag::Glitch => {
                m.glitch = (widgets::slider_at(self.layout.glitch, x) * 20.0).round() / 20.0;
                m.glitch_on = m.glitch > 0.0;
            }
            Drag::Pitch => {
                m.pitch = t_to_st(widgets::slider_at(self.layout.pitch, x));
                if m.pitch.abs() > 0.05 {
                    m.pitch_last = m.pitch;
                }
            }
        }
        if m.denoise || m.pitch.abs() > 0.05 || m.glitch_on {
            m.on = true;
        }
        if Some(&m) == self.draft.as_ref() {
            return None;
        }
        self.draft = Some(m.clone());
        Some(UiAction::SetMic { cfg: m, save: false })
    }

    pub fn end_drag(&mut self) -> Option<UiAction> {
        self.drag.take()?;
        let m = self.draft.take()?;
        Some(UiAction::SetMic { cfg: m, save: true })
    }

    pub fn on_click(&mut self, h: MicHit, state: &UiState) -> Vec<UiAction> {
        let mut m = state.mic.clone();
        let v = &state.mic_view;
        let installed = v.slot.ours;
        let chosen = chosen_mic(state);
        let set = |m: MicCfg| vec![UiAction::SetMic { cfg: m, save: true }];
        match h {
            MicHit::Install if !crate::micfx::busy() && !chosen.is_empty() => vec![UiAction::MicInstall(chosen)],
            MicHit::Remove if installed && !crate::micfx::busy() => vec![UiAction::MicRemove],
            MicHit::Retry => vec![UiAction::MicRetry],
            MicHit::Mic(i) => match v.mics.get(i as usize) {
                Some((id, name, _)) if *id != m.device => {
                    m.device = id.clone();
                    m.device_name = name.clone();
                    set(m)
                }
                _ => vec![],
            },
            MicHit::Listen => vec![UiAction::MicListen(!state.listening)],
            _ if !installed => vec![],
            MicHit::On => {
                m.on = !m.on;
                self.on.set_bool(m.on);
                let mut a = set(m.clone());
                if m.on && v.status == FxStatus::Fallback {
                    a.push(UiAction::MicRetry);
                }
                a
            }
            MicHit::Denoise => {
                m.denoise = !m.denoise;
                if m.denoise {
                    m.on = true;
                }
                self.dn.set_bool(m.denoise);
                set(m)
            }
            MicHit::DnMode(i) => {
                m.denoise_fast = i == 1;
                set(m)
            }
            MicHit::PitchMode(i) => {
                m.pitch_fast = i == 1;
                set(m)
            }
            MicHit::Voice(i) => {
                let st = widgets::VOICES[i as usize % 6].0;
                m.pitch = st;
                if st.abs() > 0.05 {
                    m.pitch_last = st;
                    m.on = true;
                }
                set(m)
            }
            MicHit::PitchReset => {
                m.pitch = 0.0;
                set(m)
            }
            MicHit::Glitch => {
                m.glitch_on = !m.glitch_on;
                if m.glitch_on {
                    m.on = true;
                    if m.glitch <= 0.0 {
                        m.glitch = 0.35;
                    }
                }
                self.glitch.set_bool(m.glitch_on);
                set(m)
            }
            _ => vec![],
        }
    }
}

/// The mic the page is about: the chosen one, or Windows' default.
pub fn chosen_mic(state: &UiState) -> String {
    if !state.mic.device.is_empty() {
        return state.mic.device.clone();
    }
    state.mic_view.mics.iter().find(|m| m.2).map(|m| m.0.clone()).unwrap_or_default()
}

fn status_line(state: &UiState) -> (String, bool) {
    let v = &state.mic_view;
    if !v.error.is_empty() && matches!(v.status, FxStatus::Absent | FxStatus::Outdated | FxStatus::Unsupported) {
        return (tr(&v.error).to_string(), true);
    }
    match v.status {
        FxStatus::Checking => (tr("Проверяю…").into(), false),
        FxStatus::Absent => match &v.slot.other {
            Some(o) => (tf!("Сейчас в микрофоне {}", o), false),
            None => (tr("Встроится в микрофон, нужен админ").into(), false),
        },
        FxStatus::Installing => (tr("Ставлю — подтверди в окне Windows").into(), false),
        FxStatus::Removing => (tr("Убираю…").into(), false),
        FxStatus::Outdated => (tr("Есть новая версия эффекта").into(), false),
        FxStatus::Unsupported => (tr("Этот микрофон пока не поддерживается").into(), true),
        FxStatus::Idle if !state.mic.on => (tr("Выключено — голос как есть").into(), false),
        FxStatus::Idle => (tr("Готово, ждёт звонка").into(), false),
        FxStatus::Running if !state.mic.on => (tr("Выключено — голос как есть").into(), false),
        FxStatus::Running if v.latency_ms > 0 => (tf!("Работает · задержка {} мс", v.latency_ms), false),
        FxStatus::Running => (tr("Работает").into(), false),
        FxStatus::Fallback => (tr("Сбой — голос идёт без эффектов").into(), true),
    }
}

/// The row on the main page.
pub fn main_row(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, grp: R, r: R, vp: R, live: bool) {
    let h = Hit::Mic(MicHit::Open);
    let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
    if hv + pv > 0.001 {
        cv.push_layer(1.0, Some((grp, 16.0)));
        cv.fill_rect(r, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
        cv.pop_layer();
    }
    widgets::glyph_mic(cv, row_well(cv, r, tint::MIC));
    let tx = r.x + TEXT_X;
    let tw = r.right() - 40.0 - tx;
    cv.text(tr("Микрофон"), R::new(tx, r.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
    let m = &state.mic;
    let sub = if !state.mic_view.slot.ours {
        tr("Шумодав, голос, плохая связь").to_string()
    } else if !m.on {
        tr("Эффекты выключены").to_string()
    } else {
        let mut parts = Vec::new();
        if m.denoise {
            parts.push(tr("шумодав").to_string());
        }
        if m.pitch.abs() > 0.05 {
            parts.push(tf!("голос: {}", tr(widgets::voice_name(m.pitch)).to_lowercase()));
        }
        if m.glitch_on {
            parts.push(tr("плохая связь").to_string());
        }
        if parts.is_empty() {
            tr("Включено").to_string()
        } else {
            let s = parts.join(", ");
            let mut c = s.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    };
    let sc = if state.mic_view.status == FxStatus::Fallback { theme::RED } else { theme::TEXT3 };
    cv.text(&sub, R::new(tx, r.y + 31.0, tw, 18.0), 12.0, Weight::Regular, sc, Align::Left);
    draw_chevron(cv, r.right() - 24.0, r.cy(), theme::TEXT3);
    if live {
        ix.hit(r.intersect(&vp), h);
    }
}

pub(super) fn row_hover(cv: &Canvas, ix: &Interact<Hit>, grp: R, r: R, h: Hit) {
    let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
    if hv + pv > 0.001 {
        cv.push_layer(1.0, Some((grp, 16.0)));
        cv.fill_rect(r, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
        cv.pop_layer();
    }
}

/// Title and subtitle of a row, `right_w` kept free on the right.
pub(super) fn texts(cv: &Canvas, r: R, title: &str, sub: &str, right_w: f32, sub_c: gfx::Color) {
    let tx = r.x + TEXT_X;
    let tw = (r.right() - right_w - tx).max(20.0);
    cv.text(title, R::new(tx, r.y + 10.0, tw, 22.0), 15.0, Weight::Regular, theme::TEXT, Align::Left);
    cv.text(sub, R::new(tx, r.y + 31.0, tw, 18.0), 12.0, Weight::Regular, sub_c, Align::Left);
}

/// Two-way segmented control; `v` 0..1 slides the thumb.
fn seg2(cv: &Canvas, ix: &mut Interact<Hit>, r: R, labels: [&str; 2], v: f32, hits: [MicHit; 2], live: bool, vp: R) {
    cv.fill_rrect(r, 9.0, rgba(1.0, 1.0, 1.0, 0.07));
    let half = r.w / 2.0;
    let thumb = R::new(r.x + 2.0 + (half - 2.0) * v.clamp(0.0, 1.0), r.y + 2.0, half - 2.0, r.h - 4.0);
    cv.fill_rrect(thumb, 7.0, rgba(1.0, 1.0, 1.0, 0.16));
    for i in 0..2 {
        let c = R::new(r.x + half * i as f32, r.y, half, r.h);
        let h = Hit::Mic(hits[i]);
        let near = 1.0 - (v - i as f32).abs().min(1.0);
        let col = gfx::mix(theme::TEXT2, theme::TEXT, (near + ix.hover_v(h) * 0.4).min(1.0));
        cv.text(labels[i], c, 12.5, if near > 0.5 { Weight::Semibold } else { Weight::Regular }, col, Align::Center);
        if live {
            ix.hit(c.intersect(&vp), h);
        }
    }
}

/// A button on the right of a row; returns its rect.
fn row_button(cv: &Canvas, ix: &mut Interact<Hit>, row: R, label: &str, h: MicHit, busy: bool, live: bool, vp: R) -> f32 {
    let bw = cv.measure(label, 13.0, Weight::Semibold) + 28.0;
    let br = R::new(row.right() - 16.0 - bw, row.cy() - 16.0, bw, 32.0);
    let hh = Hit::Mic(h);
    let (bh, bp) = (ix.hover_v(hh), ix.press_v(hh).max(0.0));
    cv.begin_anim(br.inset(-2.0, -2.0), 1.0 - 0.04 * bp, br.cx(), br.cy(), 0.0, 0.0, 1.0);
    if busy {
        cv.fill_rrect(br, 16.0, rgba(1.0, 1.0, 1.0, 0.10));
    } else {
        cv.fill_rrect_accent(br, 16.0, 1.0);
        cv.fill_rrect(br, 16.0, rgba(1.0, 1.0, 1.0, 0.10 * bh));
    }
    cv.text(label, br, 13.0, Weight::Semibold, if busy { theme::TEXT2 } else { theme::WHITE }, Align::Center);
    cv.end_anim();
    if live && !busy {
        ix.hit(br.intersect(&vp), hh);
    }
    bw
}

pub(super) fn note(cv: &Canvas, s: &str, x: f32, y: f32, w: f32) -> f32 {
    let (_, h) = cv.g.measure(s, 12.0, Weight::Regular, w - 24.0);
    cv.para(s, R::new(x + 12.0, y, w - 24.0, h + 4.0), 12.0, Weight::Regular, theme::TEXT3, Align::Left);
    h + 4.0
}

/// The page; returns where it ends and where its sliders are.
#[allow(clippy::too_many_arguments)]
pub fn page(cv: &Canvas, ix: &mut Interact<Hit>, mu: &MicUi, state: &UiState, x: f32, y0: f32, w: f32, vp: R, live: bool) -> (f32, Layout) {
    let v = &state.mic_view;
    let m = mu.cfg(state);
    let installed = v.slot.ours;
    let busy = matches!(v.status, FxStatus::Installing | FxStatus::Removing);
    let mut lay = Layout::default();
    let mut y = y0;

    cv.text(tr("Микрофон"), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
    y += 46.0;
    let intro = tr("Шумодав, голос и связь — сразу во всех программах.");
    let (_, ih) = cv.g.measure(intro, 13.5, Weight::Regular, w);
    cv.para(intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
    y += ih + 18.0;

    // ---- the effect itself, and which mic
    let mics = &v.mics;
    let chosen = chosen_mic(state);
    let show_mics = mics.len() > 1;
    let retry = v.status == FxStatus::Fallback;
    let rows = 1 + retry as usize + if show_mics { mics.len() } else { 0 };
    let grp = R::new(x, y, w, ROW * rows as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    let r0 = R::new(x, y, w, ROW);
    let (status, warn) = status_line(state);
    let need_install = matches!(v.status, FxStatus::Absent | FxStatus::Outdated | FxStatus::Installing) || (!installed && v.status != FxStatus::Unsupported && v.status != FxStatus::Checking);
    if installed && !need_install {
        row_hover(cv, ix, grp, r0, Hit::Mic(MicHit::On));
    }
    widgets::glyph_mic(cv, row_well(cv, r0, tint::MIC));
    let right_w = if need_install {
        let label = match v.status {
            FxStatus::Installing => tr("Установка…"),
            FxStatus::Outdated => tr("Обновить##update"),
            _ => tr("Установить"),
        };
        row_button(cv, ix, r0, label, MicHit::Install, busy, live, vp) + 26.0
    } else if installed {
        draw_switch(cv, r0.right() - SWITCH_W - 16.0, r0.cy(), mu.on.v, ix.press_v(Hit::Mic(MicHit::On)).max(0.0), false);
        if live {
            ix.hit(r0.intersect(&vp), Hit::Mic(MicHit::On));
        }
        pin_btn(cv, ix, r0, Hit::Mic(MicHit::On), Pin::MicFx, state, vp, live);
        SWITCH_W + PIN_ROOM
    } else {
        16.0
    };
    texts(cv, r0, tr("Эффекты микрофона"), &status, right_w, if warn { theme::RED } else { theme::TEXT3 });
    // live level under the status while it runs
    if v.status == FxStatus::Running && state.mic.on {
        let mr = R::new(r0.x + TEXT_X, r0.bottom() - 6.0, (r0.w - TEXT_X - right_w).max(40.0), 2.5);
        cv.fill_rrect(mr, 1.25, rgba(1.0, 1.0, 1.0, 0.08));
        cv.fill_rrect(R::new(mr.x, mr.y, mr.w * mu.meter.v.clamp(0.0, 1.0), mr.h), 1.25, tint::DENOISE);
    }
    y += ROW;
    if retry {
        let rr = R::new(x, y, w, ROW);
        row_sep(cv, rr);
        widgets::glyph_power(cv, row_well(cv, rr, tint::LOW));
        let bw = row_button(cv, ix, rr, tr("Включить снова"), MicHit::Retry, false, live, vp);
        texts(cv, rr, tr("Эффект выключился сам"), tr("Голос идёт как обычно"), bw + 26.0, theme::TEXT3);
        y += ROW;
    }
    if show_mics {
        for (i, (id, name, def)) in mics.iter().enumerate() {
            let rr = R::new(x, y, w, ROW);
            let h = Hit::Mic(MicHit::Mic(i as u8));
            row_sep(cv, rr);
            row_hover(cv, ix, grp, rr, h);
            let low = name.to_lowercase();
            let headset = ["науш", "headphone", "headset", "гарнитур"].iter().any(|k| low.contains(k)); // no-i18n
            if headset {
                widgets::glyph_headphones(cv, row_well(cv, rr, tint::HEADPHONES));
            } else {
                widgets::glyph_mic(cv, row_well(cv, rr, tint::DEVICES));
            }
            let sub = match (*def, *id == chosen && installed) {
                (true, true) => tr("По умолчанию · эффект здесь"),
                (false, true) => tr("Эффект здесь"),
                (true, false) => tr("По умолчанию в Windows"),
                (false, false) => "",
            };
            if sub.is_empty() {
                let tx = rr.x + TEXT_X;
                cv.text(name, R::new(tx, rr.y, rr.right() - 44.0 - tx, rr.h), 15.0, Weight::Regular, theme::TEXT, Align::Left);
            } else {
                texts(cv, rr, name, sub, 44.0, theme::TEXT3);
            }
            if *id == chosen {
                let (cx, cy) = (rr.right() - 26.0, rr.cy());
                cv.polyline(&[(cx - 6.0, cy), (cx - 1.5, cy + 4.5), (cx + 6.5, cy - 5.0)], theme::ACCENT, 2.2);
            }
            if live {
                ix.hit(rr.intersect(&vp), h);
            }
            y += ROW;
        }
    }
    y += 10.0;
    if !installed {
        let n = match &v.slot.other {
            Some(o) => tf!("Встанет вместо {}, удаление вернёт как было.", o),
            None => tr("Один раз нужны права администратора.").to_string(),
        };
        y += note(cv, &n, x, y, w);
    }
    y += 22.0;

    // the rest only works with the effect in the mic
    let fx_live = live && installed;
    let dim = if installed { 1.0 } else { 0.45 };
    cv.push_layer(dim, None);

    // ---- noise suppression
    section(cv, tr("ШУМОДАВ"), x, y, w, None);
    y += 26.0;
    let grp = R::new(x, y, w, ROW * 2.0 + 54.0);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    let dr = R::new(x, y, w, ROW);
    row_hover(cv, ix, grp, dr, Hit::Mic(MicHit::Denoise));
    widgets::glyph_denoise(cv, row_well(cv, dr, tint::DENOISE));
    texts(cv, dr, tr("Шумодав"), tr("Клавиатура, вентилятор, улица"), SWITCH_W + PIN_ROOM, theme::TEXT3);
    draw_switch(cv, dr.right() - SWITCH_W - 16.0, dr.cy(), mu.dn.v, ix.press_v(Hit::Mic(MicHit::Denoise)).max(0.0), false);
    if fx_live {
        ix.hit(dr.intersect(&vp), Hit::Mic(MicHit::Denoise));
    }
    pin_btn(cv, ix, dr, Hit::Mic(MicHit::Denoise), Pin::Denoise, state, vp, fx_live);
    y += ROW;
    // strength
    let sr = R::new(x, y, w, ROW);
    row_sep(cv, sr);
    let dn_a = if m.denoise { 1.0 } else { 0.45 };
    cv.push_layer(dn_a, None);
    let pct = (mu.strength.v * 100.0).round() as i32;
    cv.text(tr("Сила"), R::new(sr.x + 16.0, sr.y, 60.0, sr.h), 14.0, Weight::Regular, theme::TEXT2, Align::Left);
    cv.text(&format!("{pct}%"), R::new(sr.right() - 60.0, sr.y, 44.0, sr.h), 13.0, Weight::Semibold, theme::TEXT2, Align::Right);
    let track = R::new(sr.x + 70.0, sr.cy() - 14.0, sr.w - 70.0 - 66.0, 28.0);
    let sh = Hit::Mic(MicHit::Strength);
    widgets::slider(cv, track, 0.0, mu.strength.v, ix.hover_v(sh), ix.press_v(sh).max(0.0), tint::DENOISE);
    lay.strength = track;
    if fx_live && m.denoise {
        ix.hit(track.inset(-6.0, -6.0).intersect(&vp), sh);
    }
    cv.pop_layer();
    y += ROW;
    // mode
    let mr = R::new(x, y, w, 54.0);
    row_sep(cv, mr);
    seg2(cv, ix, R::new(mr.x + 16.0, mr.y + 11.0, mr.w - 32.0, 32.0), [tr("Качество · 30 мс"), tr("Быстро · 10 мс")], mu.dn_mode.v, [MicHit::DnMode(0), MicHit::DnMode(1)], fx_live, vp);
    y += 54.0 + 10.0;
    y += note(cv, tr("В Discord свой шумодав лучше выключить."), x, y, w);
    y += 22.0;

    // ---- voice
    section(cv, tr("ГОЛОС"), x, y, w, None);
    y += 26.0;
    let card_h = ROW + MARKS_H + 54.0;
    let grp = R::new(x, y, w, card_h);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    let pr = R::new(x, y, w, ROW);
    widgets::glyph_pitch(cv, row_well(cv, pr, tint::PITCH));
    let st = mu.pitch.v;
    let name = tr("Войсченджер");
    let sub = if m.pitch.abs() < 0.05 { tr("Свой голос").to_string() } else { format!("{} · {}", tr(widgets::voice_name(m.pitch)), semitones(m.pitch)) };
    // right: "Сбросить" (when moved), the pin left of it
    let label = tr("Сбросить");
    let lw = cv.measure(label, 13.0, Weight::Semibold) + 20.0;
    let br = R::new(pr.right() - 16.0 - lw, pr.cy() - 14.0, lw, 28.0);
    let moved = m.pitch.abs() > 0.05;
    if fx_live {
        ix.hit(pr.intersect(&vp), Hit::Mic(MicHit::PitchRow));
    }
    if moved {
        let h = Hit::Mic(MicHit::PitchReset);
        cv.fill_rrect(br, 14.0, rgba(1.0, 1.0, 1.0, 0.08 + 0.06 * ix.hover_v(h)));
        cv.text(label, br, 13.0, Weight::Semibold, theme::TEXT, Align::Center);
        if fx_live {
            ix.hit(br.intersect(&vp), h);
        }
    }
    let pin_right = if moved { br.x - 8.0 } else { pr.right() - 16.0 };
    // pin_btn puts the pin SWITCH_W + 22 left of the row's right edge
    let pin_row = R::new(pr.x, pr.y, pin_right - pr.x + SWITCH_W + 22.0, pr.h);
    pin_btn(cv, ix, pin_row, Hit::Mic(MicHit::PitchRow), Pin::Pitch, state, vp, fx_live);
    texts(cv, pr, name, &sub, pr.right() - pin_right + 40.0, theme::TEXT3);
    y += ROW;
    // the slider, filled from your own voice; under it the voices' steps
    // in semitones, each one a click target
    let track = R::new(x + 26.0, y + 4.0, w - 52.0, 28.0);
    let tx = |st: f32| track.x + 10.0 + (track.w - 20.0) * st_to_t(st);
    for (i, (vst, _)) in widgets::VOICES.iter().enumerate() {
        let near = (1.0 - (st - vst).abs() / 1.5).clamp(0.0, 1.0);
        let cx = tx(*vst);
        let h = Hit::Mic(MicHit::Voice(i as u8));
        let hv = ix.hover_v(h);
        let c = gfx::mix(gfx::mix(theme::TEXT3, theme::TEXT, hv * 0.7), theme::TEXT, near);
        cv.fill_rect(R::new(cx - 0.5, track.bottom() - 2.0, 1.0, 4.0), gfx::with_a(theme::TEXT3, 0.7));
        let label = if *vst == 0.0 { "0".to_string() } else { format!("{:+}", *vst as i32).replace('-', "−") };
        cv.text(&label, R::new(cx - 20.0, track.bottom() + 3.0, 40.0, 14.0), 11.0, if near > 0.5 { Weight::Semibold } else { Weight::Regular }, c, Align::Center);
        if fx_live {
            ix.hit(R::new(cx - 16.0, track.bottom() + 1.0, 32.0, 18.0).intersect(&vp), h);
        }
    }
    let ph = Hit::Mic(MicHit::Pitch);
    widgets::slider(cv, track, st_to_t(0.0), st_to_t(st), ix.hover_v(ph), ix.press_v(ph).max(0.0), tint::PITCH);
    lay.pitch = track;
    if fx_live {
        ix.hit(track.inset(-6.0, -6.0).intersect(&vp), ph);
    }
    y += MARKS_H;
    let mr = R::new(x, y, w, 54.0);
    row_sep(cv, mr);
    seg2(cv, ix, R::new(mr.x + 16.0, mr.y + 11.0, mr.w - 32.0, 32.0), [tr("Качество · 60 мс"), tr("Быстро · 20 мс")], mu.pitch_mode.v, [MicHit::PitchMode(0), MicHit::PitchMode(1)], fx_live, vp);
    y += 54.0 + 10.0;
    y += note(cv, tr("Быстрый — для разговора, качество — для сильных сдвигов."), x, y, w);
    y += 22.0;

    // ---- bad connection
    section(cv, tr("ПЛОХАЯ СВЯЗЬ"), x, y, w, None);
    y += 26.0;
    let grp = R::new(x, y, w, ROW * 2.0);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    let gr = R::new(x, y, w, ROW);
    row_hover(cv, ix, grp, gr, Hit::Mic(MicHit::Glitch));
    widgets::glyph_glitch(cv, row_well(cv, gr, tint::GLITCH));
    texts(cv, gr, tr("Глюки связи"), tr("Обрывы и робот в голосе"), SWITCH_W + PIN_ROOM, theme::TEXT3);
    draw_switch(cv, gr.right() - SWITCH_W - 16.0, gr.cy(), mu.glitch.v, ix.press_v(Hit::Mic(MicHit::Glitch)).max(0.0), false);
    if fx_live {
        ix.hit(gr.intersect(&vp), Hit::Mic(MicHit::Glitch));
    }
    pin_btn(cv, ix, gr, Hit::Mic(MicHit::Glitch), Pin::Glitch, state, vp, fx_live);
    y += ROW;
    let lr = R::new(x, y, w, ROW);
    row_sep(cv, lr);
    cv.push_layer(if m.glitch_on { 1.0 } else { 0.45 }, None);
    let word = match (mu.glitch_v.v * 4.0).round() as i32 {
        0 => tr("Чуть-чуть"),
        1 => tr("Иногда"),
        2 => tr("Заметно"),
        3 => tr("Сильно"),
        _ => tr("Ужасно"),
    };
    cv.text(word, R::new(lr.x + 16.0, lr.y, 86.0, lr.h), 13.0, Weight::Regular, theme::TEXT2, Align::Left);
    let track = R::new(lr.x + 100.0, lr.cy() - 14.0, lr.w - 100.0 - 16.0, 28.0);
    let gh = Hit::Mic(MicHit::GlitchLevel);
    widgets::slider(cv, track, 0.0, mu.glitch_v.v, ix.hover_v(gh), ix.press_v(gh).max(0.0), tint::GLITCH);
    lay.glitch = track;
    if fx_live {
        ix.hit(track.inset(-6.0, -6.0).intersect(&vp), gh);
    }
    cv.pop_layer();
    y += ROW + 26.0;
    cv.pop_layer(); // dim

    // ---- hear yourself
    let hr = R::new(x, y, w, ROW);
    cv.fill_rrect(hr, 16.0, theme::CELL);
    row_hover(cv, ix, hr, hr, Hit::Mic(MicHit::Listen));
    widgets::glyph_headphones(cv, row_well(cv, hr, tint::HEADPHONES));
    let sub = if state.listening { tr("Слышишь себя в наушниках") } else { tr("Как тебя слышат другие") };
    texts(cv, hr, tr("Послушать себя"), sub, SWITCH_W + PIN_ROOM, theme::TEXT3);
    draw_switch(cv, hr.right() - SWITCH_W - 16.0, hr.cy(), mu.listen.v, ix.press_v(Hit::Mic(MicHit::Listen)).max(0.0), false);
    if live {
        ix.hit(hr.intersect(&vp), Hit::Mic(MicHit::Listen));
    }
    pin_btn(cv, ix, hr, Hit::Mic(MicHit::Listen), Pin::Listen, state, vp, live);
    y += ROW + 10.0;
    y += note(cv, tr("Без aobs голос идёт как обычно."), x, y, w);
    y += 26.0;

    // ---- danger zone, last
    if installed || v.status == FxStatus::Removing {
        let rr = R::new(x, y, w, 48.0);
        let h = Hit::Mic(MicHit::Remove);
        let can = !busy;
        let (hv, pv) = (ix.hover_v(h), ix.press_v(h).max(0.0));
        cv.fill_rrect(rr, 16.0, theme::CELL);
        if can && hv + pv > 0.001 {
            cv.fill_rrect(rr, 16.0, rgba(1.0, 1.0, 1.0, 0.045 * hv + 0.06 * pv));
        }
        let (label, c) = if can { (tr("Убрать эффект из микрофона"), theme::RED) } else { (tr("Убираю…"), theme::TEXT2) };
        cv.text(label, rr, 15.0, Weight::Regular, c, Align::Center);
        if live && can {
            ix.hit(rr.intersect(&vp), h);
        }
        y += 48.0 + 8.0;
        y += note(cv, tr("Вернёт микрофон как было."), x, y, w);
        y += 20.0;
    }
    (y, lay)
}

/// "+5 полутонов", "−2 полутона", "+1,5 полутона".
fn semitones(st: f32) -> String {
    let sign = if st < 0.0 { "−" } else { "+" };
    let a = st.abs();
    if (a - a.round()).abs() > 0.01 {
        // decimal comma in Russian and Ukrainian, point in English
        let num = format!("{a:.1}");
        let num = if crate::i18n::get() == crate::i18n::Lang::En { num } else { num.replace('.', ",") };
        return tf!("{}{} полутона", sign, num);
    }
    let n = a.round() as usize;
    format!("{sign}{n} {}", plural(n, "полутон", "полутона", "полутонов"))
}
