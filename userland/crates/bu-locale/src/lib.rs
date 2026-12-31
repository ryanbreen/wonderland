//! Character encodings and the UTF-8 locale. `collate` goes by the numbers of the
//! characters, and `places` has those of a locale for ranges.
#![forbid(unsafe_code)]
pub mod charset;
mod east_asian;
pub mod extra;
mod korean;
pub mod places;
mod single_byte;
mod tables;
mod utf7;
mod width;
use core::cmp::Ordering;
use width::{WIDTHS, ZEROS};

pub fn collate(left: &str, right: &str) -> Ordering {
    // UTF-8 preserves scalar order in unsigned byte comparisons.
    left.cmp(right)
}

/// Pair each display character with its original bytes. Each malformed byte
/// occupies one replacement character's width but remains intact on output.
pub fn units(line: &[u8]) -> impl Iterator<Item = (char, &[u8])> {
    line.utf8_chunks().flat_map(|chunk| {
        let text = chunk.valid();
        text.char_indices()
            .map(move |(i, c)| (c, &text.as_bytes()[i..i + c.len_utf8()]))
            .chain(
                chunk
                    .invalid()
                    .chunks(1)
                    .map(|b| (char::REPLACEMENT_CHARACTER, b)),
            )
    })
}

/// Terminal columns per scalar, or -1 for nonprinting input (wcwidth(3)).
/// Combining marks and format characters contribute no columns.
pub fn wcwidth(c: char) -> i8 {
    if matches!(c, ' '..='~') {
        return 1;
    }
    if c == '\0' {
        return 0;
    }
    let cp = c as u32;
    let index = WIDTHS.partition_point(|&(_, end, _)| end < cp);
    match WIDTHS.get(index) {
        Some(&(start, _, width)) if start <= cp => width,
        _ => -1,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Class {
    Alnum,
    Alpha,
    Blank,
    Cntrl,
    Digit,
    Graph,
    Lower,
    Print,
    Punct,
    Space,
    Upper,
    Xdigit,
}
/// Whether C is a decimal digit of a script other than Latin.
fn is_foreign_digit(c: char) -> bool {
    if c.is_ascii() || !c.is_numeric() {
        return false;
    }
    let cp = c as u32;
    let next = ZEROS.partition_point(|&zero| zero <= cp);
    next > 0 && cp - ZEROS[next - 1] < 10
}
/// Whether C is a capital followed by a small letter in one character.
fn is_title(c: char) -> bool {
    matches!(c, '\u{1c5}' | '\u{1c8}' | '\u{1cb}' | '\u{1f2}')
        || matches!(c, '\u{1f88}'..='\u{1f8f}' | '\u{1f98}'..='\u{1f9f}' | '\u{1fa8}'..='\u{1faf}')
        || matches!(c, '\u{1fbc}' | '\u{1fcc}' | '\u{1ffc}')
}
impl Class {
    /// The characters that the locales of glibc have in each class. POSIX
    /// digits and hexadecimal digits use the portable character set, so the
    /// digits of other scripts are letters there. A space at which a line must
    /// not break is no space.
    pub fn matches(self, c: char) -> bool {
        use Class::*;
        match self {
            Alnum => Alpha.matches(c) || Digit.matches(c),
            Alpha => c.is_alphabetic() || is_foreign_digit(c),
            Blank => Space.matches(c) && !matches!(c, '\n'..='\r' | '\u{2028}' | '\u{2029}'),
            Cntrl => c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'),
            Digit => c.is_ascii_digit(),
            Graph => Print.matches(c) && !Space.matches(c),
            Lower => c.is_lowercase() || is_title(c) && c < '\u{1f88}',
            Print => c != '\0' && wcwidth(c) >= 0,
            Punct => Graph.matches(c) && !Alnum.matches(c),
            Space => {
                c.is_whitespace() && !matches!(c, '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}')
            }
            Upper => c.is_uppercase() || is_title(c),
            Xdigit => c.is_ascii_hexdigit(),
        }
    }
}
