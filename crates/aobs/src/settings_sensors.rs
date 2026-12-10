//! The "Датчики" page: load (CPU, memory, GPU, disk, network), the
//! temperatures and the devices' charge. Each one goes into the tray menu
//! (the pin) or stands in the tray as an icon of its own (the switch).
//! Under the memory: «Очистить память» (`memclean`).

use std::collections::HashMap;

use super::micpage::{note, row_hover, texts};
use super::*;
use crate::i18n::tr;
use crate::sysstats::Stat;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SensHit {
    /// The row on the main page.
    Open,
    /// "Own icon in the tray" switch of this number.
    Icon(Pin),
    /// Free memory.
    Purge,
}

pub struct SensUi {
    icon: HashMap<Pin, Anim>,
    /// The sample last painted.
    pub seen: u64,
}

fn sw(on: bool) -> Anim {
    Anim::new(if on { 1.0 } else { 0.0 }, 0.34, 0.8)
}

const LOAD: [Stat; 5] = [Stat::Cpu, Stat::Ram, Stat::Gpu, Stat::Disk, Stat::Net];
const TEMPS: [Stat; 2] = [Stat::CpuTemp, Stat::GpuTemp];

/// The devices that report a charge.
fn batteries(state: &UiState) -> Vec<Pin> {
    let mut v: Vec<Pin> = state.devices.iter().filter(|d| d.battery.is_some()).map(|d| Pin::bat(&d.id)).collect();
    // Shown in the tray but gone (unplugged): still listed, to take it out.
    for p in &state.tray_icons {
        if matches!(p, Pin::Bat(_)) && !v.contains(p) {
            v.push(*p);
        }
    }
    v
}

impl SensUi {
    pub fn new(state: &UiState) -> Self {
        let mut icon = HashMap::new();
        for p in state.tray_icons.iter() {
            icon.insert(*p, sw(true));
        }
        Self { icon, seen: 0 }
    }

    pub fn step(&mut self, dt: f32, state: &UiState, ix: &Interact<Hit>) -> bool {
        let mut moving = false;
        let mut all: Vec<Pin> = Stat::ALL.into_iter().map(Pin::stat).collect();
        all.extend(batteries(state));
        for p in all {
            let on = state.tray_icons.contains(&p);
            let a = self.icon.entry(p).or_insert_with(|| sw(on));
            if !ix.is_pressed(Hit::Sens(SensHit::Icon(p))) {
                a.set_bool(on);
            }
            moving |= a.step(dt);
        }
        moving
    }

    pub fn on_click(&mut self, h: SensHit, state: &UiState) -> Vec<UiAction> {
        let p = match h {
            SensHit::Icon(p) => p,
            SensHit::Purge => return vec![UiAction::PurgeRam],
            SensHit::Open => return Vec::new(),
        };
        let mut ids: Vec<Pin> = state.tray_icons.clone();
        let on = !ids.contains(&p);
        ids.retain(|q| *q != p);
        if on {
            ids.push(p);
        }
        self.icon.entry(p).or_insert_with(|| sw(!on)).set_bool(on);
        vec![UiAction::SetTrayIcons(ids.iter().map(|p| p.id()).collect())]
    }

    fn v(&self, p: Pin) -> f32 {
        self.icon.get(&p).map_or(0.0, |a| a.v)
    }
}

/// The row on the main page.
pub fn main_row(cv: &Canvas, ix: &mut Interact<Hit>, state: &UiState, grp: R, r: R, vp: R, live: bool) {
    let h = Hit::Sens(SensHit::Open);
    row_hover(cv, ix, grp, r, h);
    widgets::glyph_gauge(cv, row_well(cv, r, tint::SENSORS));
    let n = state.tray_icons.len();
    let sub = if n == 0 {
        tr("Нагрузка, температура, заряд").to_string()
    } else {
        tf!("{} {} в трее", n, plural(n, "значок", "значка", "значков"))
    };
    texts(cv, r, tr("Датчики"), &sub, 40.0, theme::TEXT3);
    draw_chevron(cv, r.right() - 24.0, r.cy(), theme::TEXT3);
    if live {
        ix.hit(r.intersect(&vp), h);
    }
}

