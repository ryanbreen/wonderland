//! Vim's classes of characters, which bound its words: blanks (0), punctuation (1), word
//! characters (2), emoji (3), and a class for each script that is written without spaces.
//! Vim 9.1 gave them with its `charclass()` function. Each entry starts a range of code
//! points that ends where the next one starts.

use std::cell::Cell;

/// One bit for each of the first 256 characters.
pub(crate) type Set = [u64; 4];

thread_local! {
    /// What iskeyword makes of the first 256 characters, if it is not what it is at first.
    static WORDS: Cell<Option<Set>> = const { Cell::new(None) };
}

thread_local! {
    /// The same of isfname.
    static FILES: Cell<Option<Set>> = const { Cell::new(None) };
}

thread_local! {
    /// Whether a dash is a part of words, as the option lisp has it.
    static DASH: Cell<bool> = const { Cell::new(false) };
}
/// Take a dash for a part of words, or not.
pub(crate) fn set_dash(on: bool) {
    DASH.set(on);
}

/// The characters that a value of iskeyword names: Vim's reference manual, isfname. None if
/// a part of it means nothing.
pub(crate) fn words(value: &[u8]) -> Option<Set> {
    let mut set = Set::default();
    let mut rest = value;
    let mut put = |c: u8, on: bool| {
        let bit = 1 << (c % 64);
        let part = &mut set[usize::from(c / 64)];
        *part = if on { *part | bit } else { *part & !bit };
    };
    // A character, or its number.
    let one = |rest: &mut &[u8]| {
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 {
            let (number, tail) = rest.split_at(digits);
            *rest = tail;
            return std::str::from_utf8(number).ok()?.parse::<u8>().ok();
        }
        let (&b, tail) = rest.split_first()?;
        *rest = tail;
        Some(b)
    };
    while !rest.is_empty() {
        let on = rest.len() == 1 || rest[0] != b'^';
        if !on {
            rest = &rest[1..];
        }
        let letters = rest[0] == b'@' && !rest[1..].starts_with(b"-");
        let low = one(&mut rest)?;
        let high = match rest {
            [b'-', tail @ ..] if !tail.is_empty() => {
                rest = tail;
                one(&mut rest)?
            }
            _ => low,
        };
        if low > high {
            return None;
        }
        if letters {
            let more = [0xb5].into_iter().chain(0xc0..=0xff);
            (b'A'..=b'Z')
                .chain(b'a'..=b'z')
                .chain(more)
                .for_each(|c| put(c, on));
        } else {
            (low..=high).for_each(|c| put(c, on));
        }
        rest = match rest {
            [] => rest,
            [b',', tail @ ..] if !tail.is_empty() => tail,
            _ => return None,
        };
    }
    Some(set)
}
/// Use a set of characters of words from now on. Returns the one before.
pub(crate) fn swap_words(set: Option<Set>) -> Option<Set> {
    WORDS.replace(set)
}
/// Use a value of iskeyword from now on.
pub(crate) fn set_words(value: &[u8]) {
    WORDS.set(words(value));
}
/// Use a value of isfname from now on.
pub(crate) fn set_files(value: &[u8]) {
    FILES.set(words(value));
}
/// Whether a character can be in the name of a file in a text: Vim's reference manual,
/// options.txt, isfname.
pub fn in_name(b: &u8) -> bool {
    match FILES.get() {
        _ if !b.is_ascii() => true,
        Some(set) => set[usize::from(b / 64)] >> (b % 64) & 1 == 1,
        None => b.is_ascii_alphanumeric() || b"/.-_+,#$%~=".contains(b),
    }
}
/// Whether a byte is a character of a word, or a part of one that ASCII does not have.
pub fn is_word(b: u8) -> bool {
    !b.is_ascii() || class(b.into()) == 2
}

/// The class of a character.
pub fn class(c: char) -> u16 {
    if c == '-' && DASH.get() {
        return 2;
    }
    if let Some(set) = WORDS.get().filter(|_| u32::from(c) < 256) {
        let c = u32::from(c);
        return match set[c as usize / 64] >> (c % 64) & 1 {
            _ if matches!(c, 9 | 0x20 | 0xa0) => 0,
            1 => 2,
            _ => 1,
        };
    }
    let next = STARTS.partition_point(|&(start, _)| start <= u32::from(c));
    next.checked_sub(1).map_or(1, |at| STARTS[at].1)
}

