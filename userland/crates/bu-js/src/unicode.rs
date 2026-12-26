//! Properties, cases, and normal forms of characters.
use crate::{
    regexp::CharSet,
    string::{Builder, JsStr},
    tables::{CANONICAL, CLASSES, COMPATIBLE, FOLDS, PAIRS},
};
use std::{cmp::Ordering, sync::OnceLock};

fn has(cell: &'static OnceLock<CharSet>, name: &str, c: u32) -> bool {
    let set = cell.get_or_init(|| CharSet::named(name).unwrap_or_default());
    set.has(c)
}
pub fn is_id_start(c: u32) -> bool {
    static SET: OnceLock<CharSet> = OnceLock::new();
    has(&SET, "ID_Start", c)
}
pub fn is_id_continue(c: u32) -> bool {
    static SET: OnceLock<CharSet> = OnceLock::new();
    has(&SET, "ID_Continue", c)
}

/// Change the parts of a string that are text. A surrogate that is alone stays as it is.
fn change(s: &JsStr, f: impl Fn(&str) -> String) -> JsStr {
    let mut out = Builder::new();
    let mut text = String::new();
    for c in s.code_points() {
        match char::from_u32(c) {
            Some(c) => text.push(c),
            None => {
                out.text(&f(&text));
                text.clear();
                out.point(c);
            }
        }
    }
    out.text(&f(&text));
    out.finish()
}
pub fn to_upper(s: &JsStr) -> JsStr {
    if let Some(text) = s.ascii() {
        return text.to_ascii_uppercase().into();
    }
    change(s, str::to_uppercase)
}
pub fn to_lower(s: &JsStr) -> JsStr {
    if let Some(text) = s.ascii() {
        return text.to_ascii_lowercase().into();
    }
    change(s, str::to_lowercase)
}

// Characters that differ by case alone.

fn entry(c: u32) -> Option<&'static (u32, u32, u32)> {
    let at = FOLDS.binary_search_by_key(&c, |x| x.0).ok()?;
    Some(&FOLDS[at])
}
/// Simple case folding.
pub fn fold(c: u32) -> u32 {
    match c {
        0..128 => u32::from((c as u8).to_ascii_lowercase()),
        _ => entry(c).map_or(c, |x| x.2),
    }
}
/// The one character that stands for all that differ from it only by case: with `u` or `v`
/// by simple folding, and without by the capital, if that is one unit (section 22.2.2.7.3).
pub fn canonical(c: u32, unicode: bool) -> u32 {
    if unicode {
        return fold(c);
    }
    if c < 128 {
        return u32::from((c as u8).to_ascii_uppercase());
    }
    let Some(ch) = char::from_u32(c) else {
        return c;
    };
    let mut upper = ch.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(u), None) if (128..0x10000).contains(&(u as u32)) => u as u32,
        _ => c,
    }
}
/// Every other character that is the same but for its case.
pub fn same(c: u32, unicode: bool, f: &mut dyn FnMut(u32)) {
    let mut next = entry(c).map_or(c, |x| x.1);
    if next == c {
        return;
    }
    let one = canonical(c, unicode);
    while next != c {
        if canonical(next, unicode) == one {
            f(next);
        }
        next = entry(next).map_or(c, |x| x.1);
    }
}

// Normal forms (Unicode Standard Annex 15).