/// What a row says under its name.
fn subtitle(p: Pin, state: &UiState) -> String {
    use crate::memclean::View;
    if p == Pin::PurgeRam {
        return match crate::memclean::view() {
            View::Idle => tr("Кэш и простаивающая память программ").into(),
            View::Busy => tr("Очищаю…").into(),
            View::Freed(b) => tf!("Освобождено {}", crate::memclean::size(b)),
            View::Failed => tr("Не вышло — нужны права администратора").into(),
        };
    }
    let st = &state.stats;
    if let Some(s) = p.sensor() {
        let Some(v) = st.detail(s) else { return tr("Нет данных").into() };
        let name = match s {
            Stat::Cpu if !st.cpu_name.is_empty() => &st.cpu_name,
            Stat::GpuTemp if !st.gpu_name.is_empty() => &st.gpu_name,
            _ => return v,
        };
        return format!("{v} · {name}");
    }
    match p.charge(state) {
        Some(b) if b.charging => tf!("{}% · заряжается", b.pct),
        Some(b) => format!("{}%", b.pct),
        None => tr("Не в сети").into(),
    }
}

#[allow(clippy::too_many_arguments)]
fn group(cv: &Canvas, ix: &mut Interact<Hit>, su: &SensUi, state: &UiState, rows: &[Pin], x: f32, y: f32, w: f32, vp: R, live: bool) -> f32 {
    let grp = R::new(x, y, w, ROW * rows.len() as f32);
    cv.fill_rrect(grp, 16.0, theme::CELL);
    for (k, p) in rows.iter().copied().enumerate() {
        let r = R::new(x, y + ROW * k as f32, w, ROW);
        if k > 0 {
            row_sep(cv, r);
        }
        // The cleaning is a button: no switch.
        let button = p == Pin::PurgeRam;
        let hit = Hit::Sens(if button { SensHit::Purge } else { SensHit::Icon(p) });
        row_hover(cv, ix, grp, r, hit);
        p.draw_icon(cv, R::new(r.x + widgets::ICON_X, r.cy() - 14.0, 28.0, 28.0), state);
        texts(cv, r, &p.label(state), &subtitle(p, state), SWITCH_W + PIN_ROOM, theme::TEXT3);
        if !button {
            draw_switch(cv, r.right() - SWITCH_W - 16.0, r.cy(), su.v(p), ix.press_v(hit).max(0.0), false);
        }
        if live {
            ix.hit(r.intersect(&vp), hit);
        }
        pin_btn(cv, ix, r, hit, p, state, vp, live);
    }
    grp.h
}

#[allow(clippy::too_many_arguments)]
pub fn page(cv: &Canvas, ix: &mut Interact<Hit>, su: &SensUi, state: &UiState, x: f32, y0: f32, w: f32, vp: R, live: bool) -> f32 {
    let mut y = y0;
    cv.text(tr("Датчики"), R::new(x, y, w, 42.0), 30.0, Weight::Bold, theme::TEXT, Align::Left);
    y += 46.0;
    let intro = tr("Переключатель — свой значок в трее, булавка — строка в меню.");
    let (_, ih) = cv.g.measure(intro, 13.5, Weight::Regular, w);
    cv.para(intro, R::new(x, y, w, ih + 4.0), 13.5, Weight::Regular, theme::TEXT2, Align::Left);
    y += ih + 22.0;

    let mut load: Vec<Pin> = LOAD.into_iter().map(Pin::stat).collect();
    load.insert(2, Pin::PurgeRam);
    section(cv, tr("НАГРУЗКА"), x, y, w, Some(tr("ЗНАЧОК В ТРЕЕ")));
    y += 26.0;
    y += group(cv, ix, su, state, &load, x, y, w, vp, live) + 26.0;

    let temps: Vec<Pin> = TEMPS.into_iter().map(Pin::stat).collect();
    section(cv, tr("ТЕМПЕРАТУРА"), x, y, w, None);
    y += 26.0;
    y += group(cv, ix, su, state, &temps, x, y, w, vp, live) + 10.0;
    y += note(cv, tr("Видеокарта во сне температуру не сообщает."), x, y, w);
    y += 22.0;

    section(cv, tr("ЗАРЯД"), x, y, w, None);
    y += 26.0;
    let bats = batteries(state);
    if bats.is_empty() {
        let grp = R::new(x, y, w, ROW);
        cv.fill_rrect(grp, 16.0, theme::CELL);
        cv.text(tr("Нет девайсов с батареей"), grp, 14.0, Weight::Regular, theme::TEXT2, Align::Center);
        y += ROW;
    } else {
        y += group(cv, ix, su, state, &bats, x, y, w, vp, live);
    }
    y += 10.0;
    y += note(cv, tr("Новый значок Windows прячет под стрелку — перетащи его на таскбар."), x, y, w);
    y
}
