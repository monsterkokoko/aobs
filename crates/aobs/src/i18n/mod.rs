//! Interface languages: Russian (the source), English and Ukrainian.
//!
//! The Russian text is the key, as in gettext: code says `tr("Скрывать окна")`
//! and gets the line in the current language. Text with numbers or names in
//! it goes through `tf!("Заряд {}%", pct)`: `{}` takes the arguments in order,
//! a translation may say `{0}`, `{1}` to put them in another order.
//!
//! The translations live in tables of `[ru, en, uk]`, one file per part of
//! the interface (`settings.rs`, `devices.rs`, `keys.rs`, `media.rs`, `agents.rs`). A line missing from them
//! shows in Russian; the `every_line_translated` test finds such lines, and
//! Russian literals that aren't interface text carry `// no-i18n`.
//!
//! The same Russian word meaning two things gets a context after `##`:
//! `tr("Нет##none")` is «Нет» in Russian and its own row in the tables
//! ("None"), apart from the agents' «Нет» button ("Deny").

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::OnceLock;

mod agents;
mod devices;
mod keys;
mod media;
mod settings;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Ru = 0,
    En = 1,
    Uk = 2,
}

pub const ALL: [Lang; 3] = [Lang::En, Lang::Uk, Lang::Ru];

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::Ru => "ru",
            Lang::En => "en",
            Lang::Uk => "uk",
        }
    }

    pub fn from_code(s: &str) -> Option<Lang> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ru" => Some(Lang::Ru),
            "en" => Some(Lang::En),
            "uk" | "ua" => Some(Lang::Uk),
            _ => None,
        }
    }

    /// The language's own name, as the picker shows it.
    pub fn name(self) -> &'static str {
        match self {
            Lang::Ru => "Русский",     // no-i18n
            Lang::En => "English",
            Lang::Uk => "Українська", // no-i18n
        }
    }
}

static LANG: AtomicU8 = AtomicU8::new(Lang::Ru as u8);
static FORCED: AtomicBool = AtomicBool::new(false);

/// At start: the config's language (`code`), or `--lang xx` from the
/// command line, which then holds over the config (renders, tests).
pub fn init(code: &str) {
    apply(code);
    if let Some(l) = std::env::args().skip_while(|a| a != "--lang").nth(1).and_then(|c| Lang::from_code(&c)) {
        set(l);
        FORCED.store(true, Ordering::Relaxed);
    }
}

/// `--lang` was given: the config's language doesn't apply.
pub fn forced() -> bool {
    FORCED.load(Ordering::Relaxed)
}

pub fn get() -> Lang {
    match LANG.load(Ordering::Relaxed) {
        1 => Lang::En,
        2 => Lang::Uk,
        _ => Lang::Ru,
    }
}

pub fn set(l: Lang) {
    LANG.store(l as u8, Ordering::Relaxed);
}

/// The config's `lang`: a code, or "" for Windows' own display language.
pub fn apply(code: &str) {
    set(Lang::from_code(code).unwrap_or_else(system));
}

/// Windows' display language: Ukrainian → Ukrainian; Russian and the
/// languages whose speakers mostly read Russian → Russian; else English.
pub fn system() -> Lang {
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    match id & 0x3ff {
        0x22 => Lang::Uk,
        0x19 | 0x23 | 0x3f | 0x40 | 0x43 | 0x28 | 0x42 | 0x2c | 0x37 | 0x2b => Lang::Ru, // ru be kk ky uz tg tk az ka hy
        _ => Lang::En,
    }
}

/// Every table, in one list.
fn tables() -> [&'static [[&'static str; 3]]; 5] {
    [settings::T, devices::T, keys::T, media::T, agents::T]
}

fn index() -> &'static HashMap<&'static str, [&'static str; 3]> {
    static I: OnceLock<HashMap<&'static str, [&'static str; 3]>> = OnceLock::new();
    I.get_or_init(|| {
        let mut m = HashMap::new();
        for t in tables() {
            for row in t {
                m.entry(row[0]).or_insert(*row);
            }
        }
        m
    })
}

/// `ru` in the current language (itself when untranslated).
pub fn tr<'a>(ru: &'a str) -> &'a str {
    in_lang(get(), ru)
}

pub fn in_lang<'a>(l: Lang, ru: &'a str) -> &'a str {
    if l != Lang::Ru {
        if let Some(row) = index().get(ru) {
            if !row[l as usize].is_empty() {
                return row[l as usize];
            }
        }
    }
    bare(ru)
}

/// The Russian without its `##context`.
fn bare(ru: &str) -> &str {
    ru.find("##").map_or(ru, |i| &ru[..i])
}

/// Put `args` into `{}` (in order) and `{0}`, `{1}`… (by number).
pub fn fmt(template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut next = 0;
    let mut it = template.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        match c {
            '{' if matches!(it.peek(), Some((_, '{'))) => {
                it.next();
                out.push('{');
            }
            '}' if matches!(it.peek(), Some((_, '}'))) => {
                it.next();
                out.push('}');
            }
            '{' => {
                let rest = &template[i + 1..];
                match rest.find('}') {
                    Some(end) if rest[..end].chars().all(|c| c.is_ascii_digit()) => {
                        let k = if end == 0 {
                            next += 1;
                            next - 1
                        } else {
                            rest[..end].parse().unwrap_or(usize::MAX)
                        };
                        if let Some(a) = args.get(k) {
                            use std::fmt::Write;
                            let _ = write!(out, "{a}");
                        }
                        for _ in 0..=end {
                            it.next();
                        }
                    }
                    _ => out.push('{'),
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// `tf!("Заряд {}%", pct)`: the line in the current language with the
/// arguments put in.
#[macro_export]
macro_rules! tf {
    ($s:literal $(, $a:expr)* $(,)?) => {
        $crate::i18n::fmt($crate::i18n::tr($s), &[$(&$a as &dyn ::std::fmt::Display),*])
    };
}

/// A name in quotes: «name» in Russian and Ukrainian, “name” in English.
pub fn quoted(s: &str) -> String {
    match get() {
        Lang::En => format!("“{s}”"),
        _ => format!("«{s}»"),
    }
}

/// The word for `n` things, given in Russian: 1 окно, 2 окна, 5 окон.
/// Ukrainian counts the same way; English has one and the rest.
pub fn plural<'a>(n: usize, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    match get() {
        Lang::En => {
            if n == 1 {
                tr(one)
            } else {
                tr(many)
            }
        }
        l => in_lang(l, slavic(n, one, few, many)),
    }
}

fn slavic<'a>(n: usize, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let (m10, m100) = (n % 10, n % 100);
    if m10 == 1 && m100 != 11 {
        one
    } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
        few
    } else {
        many
    }
}

#[cfg(test)]
mod tests;
