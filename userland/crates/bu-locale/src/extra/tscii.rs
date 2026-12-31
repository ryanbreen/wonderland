//! TSCII 1.7, the Tamil script by the forms that its characters have side by side. A vowel
//! sign that stands on the left of its consonant comes before it, and after it in Unicode.
use super::{Read, State};
use crate::charset::Error;
use std::sync::OnceLock;

/// What the bytes from 0x80 stand for. That of 0xa0 and 0xff is nothing.
#[rustfmt::skip]
const TEXTS: [&str; 128] = [
    "௦", "௧", "ஸ்ரீ", "ஜ", "ஷ", "ஸ", "ஹ", "க்ஷ", "ஜ்", "ஷ்", "ஸ்", "ஹ்", "க்ஷ்", "௨", "௩", "௪",
    "௫", "‘", "’", "“", "”", "௬", "௭", "௮", "௯", "ஙு", "ஞு", "ஙூ", "ஞூ", "௰", "௱", "௲",
    "", "\u{bbe}", "\u{bbf}", "\u{bc0}", "\u{bc1}", "\u{bc2}", "\u{bc6}", "\u{bc7}", "\u{bc8}", "©",
    "\u{bd7}", "அ", "ஆ", "இ", "ஈ", "உ",
    "ஊ", "எ", "ஏ", "ஐ", "ஒ", "ஓ", "ஔ", "ஃ", "க", "ங", "ச", "ஞ", "ட", "ண", "த", "ந",
    "ப", "ம", "ய", "ர", "ல", "வ", "ழ", "ள", "ற", "ன", "டி", "டீ", "கு", "சு", "டு", "ணு",
    "து", "நு", "பு", "மு", "யு", "ரு", "லு", "வு", "ழு", "ளு", "று", "னு", "கூ", "சூ", "டூ", "ணூ",
    "தூ", "நூ", "பூ", "மூ", "யூ", "ரூ", "லூ", "வூ", "ழூ", "ளூ", "றூ", "னூ", "க்", "ங்", "ச்", "ஞ்",
    "ட்", "ண்", "த்", "ந்", "ப்", "ம்", "ய்", "ர்", "ல்", "வ்", "ழ்", "ள்", "ற்", "ன்", "இ", "",
];

/// The byte of a text that has one of its own.
fn byte_of(text: &[char]) -> Option<u8> {
    let found = TEXTS
        .iter()
        .position(|own| own.chars().eq(text.iter().copied()));
    found.map(|at| at as u8 | 0x80)
}
/// The byte of a character that has one of its own.
fn byte(c: char) -> Option<u8> {
    static TAMIL: OnceLock<[Option<u8>; 128]> = OnceLock::new();
    let find = |at: usize| byte_of(&[char::from_u32(0xb80 + at as u32)?]);
    match u32::from(c).wrapping_sub(0xb80) {
        at @ 0..128 => TAMIL.get_or_init(|| std::array::from_fn(find))[at as usize],
        _ => byte_of(&[c]),
    }
}

/// The byte of a consonant with a sign after it, which is one of I to UU or the dot.
fn joined(own: u8, sign: char) -> Option<u8> {
    static BOTH: OnceLock<[[Option<u8>; 5]; 128]> = OnceLock::new();
    const SIGNS: [char; 5] = ['\u{bbf}', '\u{bc0}', '\u{bc1}', '\u{bc2}', PULLI];
    let find = |own: usize| {
        SIGNS.map(|sign| byte_of(&TEXTS[own].chars().chain([sign]).collect::<Vec<_>>()))
    };
    let both = BOTH.get_or_init(|| std::array::from_fn(find));
    both[usize::from(own & 0x7f)][SIGNS.iter().position(|&c| c == sign)?]
}

/// The consonants of Tamil, whose signs on the left come before them.
fn is_native(byte: u8) -> bool {
    (0xb8..=0xc9).contains(&byte)
}
/// The other consonants. All signs come after these.
fn is_grantha(byte: u8) -> bool {
    (0x83..=0x87).contains(&byte)
}
const PULLI: char = '\u{bcd}';
/// The sign of AA and that of the length of AU, as the second halves of vowels.
const AA: u8 = 0xa1;
const LENGTH: u8 = 0xaa;

/// The vowel of two halves, by its bytes.
fn whole(left: u8, right: Option<&u8>) -> Option<char> {
    match (left, right?) {
        (0xa6, &AA) => Some('\u{bca}'),
        (0xa7, &AA) => Some('\u{bcb}'),
        (0xa7, &LENGTH) => Some('\u{bcc}'),
        _ => None,
    }
}