const SYLLABLES: std::ops::Range<u32> = 0xAC00..0xD7A4;
/// The combining class of a character.
fn class(c: u32) -> u8 {
    match CLASSES.binary_search_by_key(&c, |x| x.0) {
        Ok(at) if c >= 0x300 => CLASSES[at].1,
        _ => 0,
    }
}
fn decompose(c: u32, compatible: bool, out: &mut Vec<u32>) {
    if c < 0xA0 {
        return out.push(c);
    }
    if SYLLABLES.contains(&c) {
        // Section 3.12 of the Unicode Standard: a first letter, a vowel, and a last letter.
        let i = c - SYLLABLES.start;
        out.extend([0x1100 + i / 588, 0x1161 + i % 588 / 28]);
        if i % 28 != 0 {
            out.push(0x11A7 + i % 28);
        }
        return;
    }
    let find = |table: &'static [(u32, &'static [u32])]| {
        let at = table.binary_search_by_key(&c, |x| x.0).ok()?;
        Some(table[at].1)
    };
    let found = if compatible { find(COMPATIBLE) } else { None };
    match found.or_else(|| find(CANONICAL)) {
        Some(parts) => out.extend(parts),
        None => out.push(c),
    }
}
/// Put marks that can change places into the order of their classes.
fn order(text: &mut [u32]) {
    let mut start = 0;
    while start < text.len() {
        let marks = text[start..].iter().take_while(|c| class(**c) != 0).count();
        text[start..start + marks].sort_by_key(|c| class(*c));
        start += marks + 1;
    }
}
fn pair(a: u32, b: u32) -> Option<u32> {
    if (0x1100..0x1113).contains(&a) && (0x1161..0x1176).contains(&b) {
        return Some(SYLLABLES.start + ((a - 0x1100) * 21 + b - 0x1161) * 28);
    }
    let open = SYLLABLES.contains(&a) && (a - SYLLABLES.start) % 28 == 0;
    if open && (0x11A8..0x11C3).contains(&b) {
        return Some(a + b - 0x11A7);
    }
    let at = PAIRS.binary_search_by_key(&(a, b), |x| (x.0, x.1)).ok()?;
    Some(PAIRS[at].2)
}
fn compose(text: Vec<u32>) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::with_capacity(text.len());
    // The last character that others can join, and the class of the one before.
    let mut base = None;
    let mut last = 0;
    for c in text {
        let now = class(c);
        if let Some(at) = base {
            let next_to_it = at + 1 == out.len();
            if next_to_it || last < now && last != 0 {
                if let Some(one) = pair(out[at], c) {
                    out[at] = one;
                    continue;
                }
            }
        }
        if now == 0 {
            base = Some(out.len());
        }
        last = now;
        out.push(c);
    }
    out
}
pub fn normalize(s: &JsStr, composes: bool, compatible: bool) -> JsStr {
    if s.ascii().is_some() {
        return s.clone();
    }
    let mut text = vec![];
    s.code_points()
        .for_each(|c| decompose(c, compatible, &mut text));
    order(&mut text);
    if composes {
        text = compose(text);
    }
    let mut out = Builder::new();
    text.iter().for_each(|c| out.point(*c));
    out.finish()
}

/// Compare for a person to read: letters first, then their marks, then their case, with the
/// small letter first. Texts that mean the same characters are equal.
pub fn compare(a: &JsStr, b: &JsStr) -> Ordering {
    let parts = |s: &JsStr| {
        let mut text = vec![];
        s.code_points().for_each(|c| decompose(c, false, &mut text));
        order(&mut text);
        text
    };
    let (a, b) = (parts(a), parts(b));
    /// Spaces and signs come before digits, and those before letters.
    fn weight(c: u32) -> (u8, u32) {
        let c = fold(c);
        let kind = match char::from_u32(c) {
            Some(ch) if ch.is_whitespace() => 0,
            Some(ch) if ch.is_numeric() => 2,
            Some(ch) if ch.is_alphabetic() => 3,
            _ => 1,
        };
        (kind, c)
    }
    let letters = |s: &[u32]| -> Vec<(u8, u32)> {
        let letters = s.iter().filter(|c| class(**c) == 0);
        letters.map(|c| weight(*c)).collect()
    };
    let marks = |s: &[u32]| -> Vec<u32> { s.iter().map(|c| fold(*c)).collect() };
    // The small letter is the one that is its own fold.
    let cases = |s: &[u32]| -> Vec<bool> { s.iter().map(|c| fold(*c) != *c).collect() };
    letters(&a)
        .cmp(&letters(&b))
        .then_with(|| marks(&a).cmp(&marks(&b)))
        .then_with(|| cases(&a).cmp(&cases(&b)))
        .then_with(|| a.cmp(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_forms() {
        let form = |s: &str, c, k| normalize(&s.into(), c, k).to_text();
        assert_eq!(form("\u{1E9B}\u{323}", true, false), "\u{1E9B}\u{323}");
        assert_eq!(
            form("\u{1E9B}\u{323}", false, false),
            "\u{17F}\u{323}\u{307}"
        );
        assert_eq!(form("\u{1E9B}\u{323}", true, true), "\u{1E69}");
        assert_eq!(form("\u{1E9B}\u{323}", false, true), "s\u{323}\u{307}");
        assert_eq!(
            form("\u{D55C}\u{AE00}", false, false),
            "\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}"
        );
        assert_eq!(form("\u{1112}\u{1161}\u{11AB}", true, false), "\u{D55C}");
        assert_eq!(form("\u{958}", true, false), "\u{915}\u{93C}");
        assert_eq!(
            form("a\u{315}\u{300}\u{5AE}\u{300}b", true, false),
            "\u{E0}\u{5AE}\u{300}\u{315}b"
        );
    }
    #[test]
    fn order_for_people() {
        let mut words = ["b", "A", "\u{E9}", "a", "e", "f", "E", "10", " x"];
        words.sort_by(|a, b| compare(&(*a).into(), &(*b).into()));
        assert_eq!(words, [" x", "10", "a", "A", "b", "e", "E", "\u{E9}", "f"]);
        assert_eq!(
            compare(&"\u{E9}".into(), &"e\u{301}".into()),
            Ordering::Equal
        );
    }
}
