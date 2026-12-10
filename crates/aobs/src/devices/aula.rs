//! AULA F75 (wired, monochrome backlight, 1A2C:9407).
//!
//! The vendor protocol is 8-byte feature reports, ID 7, on the collection
//! with usage page FF01 (`…&mi_01&col07`). Taken from the official
//! "DeviceDriver" app (disassembly + a logging hid.dll), checked on the
//! board:
//!   * light mode   `07 FF FF <mode> <brightness 0..4> <speed 0..4> 00 00`
//!   * music level  `07 23 45 67 89 01 <level 0..255> 00`: the whole
//!     backlight on or off (0 dark, 8..200 all the same), not dimmable;
//!     unused here.
//!
//! The board has a key-table command too, but ignores the table: remaps
//! can't live in it (`aula-f75-wired/keys.md`).

use super::hid;

pub const VID: u16 = 0x1A2C;
pub const PID: u16 = 0x9407;

/// Light modes, (command value, name: `tr` it to show), in the app's order. 1 (custom) and
/// 21 (music) need streaming, and 3 barely reacts to presses, so they're
/// not offered.
pub const MODES: [(u8, &str); 19] = [
    (0, "Ровный свет"),
    (2, "Дыхание"),
    (4, "Тёмная волна"),
    (10, "Клавиша при нажатии"),
    (8, "Вспышка от нажатия"),
    (11, "Рябь от нажатия"),
    (5, "Круги от центра"),
    (6, "Мерцание"),
    (7, "Капли"),
    (9, "Волна от нажатия"),
    (12, "Пятно света"),
    (13, "Бег по краю"),
    (14, "Вихрь"),
    (15, "Змейка"),
    (16, "Звёзды"),
    (17, "Из центра"),
    (18, "Диагональ"),
    (19, "Синусоида"),
    (20, "Выключена"),
];

/// The board's own default (what it shows out of the box).
pub const DEFAULT_MODE: u8 = 4;

/// The mode's name in the interface's language.
pub fn mode_name(m: u8) -> &'static str {
    crate::i18n::tr(MODES.iter().find(|x| x.0 == m).map_or("Свой режим", |x| x.1))
}

/// The effect `step` places from `cur` (+1 next, -1 previous), in the
/// order the settings show them (effects, then those from presses), round;
/// "off" is skipped.
pub fn step_mode(cur: u8, step: i8) -> u8 {
    let order: Vec<u8> = MODES
        .iter()
        .map(|m| m.0)
        .filter(|&m| !mode_reacts(m) && m != 20)
        .chain(MODES.iter().map(|m| m.0).filter(|&m| mode_reacts(m)))
        .collect();
    let n = order.len() as i32;
    match order.iter().position(|&m| m == cur) {
        Some(i) => order[(i as i32 + step as i32).rem_euclid(n) as usize],
        None if step < 0 => order[n as usize - 1],
        None => order[0],
    }
}

/// Has speed (steady light and "off" don't move).
pub fn mode_moves(m: u8) -> bool {
    !matches!(m, 0 | 20)
}

/// Plays only when keys are pressed (idle it stays steady or dark).
pub fn mode_reacts(m: u8) -> bool {
    matches!(m, 3 | 8 | 9 | 10 | 11)
}

/// The vendor collection, if the board is plugged in.
pub fn find(all: &[hid::Info]) -> Option<&hid::Info> {
    all.iter().find(|i| i.vid == VID && i.pid == PID && i.usage_page == 0xFF01 && i.feature_len == 8)
}

pub struct Board {
    dev: hid::Feature,
}

impl Board {
    pub fn open(info: &hid::Info) -> Option<Self> {
        hid::Feature::open(&info.path).map(|dev| Self { dev })
    }

    pub fn set_mode(&self, mode: u8, brightness: u8, speed: u8) -> bool {
        self.dev.set(&[7, 0xFF, 0xFF, mode, brightness.min(4), speed.min(4), 0, 0])
    }

}

/// The light changes that show profile number `n`, each with how long it
/// holds (seconds); the device thread plays them between other work. The
/// light steps down through the brightness steps of `mode` itself (any
/// effect, not only steady: jumping from a lit effect straight into dark
/// looks like a blink), runs the board's own effect and hands straight
/// over to `mode` where the effect is fully lit.
///
/// Breaths (`wave` false): the board's breathing, which starts dark; it
/// goes dark `n` times and is left on the crest after the last one. The
/// music level can't do this: it is only on or off (8..200 all look the
/// same), so a software fade just snaps on. Stepping up from dark after the
/// last breath looked jerky (four coarse steps).
///
/// Wave: a band of light sweeps across the keys diagonally (the board's
/// mode 18), `n` passes; it is left when the band covers the whole board.
///
/// Leaving a lit effect costs one dimmer frame (a new mode blanks the board
/// for a moment, filmed at 30 fps); off (`mode` dark) it is left in the dark.
pub fn indicate_steps(n: usize, wave: bool, mode: (u8, u8, u8)) -> Vec<((u8, u8, u8), f32)> {
    let n = n.clamp(1, 9) as f32;
    let lit = mode.0 != 20 && mode.1 > 0;
    let (m, b, s) = (mode.0, mode.1.min(4), mode.2);
    let mut v = Vec::new();
    // Down through the mode's own brightness steps (0 is dark, so 1 is the
    // floor).
    if lit {
        v.extend((1..b).rev().map(|b| ((m, b, s), STEP)));
    }
    let bright = if lit { b } else { 4 };
    if wave {
        let hold = if lit { WAVE_FULL } else { WAVE_FIRST } + (n - 1.0) * WAVE_PASS;
        v.push(((18, bright, 4), hold));
    } else {
        let t = breath_period(BREATH_SPEED);
        // Crests come half a period after each dark point.
        let hold = if lit { (n - 1.0) * t + t / 2.0 } else { n * t };
        v.push(((2, bright, BREATH_SPEED), hold - 0.04));
    }
    v.push((mode, 0.0));
    v
}

/// One brightness step of a fade, seconds.
const STEP: f32 = 0.08;

/// Speed for the profile breaths (0..4).
const BREATH_SPEED: u8 = 3;

/// One breath of mode 2, seconds: 0.62 at speed 4, 1.23 at 3, 1.85 at 2
/// (filmed).
fn breath_period(speed: u8) -> f32 {
    0.6175 * (5 - speed.min(4)) as f32
}

/// Mode 18 at speed 4, filmed at 30 fps: the band covers the whole board
/// 0.43 s in, the first pass is over at 0.745 s, each next one takes 0.647 s.
const WAVE_FULL: f32 = 0.43;
const WAVE_FIRST: f32 = 0.745;
const WAVE_PASS: f32 = 0.647;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_step_round() {
        assert_eq!(step_mode(0, 1), 2);
        assert_eq!(step_mode(0, -1), 9);
        assert_eq!(step_mode(19, 1), 10);
        assert_eq!(step_mode(9, 1), 0);
        assert_eq!(step_mode(20, 1), 0);
        assert_eq!(step_mode(20, -1), 9);
    }
}