/// A decoder gives the characters of a byte one by one, and counts them in `set`. The sign on
/// the left of a consonant waits in `letters`.
pub fn read(state: &mut State, input: &[u8]) -> Read {
    let first = *input.first().ok_or(Error::Short)?;
    if let Some(left) = Some(state.letters).filter(|&left| left != 0) {
        // The consonant was given, and this is its byte.
        state.letters = 0;
        let vowel = whole(left, input.get(1));
        let sign = TEXTS[usize::from(left & 0x7f)].chars().next();
        return Ok((vowel.or(sign), 1 + usize::from(vowel.is_some())));
    }
    if first < 0x80 {
        return Ok((Some(first.into()), 1));
    }
    let text = TEXTS[usize::from(first & 0x7f)];
    let mut rest = text.chars().skip(state.set.into());
    let c = rest.next().ok_or(Error::Invalid(1))?;
    if rest.next().is_some() {
        state.set += 1;
        return Ok((Some(c), 0));
    }
    state.set = 0;
    match (first, input.get(1)) {
        (0xa6..=0xa8, Some(&next)) if is_native(next) => {
            state.letters = first;
            let c = TEXTS[usize::from(next & 0x7f)].chars().next();
            return Ok((c, 1));
        }
        // These have no form of their own with the signs of U.
        (0x8a | 0x8b, Some(&sign @ (0xa4 | 0xa5))) => {
            let sign = TEXTS[usize::from(sign & 0x7f)].chars().next();
            return Ok((sign, 2));
        }
        (left, right) => {
            if let Some(vowel) = whole(left, right) {
                return Ok((Some(vowel), 2));
            }
        }
    }
    Ok((Some(c), 1))
}

pub fn goes_on(c: char) -> bool {
    matches!(c, '\u{bc6}' | '\u{bc7}' | '\u{bc8}' | PULLI)
}

/// An encoder holds a consonant back in `bytes` until it knows what follows, and before it
/// the letters that it can be one sign with.
pub fn write(state: &mut State, c: char, out: &mut Vec<u8>) -> bool {
    if c.is_ascii() {
        finish(state, out);
        out.push(c as u8);
        return true;
    }
    if let Some(last) = usize::from(state.length).checked_sub(1) {
        let own = state.bytes[last];
        // Two letters that have a sign for both.
        let ligature = match (state.bytes, last, c) {
            ([0xec, ..], 0, 'ஷ') => Some(0x87),
            ([0x8a, 0xc3, _], 1, '\u{bc0}') => Some(0x82),
            _ => None,
        };
        if let Some(ligature) = ligature {
            state.bytes[0] = ligature;
            state.length = u8::from(ligature == 0x87);
            if state.length == 0 {
                out.push(ligature);
            }
            return true;
        }
        let is_letter = is_native(own) || is_grantha(own);
        let sign = byte(c).unwrap_or_default();
        if is_letter && c == PULLI || is_native(own) && matches!(c, '\u{bbf}'..='\u{bc2}') {
            if let Some(both) = joined(own, c) {
                state.bytes[last] = both;
                // What can still go on: K with a dot, or S with one before R.
                if !(c == PULLI && last == 0 && matches!(both, 0xec | 0x8a)) {
                    finish(state, out);
                }
                return true;
            }
        }
        if matches!((own, sign), (0x85 | 0x86, 0xa4 | 0xa5)) {
            state.bytes[last] = own + 5;
            finish(state, out);
            out.push(sign);
            return true;
        }
        let halves = match c {
            '\u{bca}' => Some((0xa6, Some(AA))),
            '\u{bcb}' => Some((0xa7, Some(AA))),
            '\u{bcc}' => Some((0xa7, Some(LENGTH))),
            '\u{bc6}'..='\u{bc8}' => Some((sign, None)),
            _ => None,
        };
        if let Some((left, right)) = halves.filter(|_| is_native(own)) {
            state.length -= 1;
            finish(state, out);
            out.extend([left, own]);
            out.extend(right);
            return true;
        }
        if own == 0x8a && c == 'ர' {
            state.bytes[1] = 0xc3;
            state.length = 2;
            return true;
        }
    }
    finish(state, out);
    match (c, byte(c)) {
        ('\u{bca}', _) => out.extend([0xa6, AA]),
        ('\u{bcb}', _) => out.extend([0xa7, AA]),
        ('\u{bcc}', _) => out.extend([0xa7, LENGTH]),
        (_, Some(own)) if is_native(own) || is_grantha(own) => {
            state.bytes[0] = own;
            state.length = 1;
        }
        // Two bytes read as this one, and the later one is written.
        ('இ', _) => out.push(0xfe),
        (_, Some(own)) => out.push(own),
        _ => return false,
    }
    true
}

pub fn finish(state: &mut State, out: &mut Vec<u8>) {
    out.extend(&state.bytes[..state.length.into()]);
    state.length = 0;
}
