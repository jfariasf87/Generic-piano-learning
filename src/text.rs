//! Every word the app shows, from the tables `lang/en.txt` and `lang/es.txt` (built into the program), and note names.
//! A key missing in the current language falls back to English, and one missing in English shows itself, so mistakes are seen.
use crate::model::KeySig;
use std::cell::Cell;
use std::collections::HashMap;
use std::fmt::{Display, Write};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Es,
}
impl Lang {
    pub fn all() -> [Lang; 2] {
        [Lang::En, Lang::Es]
    }
    pub fn code(self) -> &'static str {
        ["en", "es"][self as usize]
    }
    pub fn name(self) -> &'static str {
        ["English", "Español"][self as usize]
    }
    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::all().into_iter().find(|l| l.code() == code)
    }
    /// The language of Windows' own menus: Spanish if its primary language is Spanish, else English.
    pub fn system() -> Lang {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        const LANG_SPANISH: u16 = 0x0A;
        if unsafe { GetUserDefaultUILanguage() } & 0x3FF == LANG_SPANISH { Lang::Es } else { Lang::En }
    }
}

/// How notes are named: C D E (letters) or Do Re Mi. The octave number is the same in both: C4 = Do4 = middle C.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Names {
    Letters,
    Solfege,
}

static LANG: AtomicU8 = AtomicU8::new(0);
static NAMES: AtomicU8 = AtomicU8::new(0);
thread_local! {
    static LOCAL: Cell<Option<(Lang, Names)>> = const { Cell::new(None) };
}
/// From the settings, at start and after every change.
pub fn set(lang: Lang, names: Names) {
    LANG.store(lang as u8, Relaxed);
    NAMES.store(names as u8, Relaxed);
}
fn current() -> (Lang, Names) {
    LOCAL.get().unwrap_or_else(|| (Lang::all()[LANG.load(Relaxed) as usize], [Names::Letters, Names::Solfege][NAMES.load(Relaxed) as usize]))
}
pub fn lang() -> Lang {
    current().0
}
/// Runs `f` with this language and these names on this thread only (tests run side by side).
pub fn with<R>(lang: Lang, names: Names, f: impl FnOnce() -> R) -> R {
    let before = LOCAL.replace(Some((lang, names)));
    let r = f();
    LOCAL.set(before);
    r
}

type Table = HashMap<&'static str, &'static str>;
fn table(lang: Lang) -> &'static Table {
    static TABLES: OnceLock<[Table; 2]> = OnceLock::new();
    &TABLES.get_or_init(|| [parse(include_str!("../lang/en.txt")), parse(include_str!("../lang/es.txt"))])[lang as usize]
}
/// `key = text` lines; `#` starts a comment line.
fn parse(text: &'static str) -> Table {
    let lines = text.lines().map(str::trim).filter(|l| !l.starts_with('#'));
    lines.filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect()
}
fn get(key: &str) -> Option<&'static str> {
    table(lang()).get(key).or_else(|| table(Lang::En).get(key)).copied()
}

/// The text of `key`.
pub fn t(key: &'static str) -> &'static str {
    get(key).unwrap_or(key)
}
/// The text of `key` with its `{name}` placeholders filled in.
pub fn tf(key: &'static str, args: &[(&str, &dyn Display)]) -> String {
    fill(t(key), args)
}
/// `key.one` when `n` is 1, else `key.other`, filled in; `{n}` is `n`.
pub fn tn(key: &'static str, n: u32, args: &[(&str, &dyn Display)]) -> String {
    let key = format!("{key}.{}", if n == 1 { "one" } else { "other" });
    let all: Vec<(&str, &dyn Display)> = [("n", &n as &dyn Display)].into_iter().chain(args.iter().copied()).collect();
    fill(get(&key).unwrap_or(&key), &all)
}
fn fill(text: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        out += &rest[..i];
        rest = &rest[i + 1..];
        if let Some(r) = rest.strip_prefix('{') {
            out.push('{');
            rest = r;
            continue;
        }
        let end = rest.find('}').unwrap_or(rest.len());
        let name = &rest[..end];
        let _ = match args.iter().find(|a| a.0 == name) {
            Some(a) => write!(out, "{}", a.1),
            None => write!(out, "{{{name}}}"),
        };
        rest = &rest[(end + 1).min(rest.len())..];
    }
    out + rest
}

/// "A", "A and B", "A, B and C".
pub fn list<S: AsRef<str>>(items: &[S]) -> String {
    match items {
        [] => String::new(),
        [one] => one.as_ref().into(),
        [rest @ .., last] => {
            let rest = rest.iter().map(AsRef::as_ref).collect::<Vec<_>>().join(", ");
            tf("list.and", &[("rest", &rest), ("last", &last.as_ref())])
        }
    }
}

