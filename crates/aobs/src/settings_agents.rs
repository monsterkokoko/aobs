//! The "ИИ-агенты" page: Claude Code and Codex (they talk to the user
//! through the agent notch), answering there, hiding it, how long it stays
//! open.

use super::micpage::{note, row_hover, texts};
use super::*;
use crate::agent_island;
use crate::agents::Agent;
use crate::i18n::tr;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AgentHit {
    /// The row on the main page.
    Open,
    Claude,
    Codex,
    Answer,
    Hover,
    Work,
    /// "Сворачивать через": one of `HOLDS`.
    Hold(u8),
}

/// Seconds the notch stays open, and their labels.
const HOLDS: [(f32, &str); 3] = [(3.0, "3 с"), (5.0, "5 с"), (10.0, "10 с")];

fn hold_index(s: f32) -> usize {
    HOLDS.iter().enumerate().min_by(|a, b| (a.1 .0 - s).abs().total_cmp(&(b.1 .0 - s).abs())).map_or(1, |(i, _)| i)
}

pub struct AgentUi {
    pub claude: Anim,
    pub codex: Anim,
    pub answer: Anim,
    pub hover: Anim,
    pub work: Anim,
    hold: Anim,
}

fn sw(on: bool) -> Anim {
    Anim::new(if on { 1.0 } else { 0.0 }, 0.34, 0.8)
}

impl AgentUi {
    pub fn new(state: &UiState) -> Self {
        let a = &state.agents;
        Self {
            claude: sw(a.on(Agent::Claude)),
            codex: sw(a.on(Agent::Codex)),
            answer: sw(a.cfg.answer),
            hover: sw(a.cfg.hover),
            work: sw(a.cfg.work),
            hold: Anim::new(hold_index(a.cfg.hold) as f32, 0.38, 0.78),
        }
    }

    pub fn step(&mut self, dt: f32, state: &UiState, ix: &Interact<Hit>) -> bool {
        let a = &state.agents;
        let pressed = |h: AgentHit| ix.is_pressed(Hit::Agents(h));
        if !pressed(AgentHit::Claude) {
            self.claude.set_bool(a.on(Agent::Claude));
        }
        if !pressed(AgentHit::Codex) {
            self.codex.set_bool(a.on(Agent::Codex));
        }
        if !pressed(AgentHit::Answer) {
            self.answer.set_bool(a.cfg.answer);
        }
        if !pressed(AgentHit::Hover) {
            self.hover.set_bool(a.cfg.hover);
        }
        if !pressed(AgentHit::Work) {
            self.work.set_bool(a.cfg.work);
        }
        self.hold.set(hold_index(a.cfg.hold) as f32);
        let mut moving = false;
        for x in [&mut self.claude, &mut self.codex, &mut self.answer, &mut self.hover, &mut self.work, &mut self.hold] {
            moving |= x.step(dt);
        }
        moving
    }

    pub fn on_click(&mut self, h: AgentHit, state: &UiState) -> Vec<UiAction> {
        let a = &state.agents;
        match h {
            AgentHit::Claude if a.claude.is_some() => {
                let on = !a.on(Agent::Claude);
                self.claude.set_bool(on);
                vec![UiAction::SetAgentHooks { agent: Agent::Claude, on }]
            }
            AgentHit::Codex if a.codex.is_some() => {
                let on = !a.on(Agent::Codex);
                self.codex.set_bool(on);
                vec![UiAction::SetAgentHooks { agent: Agent::Codex, on }]
            }
            AgentHit::Answer => {
                self.answer.set_bool(!a.cfg.answer);
                vec![UiAction::SetAgents(crate::config::AgentsCfg { answer: !a.cfg.answer, ..a.cfg.clone() })]
            }
            AgentHit::Hover => {
                self.hover.set_bool(!a.cfg.hover);
                vec![UiAction::SetAgents(crate::config::AgentsCfg { hover: !a.cfg.hover, ..a.cfg.clone() })]
            }
            AgentHit::Work => {
                self.work.set_bool(!a.cfg.work);
                vec![UiAction::SetAgents(crate::config::AgentsCfg { work: !a.cfg.work, ..a.cfg.clone() })]
            }
            AgentHit::Hold(i) => {
                let s = HOLDS[i as usize % HOLDS.len()].0;
                self.hold.set(i as f32);
                if (s - a.cfg.hold).abs() < 0.01 {
                    return Vec::new();
                }
                vec![UiAction::SetAgents(crate::config::AgentsCfg { hold: s, ..a.cfg.clone() })]
            }
            _ => Vec::new(),
        }
    }
}