#[rustfmt::skip]
const STARTS: &[(u32, u16)] = &[
    (0x1, 1), (0x9, 0), (0xa, 1), (0x20, 0), (0x21, 1), (0x30, 2), (0x3a, 1), (0x41, 2), (0x5b, 1),
    (0x5f, 2), (0x60, 1), (0x61, 2), (0x7b, 1), (0xa0, 0), (0xa1, 1), (0xb5, 2), (0xb6, 1), (0xc0,
    2), (0x37e, 1), (0x37f, 2), (0x387, 1), (0x388, 2), (0x55a, 1), (0x560, 2), (0x589, 1), (0x58a,
    2), (0x5be, 1), (0x5bf, 2), (0x5c0, 1), (0x5c1, 2), (0x5c3, 1), (0x5c4, 2), (0x5f3, 1), (0x5f5,
    2), (0x60c, 1), (0x60d, 2), (0x61b, 1), (0x61c, 2), (0x61f, 1), (0x620, 2), (0x66a, 1), (0x66e,
    2), (0x6d4, 1), (0x6d5, 2), (0x700, 1), (0x70e, 2), (0x964, 1), (0x966, 2), (0x970, 1), (0x971,
    2), (0xdf4, 1), (0xdf5, 2), (0xe4f, 1), (0xe50, 2), (0xe5a, 1), (0xe5c, 2), (0xf04, 1), (0xf13,
    2), (0xf3a, 1), (0xf3e, 2), (0xf85, 1), (0xf86, 2), (0x104a, 1), (0x1050, 2), (0x10fb, 1),
    (0x10fc, 2), (0x1361, 1), (0x1369, 2), (0x166d, 1), (0x166f, 2), (0x1680, 0), (0x1681, 2),
    (0x169b, 1), (0x169d, 2), (0x16eb, 1), (0x16ee, 2), (0x1735, 1), (0x1737, 2), (0x17d4, 1),
    (0x17dd, 2), (0x1800, 1), (0x180b, 2), (0x2000, 0), (0x200c, 1), (0x2028, 0), (0x202a, 1),
    (0x202f, 0), (0x2030, 1), (0x203c, 3), (0x203d, 1), (0x2049, 3), (0x204a, 1), (0x205f, 0),
    (0x2060, 1), (0x2122, 3), (0x2123, 1), (0x2139, 3), (0x213a, 1), (0x2194, 3), (0x219a, 1),
    (0x21a9, 3), (0x21ab, 1), (0x231a, 3), (0x231c, 1), (0x2328, 3), (0x2329, 1), (0x23cf, 3),
    (0x23d0, 1), (0x23e9, 3), (0x23f4, 1), (0x23f8, 3), (0x23fb, 1), (0x24c2, 3), (0x24c3, 1),
    (0x25aa, 3), (0x25ac, 1), (0x25b6, 3), (0x25b7, 1), (0x25c0, 3), (0x25c1, 1), (0x25fb, 3),
    (0x25ff, 1), (0x2600, 3), (0x2605, 1), (0x260e, 3), (0x260f, 1), (0x2611, 3), (0x2612, 1),
    (0x2614, 3), (0x2616, 1), (0x2618, 3), (0x2619, 1), (0x261d, 3), (0x261e, 1), (0x2620, 3),
    (0x2621, 1), (0x2622, 3), (0x2624, 1), (0x2626, 3), (0x2627, 1), (0x262a, 3), (0x262b, 1),
    (0x262e, 3), (0x2630, 1), (0x2638, 3), (0x263b, 1), (0x2640, 3), (0x2641, 1), (0x2642, 3),
    (0x2643, 1), (0x2648, 3), (0x2654, 1), (0x265f, 3), (0x2661, 1), (0x2663, 3), (0x2664, 1),
    (0x2665, 3), (0x2667, 1), (0x2668, 3), (0x2669, 1), (0x267b, 3), (0x267c, 1), (0x267e, 3),
    (0x2680, 1), (0x2692, 3), (0x2698, 1), (0x2699, 3), (0x269a, 1), (0x269b, 3), (0x269d, 1),
    (0x26a0, 3), (0x26a2, 1), (0x26a7, 3), (0x26a8, 1), (0x26aa, 3), (0x26ac, 1), (0x26b0, 3),
    (0x26b2, 1), (0x26bd, 3), (0x26bf, 1), (0x26c4, 3), (0x26c6, 1), (0x26c8, 3), (0x26c9, 1),
    (0x26ce, 3), (0x26d0, 1), (0x26d1, 3), (0x26d2, 1), (0x26d3, 3), (0x26d5, 1), (0x26e9, 3),
    (0x26eb, 1), (0x26f0, 3), (0x26f6, 1), (0x26f7, 3), (0x26fb, 1), (0x26fd, 3), (0x26fe, 1),
    (0x2702, 3), (0x2703, 1), (0x2705, 3), (0x2706, 1), (0x2708, 3), (0x270e, 1), (0x270f, 3),
    (0x2710, 1), (0x2712, 3), (0x2713, 1), (0x2714, 3), (0x2715, 1), (0x2716, 3), (0x2717, 1),
    (0x271d, 3), (0x271e, 1), (0x2721, 3), (0x2722, 1), (0x2728, 3), (0x2729, 1), (0x2733, 3),
    (0x2735, 1), (0x2744, 3), (0x2745, 1), (0x2747, 3), (0x2748, 1), (0x274c, 3), (0x274d, 1),
    (0x274e, 3), (0x274f, 1), (0x2753, 3), (0x2756, 1), (0x2757, 3), (0x2758, 1), (0x2763, 3),
    (0x2765, 1), (0x2795, 3), (0x2798, 1), (0x27a1, 3), (0x27a2, 1), (0x27b0, 3), (0x27b1, 1),
    (0x27bf, 3), (0x27c0, 1), (0x2800, 10240), (0x2900, 1), (0x2934, 3), (0x2936, 1), (0x2999, 2),
    (0x29d8, 1), (0x29dc, 2), (0x29fc, 1), (0x29fe, 2), (0x2b05, 3), (0x2b08, 2), (0x2b1b, 3),
    (0x2b1d, 2), (0x2b50, 3), (0x2b51, 2), (0x2b55, 3), (0x2b56, 2), (0x2e00, 1), (0x2e80, 2),
    (0x3000, 0), (0x3001, 1), (0x3021, 2), (0x3030, 3), (0x3031, 2), (0x303d, 3), (0x303e, 2),
    (0x3040, 12352), (0x30a0, 12448), (0x3100, 2), (0x3297, 3), (0x3298, 2), (0x3299, 3), (0x329a,
    2), (0x3300, 19968), (0xa000, 2), (0xac00, 44032), (0xd7a4, 2), (0xf900, 19968), (0xfb00, 2),
    (0xfd3e, 1), (0xfd40, 2), (0xfe30, 1), (0xfe6c, 2), (0xff00, 1), (0xff10, 2), (0xff1a, 1),
    (0xff21, 2), (0xff3b, 1), (0xff41, 2), (0xff5b, 1), (0xff66, 2), (0x1d000, 1), (0x1d250, 2),
    (0x1d400, 1), (0x1d800, 2), (0x1f000, 1), (0x1f004, 3), (0x1f005, 1), (0x1f0cf, 3), (0x1f0d0,
    1), (0x1f170, 3), (0x1f172, 1), (0x1f17e, 3), (0x1f180, 1), (0x1f18e, 3), (0x1f18f, 1),
    (0x1f191, 3), (0x1f19b, 1), (0x1f1e6, 3), (0x1f200, 1), (0x1f201, 3), (0x1f203, 1), (0x1f21a,
    3), (0x1f21b, 1), (0x1f22f, 3), (0x1f230, 1), (0x1f232, 3), (0x1f23b, 1), (0x1f250, 3),
    (0x1f252, 1), (0x1f300, 3), (0x1f322, 1), (0x1f324, 3), (0x1f394, 1), (0x1f396, 3), (0x1f398,
    1), (0x1f399, 3), (0x1f39c, 1), (0x1f39e, 3), (0x1f3f1, 1), (0x1f3f3, 3), (0x1f3f6, 1),
    (0x1f3f7, 3), (0x1f4fe, 1), (0x1f4ff, 3), (0x1f53e, 1), (0x1f549, 3), (0x1f54f, 1), (0x1f550,
    3), (0x1f568, 1), (0x1f56f, 3), (0x1f571, 1), (0x1f573, 3), (0x1f57b, 1), (0x1f587, 3),
    (0x1f588, 1), (0x1f58a, 3), (0x1f58e, 1), (0x1f590, 3), (0x1f591, 1), (0x1f595, 3), (0x1f597,
    1), (0x1f5a4, 3), (0x1f5a6, 1), (0x1f5a8, 3), (0x1f5a9, 1), (0x1f5b1, 3), (0x1f5b3, 1),
    (0x1f5bc, 3), (0x1f5bd, 1), (0x1f5c2, 3), (0x1f5c5, 1), (0x1f5d1, 3), (0x1f5d4, 1), (0x1f5dc,
    3), (0x1f5df, 1), (0x1f5e1, 3), (0x1f5e2, 1), (0x1f5e3, 3), (0x1f5e4, 1), (0x1f5e8, 3),
    (0x1f5e9, 1), (0x1f5ef, 3), (0x1f5f0, 1), (0x1f5f3, 3), (0x1f5f4, 1), (0x1f5fa, 3), (0x1f650,
    1), (0x1f680, 3), (0x1f6c6, 1), (0x1f6cb, 3), (0x1f6d3, 1), (0x1f6d5, 3), (0x1f6d8, 1),
    (0x1f6dc, 3), (0x1f6e6, 1), (0x1f6e9, 3), (0x1f6ea, 1), (0x1f6eb, 3), (0x1f6ed, 1), (0x1f6f0,
    3), (0x1f6f1, 1), (0x1f6f3, 3), (0x1f6fd, 1), (0x1f7e0, 3), (0x1f7ec, 1), (0x1f7f0, 3),
    (0x1f7f1, 1), (0x1f90c, 3), (0x1f93b, 1), (0x1f93c, 3), (0x1f946, 1), (0x1f947, 3), (0x1fa00,
    2), (0x1fa70, 3), (0x1fa7d, 2), (0x1fa80, 3), (0x1fa89, 2), (0x1fa90, 3), (0x1fabe, 2),
    (0x1fabf, 3), (0x1fac6, 2), (0x1face, 3), (0x1fadc, 2), (0x1fae0, 3), (0x1fae9, 2), (0x1faf0,
    3), (0x1faf9, 2), (0x20000, 19968), (0x2a6e0, 2), (0x2a700, 19968), (0x2b820, 2), (0x2f800,
    19968), (0x2fa20, 2),
];