/// "C4", "B♭3", "Do♯" (`octave` false), spelled for the key signature as the score spells it.
pub fn note(key: u8, sig: KeySig, octave: bool) -> String {
    let (step, alter, oct) = crate::score::spell(key, sig);
    let mut s = step_name(step, alter);
    if octave {
        let _ = write!(s, "{oct}");
    }
    s
}
/// Step 0 = C ..= 6 = B, alteration -2 ..= 2.
pub fn step_name(step: u8, alter: i8) -> String {
    const LETTERS: [[&str; 7]; 2] = [["C", "D", "E", "F", "G", "A", "B"], ["Do", "Re", "Mi", "Fa", "Sol", "La", "Si"]];
    let sign = match alter {
        -2 => "𝄫",
        -1 => "♭",
        1 => "♯",
        2 => "𝄪",
        _ => "",
    };
    format!("{}{sign}", LETTERS[current().1 as usize][step as usize % 7])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const C: KeySig = KeySig { tick: 0, sharps: 0, minor: false };

    /// The program's source files outside test code, without comment lines: (path, code).
    fn sources() -> Vec<(String, String)> {
        let mut out = vec![];
        let mut dirs = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        while let Some(dir) = dirs.pop() {
            for path in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
                if path.is_dir() {
                    dirs.push(path);
                } else if path.file_name().is_some_and(|n| n != "tests.rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let code = text.split("#[cfg(test)]").next().unwrap().lines().filter(|l| !l.trim_start().starts_with("//"));
                    out.push((path.to_string_lossy().replace('\\', "/"), code.collect::<Vec<_>>().join("\n")));
                }
            }
        }
        out
    }
    /// Every string literal of the program, with the file it is in.
    fn literals() -> Vec<(String, String)> {
        let mut out = vec![];
        for (name, code) in sources() {
            for line in code.lines() {
                let mut parts = line.split(" // ").next().unwrap().split('"');
                parts.next();
                while let Some(lit) = parts.next() {
                    out.push((name.clone(), lit.to_string()));
                    parts.next();
                }
            }
        }
        out
    }
    /// The keys `t("..")`, `tf("..` and `tn("..` ask for (`tn` keys with ".one" and ".other").
    fn asked() -> BTreeSet<String> {
        let mut keys = BTreeSet::new();
        for (_, text) in sources() {
            for (call, plural) in [("t(\"", false), ("tf(\"", false), ("tn(\"", true)] {
                for (i, _) in text.match_indices(call) {
                    if text[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                        continue;
                    }
                    let key = text[i + call.len()..].split('"').next().unwrap();
                    if plural {
                        keys.extend([format!("{key}.one"), format!("{key}.other")]);
                    } else {
                        keys.insert(key.to_string());
                    }
                }
            }
        }
        keys
    }
    fn placeholders(text: &str) -> BTreeSet<String> {
        text.replace("{{", "").split('{').skip(1).filter_map(|p| Some(p.split_once('}')?.0.to_string())).collect()
    }

    #[test]
    fn every_line_is_an_entry_or_a_comment() {
        // `parse` skips what it cannot read and lets a repeated key win silently: both are mistakes in the file.
        for (name, text) in [("en.txt", include_str!("../lang/en.txt")), ("es.txt", include_str!("../lang/es.txt"))] {
            let mut seen = BTreeSet::new();
            for (i, line) in text.lines().enumerate().map(|(i, l)| (i + 1, l.trim())).filter(|(_, l)| !l.is_empty() && !l.starts_with('#')) {
                let (key, value) = line.split_once(" = ").unwrap_or_else(|| panic!("{name}:{i}: not `key = text`: {line}"));
                let shaped = !key.is_empty() && key.split('.').all(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
                assert!(shaped, "{name}:{i}: odd key `{key}`");
                assert!(!value.trim().is_empty(), "{name}:{i}: `{key}` has no text");
                assert_eq!(value.matches('{').count() - 2 * value.matches("{{").count(), value.matches('}').count(), "{name}:{i}: unpaired brace in `{key}`");
                assert!(seen.insert(key), "{name}:{i}: `{key}` is written twice");
            }
        }
    }
    #[test]
    fn tables_agree_with_the_code_and_each_other() {
        let (en, es) = (table(Lang::En), table(Lang::Es));
        let missing: Vec<_> = asked().into_iter().filter(|k| !en.contains_key(k.as_str())).collect();
        assert!(missing.is_empty(), "not in en.txt: {missing:?}");
        let en_keys: BTreeSet<_> = en.keys().collect();
        let es_keys: BTreeSet<_> = es.keys().collect();
        assert_eq!(en_keys.symmetric_difference(&es_keys).collect::<Vec<_>>(), Vec::<&&&str>::new());
        for (k, v) in en {
            assert_eq!(placeholders(v), placeholders(es[k]), "{k}");
            assert!(!v.is_empty() && !es[k].is_empty(), "{k}");
        }
        // A key is in use if the source names it, whole or as the stem of a plural.
        let lits: BTreeSet<String> = literals().into_iter().map(|l| l.1).collect();
        let unused: Vec<_> = en.keys().filter(|k| !lits.contains(**k) && !k.rsplit_once('.').is_some_and(|(stem, n)| ["one", "other"].contains(&n) && lits.contains(stem))).collect();
        // Keys kept in tables (`t(NAMES[i])`) are checked here: every literal shaped like a key must be one.
        let shaped = |l: &str| l.contains('.') && l.split('.').all(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'));
        let file = |l: &str| ["txt", "tmp", "bad", "mid", "midi", "png", "sf2"].iter().any(|e| l.ends_with(&format!(".{e}")));
        let stem = |l: &str| en.contains_key(format!("{l}.one").as_str());
        let wrong: Vec<_> = lits.iter().filter(|l| shaped(l) && !file(l) && !en.contains_key(l.as_str()) && !stem(l)).collect();
        assert!(wrong.is_empty(), "not in en.txt: {wrong:?}");
        assert!(unused.is_empty(), "unused keys: {unused:?}");
    }
    #[test]
    fn no_words_left_in_the_interface_code() {
        const ALLOWED: [&str; 2] = ["Generic Piano Learning", "Segoe UI"];
        let en = table(Lang::En);
        let words = |lit: &str| {
            let mut plain = String::new();
            let mut depth = 0;
            for c in lit.chars() {
                match c {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ if depth == 0 => plain.push(c),
                    _ => {}
                }
            }
            let words: Vec<String> = plain.split(|c: char| !c.is_alphabetic()).filter(|w| w.chars().count() > 1).map(String::from).collect();
            !words.is_empty() && (plain.contains(' ') || words.iter().any(|w| w.starts_with(char::is_uppercase)))
        };
        let left: Vec<_> = literals()
            .into_iter()
            .filter(|(file, lit)| file.contains("/src/ui/") && !en.contains_key(lit.as_str()) && !ALLOWED.contains(&lit.as_str()) && words(lit))
            .collect();
        assert!(left.is_empty(), "{left:#?}");
    }
    #[test]
    fn lookups_fill_and_fall_back() {
        assert_eq!(fill("{a} of {b} {{x} {c}", &[("a", &1), ("b", &"two")]), "1 of two {x} {c}");
        with(Lang::Es, Names::Solfege, || {
            assert_eq!(t("no.such.key"), "no.such.key");
            assert_eq!(tn("review.right", 3, &[("right", &1)]), "1 de 3 notas correctas.");
            assert_eq!(lang(), Lang::Es);
        });
        with(Lang::En, Names::Letters, || assert_eq!(tn("review.right", 1, &[("right", &0)]), "0 of 1 note right."));
        assert_eq!(Lang::from_code("es"), Some(Lang::Es));
        with(Lang::Es, Names::Solfege, || assert_eq!([list(&["Do4"]), list(&["Do4", "Mi4", "Sol4"])], ["Do4", "Do4, Mi4 y Sol4"]));
    }
    #[test]
    fn note_names() {
        let f = KeySig { tick: 0, sharps: -1, minor: false };
        let gsharp_minor = KeySig { tick: 0, sharps: 5, minor: true };
        with(Lang::En, Names::Letters, || {
            assert_eq!([note(60, C, true), note(58, f, true), note(66, C, false), note(21, C, true), note(108, C, true)], ["C4", "B♭3", "F♯", "A0", "C8"]);
            assert_eq!(note(67, gsharp_minor, true), "F𝄪4"); // the raised seventh of G sharp minor
        });
        with(Lang::Es, Names::Solfege, || {
            assert_eq!([note(60, C, true), note(58, f, true), note(66, C, false), note(67, C, true)], ["Do4", "Si♭3", "Fa♯", "Sol4"]);
        });
        // the choice of names does not follow the language
        with(Lang::Es, Names::Letters, || assert_eq!(note(60, C, true), "C4"));
    }
}