/// The row on the main page.
pub fn main_row(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, grp: R, r: R, vp: R, live: bool) {
    let h = Hit::Agents(AgentHit::Open);
    row_hover(cv, ix, grp, r, h);
    agent_island::glyph_agents(cv, row_well(cv, r, tint::AGENTS));
    let a = &state.agents;
    let on: Vec<&str> = [(Agent::Claude, "Claude Code"), (Agent::Codex, "Codex")].iter().filter(|(x, _)| a.on(*x)).map(|(_, n)| *n).collect();
    let sub = if on.is_empty() { tr("Вопросы и итоги агентов в челке").to_string() } else { tf!("{} · подключено", on.join(", ")) };
    texts(cv, r, tr("ИИ-агенты"), &sub, 40.0, theme::TEXT3);
    draw_chevron(cv, r.right() - 24.0, r.cy(), theme::TEXT3);
    if live {
        ix.hit(r.intersect(&vp), h);
    }
}

#[allow(clippy::too_many_arguments)]
fn switch_row(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, grp: R, r: R, h: AgentHit, pin: Pin, v: f32, ok: bool, vp: R, live: bool) {
    let hit = Hit::Agents(h);
    if ok {
        row_hover(cv, ix, grp, r, hit);
    }
    cv.push_layer(if ok { 1.0 } else { 0.45 }, None);
    draw_switch(cv, r.right() - SWITCH_W - 16.0, r.cy(), v, ix.press_v(hit).max(0.0), false);
    cv.pop_layer();
    if live && ok {
        ix.hit(r.intersect(&vp), hit);
    }
    pin_btn(cv, ix, r, hit, pin, state, vp, live && ok);
}

