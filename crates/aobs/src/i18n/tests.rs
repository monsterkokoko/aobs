//! Every Russian line of the interface has its English and Ukrainian, with
//! the same `{}` in them; every table line is still used.

use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn cyrillic(s: &str) -> bool {
    s.chars().any(|c| ('\u{400}'..='\u{4ff}').contains(&c))
}

/// String literals of a Rust file: (value, first line, last line).
fn literals(src: &str) -> Vec<(String, usize, usize)> {
    let b: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    let at = |i: usize| b.get(i).copied().unwrap_or('\0');
    while i < b.len() {
        let c = b[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c == '/' && at(i + 1) == '/' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && at(i + 1) == '*' {
            let mut depth = 0;
            loop {
                if i >= b.len() {
                    break;
                }
                if b[i] == '/' && at(i + 1) == '*' {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && at(i + 1) == '/' {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if b[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
            }
        } else if c == '\'' {
            // A char literal ('"', '\'', 'x') or a lifetime ('a).
            if at(i + 1) == '\\' {
                i += 2;
                while i < b.len() && b[i] != '\'' {
                    i += 1;
                }
                i += 1;
            } else if at(i + 2) == '\'' {
                i += 3;
            } else {
                i += 1;
            }
        } else if (c == 'r' || (c == 'b' && at(i + 1) == 'r')) && !ident(at(i.wrapping_sub(1))) && {
            let mut j = i + if c == 'b' { 2 } else { 1 };
            while at(j) == '#' {
                j += 1;
            }
            at(j) == '"'
        } {
            i += if c == 'b' { 2 } else { 1 };
            let mut hashes = 0;
            while b[i] == '#' {
                hashes += 1;
                i += 1;
            }
            i += 1;
            let start = line;
            let mut s = String::new();
            loop {
                if i >= b.len() {
                    break;
                }
                if b[i] == '"' && (1..=hashes).all(|k| at(i + k) == '#') {
                    i += 1 + hashes;
                    break;
                }
                if b[i] == '\n' {
                    line += 1;
                }
                s.push(b[i]);
                i += 1;
            }
            out.push((s, start, line));
        } else if c == '"' {
            i += 1;
            let start = line;
            let mut s = String::new();
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    i += 1;
                    match at(i) {
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        'r' => s.push('\r'),
                        '0' => s.push('\0'),
                        '\\' => s.push('\\'),
                        '"' => s.push('"'),
                        '\'' => s.push('\''),
                        'x' => {
                            let h: String = b[i + 1..i + 3].iter().collect();
                            s.push(u8::from_str_radix(&h, 16).unwrap() as char);
                            i += 2;
                        }
                        'u' => {
                            let end = (i..b.len()).find(|&k| b[k] == '}').unwrap();
                            let h: String = b[i + 2..end].iter().collect();
                            s.push(char::from_u32(u32::from_str_radix(&h, 16).unwrap()).unwrap());
                            i = end;
                        }
                        '\n' | '\r' => {
                            while i < b.len() && b[i].is_whitespace() {
                                if b[i] == '\n' {
                                    line += 1;
                                }
                                i += 1;
                            }
                            continue;
                        }
                        o => s.push(o),
                    }
                    i += 1;
                } else {
                    if b[i] == '\n' {
                        line += 1;
                    }
                    s.push(b[i]);
                    i += 1;
                }
            }
            i += 1;
            out.push((s, start, line));
        } else {
            i += 1;
        }
    }
    out
}

fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().unwrap() != "i18n" {
                sources(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Russian interface lines in the code: line → where it is.
fn used() -> BTreeMap<String, String> {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let mut m = BTreeMap::new();
    for f in files {
        let src = std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n");
        let lines: Vec<&str> = src.lines().collect();
        for (s, a, z) in literals(&src) {
            if !cyrillic(&s) {
                continue;
            }
            let skip = (a..=z).any(|l| lines.get(l - 1).is_some_and(|t| t.contains("no-i18n")));
            if !skip {
                let name = f.file_name().unwrap().to_string_lossy().to_string();
                m.entry(s).or_insert(format!("{name}:{a}"));
            }
        }
    }
    m
}

/// The `{…}` slots of a line, as the set of argument numbers they take.
fn slots(s: &str) -> BTreeSet<usize> {
    let mut set = BTreeSet::new();
    let mut next = 0;
    let s = s.replace("{{", "").replace("}}", "");
    let mut rest = s.as_str();
    while let Some(a) = rest.find('{') {
        let Some(z) = rest[a..].find('}') else { break };
        let inner = &rest[a + 1..a + z];
        if inner.is_empty() {
            set.insert(next);
            next += 1;
        } else if let Ok(k) = inner.parse() {
            set.insert(k);
        }
        rest = &rest[a + z + 1..];
    }
    set
}

#[test]
fn every_line_translated() {
    let used = used();
    let mut problems = Vec::new();
    let mut seen: HashMap<&str, [&str; 3]> = HashMap::new();
    for t in tables() {
        for row in t {
            if let Some(prev) = seen.insert(row[0], *row) {
                if prev != *row {
                    problems.push(format!("two different translations of {:?}", row[0]));
                }
            }
            for (k, l) in [(1, "en"), (2, "uk")] {
                if row[k].trim().is_empty() {
                    problems.push(format!("no {l} for {:?}", row[0]));
                } else if row[k].contains("##") {
                    problems.push(format!("{l} keeps a ##context: {:?}", row[k]));
                } else if slots(row[k]) != slots(row[0]) {
                    problems.push(format!("{l} has other {{}} than {:?}: {:?}", row[0], row[k]));
                }
            }
            if !used.contains_key(row[0]) {
                problems.push(format!("not in the code any more: {:?}", row[0]));
            }
        }
    }
    for (s, at) in &used {
        if !seen.contains_key(s.as_str()) {
            problems.push(format!("untranslated ({at}): {s:?}"));
        }
    }
    assert!(problems.is_empty(), "{} problems:\n{}", problems.len(), problems.join("\n"));
}

#[test]
fn formats() {
    assert_eq!(fmt("Заряд {}% · {}", &[&5, &"x"]), "Заряд 5% · x");
    assert_eq!(fmt("{1} then {0}", &[&"a", &"b"]), "b then a");
    assert_eq!(fmt("{{}} {}", &[&1]), "{} 1");
    assert_eq!(slots("{} и {}"), slots("{1} and {0}"));
    assert_eq!(in_lang(Lang::Ru, "Нет##none"), "Нет");
}

#[test]
fn plurals() {
    set(Lang::Ru);
    assert_eq!(slavic(21, "a", "b", "c"), "a");
    assert_eq!(slavic(12, "a", "b", "c"), "c");
    assert_eq!(slavic(23, "a", "b", "c"), "b");
}
