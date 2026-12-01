//! An approximation of `String#localeCompare` (ICU root collation) for the
//! sorts Node did with it: ignorable controls, then whitespace < punctuation <
//! symbols < digits < letters; letters compared without accents and case
//! first, then accents, then lowercase before uppercase.

use std::cmp::Ordering;

/// CLDR root order of the ASCII punctuation and symbols.
const PUNCTUATION: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

/// Base letters of U+00C0..=U+00FF ('*' = not a letter).
const LATIN1: &str = "AAAAAAACEEEEIIIIDNOOOOO*OUUUUY*saaaaaaaceeeeiiiidnooooo*ouuuuy*y";
/// Base letters of U+0100..=U+017F.
const LATIN_EXT_A: &str = concat!(
    "AaAaAa", "CcCcCcCc", "DdDd", "EeEeEeEeEe", "GgGgGgGg", "HhHh", "IiIiIiIiIi", "Ii", "Jj", "Kkk", "LlLlLlLlLl",
    "NnNnNnnNn", "OoOoOo", "Oo", "RrRrRr", "SsSsSsSs", "TtTtTt", "UuUuUuUuUuUu", "Ww", "YyY", "ZzZzZz", "s"
);

fn is_js_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}')
}

fn base_letter(c: char) -> Option<char> {
    let code = c as u32;
    let table = match code {
        0xC0..=0xFF => (LATIN1, 0xC0),
        0x100..=0x17F => (LATIN_EXT_A, 0x100),
        _ => return None,
    };
    table.0.chars().nth((code - table.1) as usize).filter(|b| *b != '*')
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Weights {
    primary: Vec<(u8, u32)>,
    secondary: Vec<u32>,
    tertiary: Vec<u8>,
}

fn weights(s: &str) -> Weights {
    let mut w = Weights { primary: vec![], secondary: vec![], tertiary: vec![] };
    for c in s.chars() {
        let (class, weight, accent) = if c.is_control() && !matches!(c, '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r') {
            continue;
        } else if is_js_space(c) {
            (1, c as u32, 0)
        } else if let Some(i) = PUNCTUATION.find(c) {
            (2, i as u32, 0)
        } else if c.is_ascii_digit() {
            (4, c as u32, 0)
        } else if c.is_ascii_alphabetic() {
            (5, c.to_ascii_lowercase() as u32, 0)
        } else if let Some(base) = base_letter(c) {
            (5, base.to_ascii_lowercase() as u32, c as u32)
        } else if c.is_alphabetic() {
            let lower = c.to_lowercase().next().unwrap_or(c);
            (5, 0x10000 + lower as u32, 0)
        } else if c.is_numeric() {
            (4, 0x10000 + c as u32, 0)
        } else {
            (3, c as u32, 0)
        };
        w.primary.push((class, weight));
        w.secondary.push(accent);
        w.tertiary.push(u8::from(c.is_uppercase()));
    }
    w
}

pub fn locale_compare(a: &str, b: &str) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    weights(a).cmp(&weights(b)).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_like_icu_for_common_text() {
        let mut v = vec!["user:2", "User:1", "user_1", "user1", "éa", "eb", "Ea", "ea", "10", "9", " x", "z"];
        v.sort_by(|a, b| locale_compare(a, b));
        assert_eq!(v, [" x", "10", "9", "ea", "Ea", "éa", "eb", "user_1", "User:1", "user:2", "user1", "z"]);
        assert_eq!(locale_compare("a", "a"), Ordering::Equal);
        assert_eq!(locale_compare("a", "ab"), Ordering::Less);
    }
}