pub fn page(cv: &Canvas, ix: &mut Interact<Hit>, au: &AgentUi, state: &UiState, x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let a = &state.agents;
    let mut y = y0;
    cv.text(tr("ИИ-агенты"), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
    y += 46.0;
    let intro = tr("Агенты просят разрешения и отчитываются в челке сверху экрана.");
    let (_, ih) = cv.g.measure(intro, 13.5, Weight::Regular, w);
    cv.para(intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
    y += ih + 22.0;

    // ---- agents
    section(cv, tr("АГЕНТЫ"), x, y, w, None);
    y += 26.0;
    let grp = R::new(x, y, w, ROW * 2.0);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    for (k, (agent, h, pin, st, v, name)) in [
        (Agent::Claude, AgentHit::Claude, Pin::AgentClaude, a.claude, au.claude.v, "Claude Code"),
        (Agent::Codex, AgentHit::Codex, Pin::AgentCodex, a.codex, au.codex.v, "Codex"),
    ]
    .into_iter()
    .enumerate()
    {
        let r = R::new(x, y, w, ROW);
        if k > 0 {
            row_sep(cv, r);
        }
        switch_row(cv, ix, state, grp, r, h, pin, v, st.is_some(), vp, live);
        let well = row_well(cv, r, agent_island::tint(agent));
        agent_island::logo(cv, well, agent);
        let sub = match (st, agent) {
            (None, _) => tr("Не установлен"),
            (Some(true), Agent::Codex) if a.on(agent) && a.codex_review => tr("Одобри хуки в Codex: Review hooks"),
            (Some(true), _) if a.on(agent) => tr("Подключён"),
            _ => tr("Выключен"),
        };
        texts(cv, r, name, sub, SWITCH_W + PIN_ROOM, theme::TEXT3);
        y += ROW;
    }
    y += 22.0;

    // ---- the notch
    section(cv, tr("ЧЕЛКА"), x, y, w, None);
    y += 26.0;
    let grp = R::new(x, y, w, ROW * 3.0 + 54.0);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    let r = R::new(x, y, w, ROW);
    switch_row(cv, ix, state, grp, r, AgentHit::Answer, Pin::AgentAnswer, au.answer.v, true, vp, live);
    agent_island::glyph_answer(cv, row_well(cv, r, tint::DEMO));
    let sub = if a.cfg.answer { tr("С кнопками «Разрешить» и «Нет»") } else { tr("Челка только зовёт, отвечаешь в окне агента") };
    texts(cv, r, tr("Разрешать прямо в челке"), sub, SWITCH_W + PIN_ROOM, theme::TEXT3);
    y += ROW;
    let r = R::new(x, y, w, ROW);
    row_sep(cv, r);
    switch_row(cv, ix, state, grp, r, AgentHit::Hover, Pin::AgentHover, au.hover.v, true, vp, live);
    agent_island::glyph_hover(cv, row_well(cv, r, tint::DEMO));
    let sub = if a.cfg.hover { tr("Видна у верхнего края или с новым вопросом") } else { tr("Всегда висит сверху экрана") };
    texts(cv, r, tr("Прятать без дела"), sub, SWITCH_W + PIN_ROOM, theme::TEXT3);
    y += ROW;
    let r = R::new(x, y, w, ROW);
    row_sep(cv, r);
    switch_row(cv, ix, state, grp, r, AgentHit::Work, Pin::AgentWork, au.work.v, true, vp, live);
    agent_island::glyph_work(cv, row_well(cv, r, tint::DEMO));
    let sub = if a.cfg.work { tr("Значок агента крутится в челке") } else { tr("Только вопросы и итоги") };
    texts(cv, r, tr("Показывать, пока работают"), sub, SWITCH_W + PIN_ROOM, theme::TEXT3);
    y += ROW;
    // How long it stays open.
    let hr = R::new(x, y, w, 54.0);
    row_sep(cv, hr);
    cv.text(tr("Сворачивать через"), R::new(hr.x + 16.0, hr.y, 160.0, hr.h), 14.0, Weight::Regular, theme::TEXT2, Align::Left);
    let seg = R::new(hr.x + 176.0, hr.y + 11.0, hr.w - 176.0 - 16.0, 32.0);
    cv.fill_rrect(seg, 9.0, rgba(1.0, 1.0, 1.0, 0.07));
    let cw = seg.w / HOLDS.len() as f32;
    let v = au.hold.v;
    cv.fill_rrect(R::new(seg.x + 2.0 + cw * v.clamp(0.0, 2.0), seg.y + 2.0, cw - 4.0, seg.h - 4.0), 7.0, rgba(1.0, 1.0, 1.0, 0.16));
    for (i, (_, label)) in HOLDS.iter().enumerate() {
        let c = R::new(seg.x + cw * i as f32, seg.y, cw, seg.h);
        let h = Hit::Agents(AgentHit::Hold(i as u8));
        let near = 1.0 - (v - i as f32).abs().min(1.0);
        let col = gfx::mix(theme::TEXT2, theme::TEXT, (near + ix.hover_v(h) * 0.4).min(1.0));
        cv.text(tr(label), c, 12.5, if near > 0.5 { Weight::Semibold } else { Weight::Regular }, col, Align::Center);
        if live {
            ix.hit(c.intersect(&vp), h);
        }
    }
    y += 54.0 + 10.0;
    let wait = a.cfg.wait.round() as u32;
    y += note(cv, &tf!("Не ответил за {} с — вопрос вернётся в окно агента.", wait), x, y, w);
    y
}
