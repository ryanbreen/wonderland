//! Two more forms of the characters of KS X 1001: ISO-2022-KR (RFC 1557), and Johab
//! (annex 3 of that standard), which has every syllable of modern Hangul.
use super::charset::Error;
use super::east_asian::{Set, SETS};

/// What a text in ISO-2022-KR begins with, and the bytes that begin and end its codes.
pub const HEADER: &[u8] = b"\x1b$)C";
pub const OUT: u8 = 0x0e;
pub const IN: u8 = 0x0f;

/// The same characters in EUC-KR.
fn wide() -> &'static Set {
    &SETS[9]
}

/// A character of ISO-2022-KR between those two bytes.
pub fn read(input: &[u8]) -> Result<(char, usize), Error> {
    let is_code = |byte: u8| matches!(byte, b'!'..=b'~');
    let first = *input.first().ok_or(Error::Short)?;
    if !is_code(first) {
        return Err(Error::Invalid(1));
    }
    let second = *input.get(1).ok_or(Error::Short)?;
    if !is_code(second) {
        return Err(Error::Invalid(1));
    }
    let found = wide().decode(&[first | 0x80, second | 0x80]);
    found.map_err(|_| Error::Invalid(1))
}

/// The two bytes of a character that is not in ASCII.
pub fn write(c: char) -> Option<[u8; 2]> {
    match wide().encode(c)? {
        ([first, second, ..], 2) if c != '\u{20a9}' => Some([first & 0x7f, second & 0x7f]),
        _ => None,
    }
}

const INITIALS: &str = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
const FINALS: &str = "ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ";
/// The number of a letter that is not there: the first one, the vowel, and the last one.
const NONE: [u32; 3] = [1, 2, 1];

/// The number of a last letter, from zero.
fn last(number: u32) -> Option<u32> {
    match number {
        2..=17 => Some(number - 2),
        19..=29 => Some(number - 3),
        _ => None,
    }
}

/// What the three numbers of a code in Johab stand for: a syllable, or one letter.
fn syllable(code: u32) -> Option<char> {
    let numbers = [code >> 10 & 31, code >> 5 & 31, code & 31];
    let first = numbers[0].checked_sub(2).filter(|&n| n < 19);
    let vowel = match numbers[1] {
        n @ 3..=7 => Some(n - 3),
        n @ 10..=15 => Some(n - 5),
        n @ 18..=23 => Some(n - 7),
        n @ 26..=29 => Some(n - 9),
        _ => None,
    };
    let last = last(numbers[2]);
    let letter = |letters: &str, n: u32| letters.chars().nth(n as usize);
    let none = |n: usize| numbers[n] == NONE[n];
    match (first, vowel, last) {
        (Some(first), Some(vowel), _) if last.is_some() || none(2) => {
            let last = last.map_or(0, |n| n + 1);
            char::from_u32(0xac00 + (first * 21 + vowel) * 28 + last)
        }
        (Some(first), None, None) if none(1) && none(2) => letter(INITIALS, first),
        (None, Some(vowel), None) if none(0) && none(2) => char::from_u32(0x314f + vowel),
        // The letters that can come first are there alone.
        (None, None, Some(last)) if none(0) && none(1) => {
            letter(FINALS, last).filter(|&c| !INITIALS.contains(c))
        }
        _ => None,
    }
}

/// The first character of the input and its length, as `Set::decode` gives it.
pub fn read_johab(input: &[u8]) -> Result<(char, usize), Error> {
    let first = *input.first().ok_or(Error::Short)?;
    match first {
        b'\\' => return Ok(('\u{20a9}', 1)),
        ..0x80 => return Ok((char::from(first), 1)),
        0x84..=0xd3 | 0xd9..=0xde | 0xe0..=0xf9 => (),
        _ => return Err(Error::Invalid(1)),
    }
    let second = *input.get(1).ok_or(Error::Short)?;
    if first < 0xd4 {
        let code = u32::from(first) << 8 | u32::from(second);
        let is_last = code >> 5 & 0x3ff == NONE[0] << 5 | NONE[1] && last(code & 31).is_some();
        let length = if is_last { 2 } else { 1 };
        return syllable(code).map(|c| (c, 2)).ok_or(Error::Invalid(length));
    }
    let row = match first {
        ..0xe0 => 2 * (first - 0xd9) + 0xa1,
        _ => 2 * (first - 0xe0) + 0xca,
    };
    let (row, column) = match second {
        0x31..=0x7e => (row, second - 0x31 + 0xa1),
        0x91..=0xa0 => (row, second - 0x91 + 0xef),
        0xa1..=0xfe => (row + 1, second),
        _ => return Err(Error::Invalid(1)),
    };
    // The letters of Hangul are among the syllables.
    let is_letter = row == 0xa4 && column < 0xd4;
    let found = wide().decode(&[row, column]).ok().filter(|_| !is_letter);
    found.ok_or(Error::Invalid(match (first, second) {
        (0xd9 | 0xda, _) | (0xde, 0xf2..) => 1,
        _ => 2,
    }))
}

/// The bytes of a character, and how many they are.
pub fn write_johab(c: char) -> Option<([u8; 2], usize)> {
    let double = |code: u32| Some(([(code >> 8) as u8, code as u8], 2));
    match c {
        '\u{20a9}' => return Some(([b'\\', 0], 1)),
        '\\' => return None,
        _ if c.is_ascii() => return Some(([c as u8, 0], 1)),
        '\u{ac00}'..='\u{d7a3}' => {
            let at = u32::from(c) - 0xac00;
            let (first, vowel, last) = (at / 588, at / 28 % 21, at % 28);
            let vowel = match vowel {
                0..=4 => vowel + 3,
                5..=10 => vowel + 5,
                11..=16 => vowel + 7,
                _ => vowel + 9,
            };
            let last = last + 1 + u32::from(last > 16);
            return double(0x8000 | (first + 2) << 10 | vowel << 5 | last);
        }
        '\u{3131}'..='\u{3163}' => {
            let code = |numbers: [u32; 3]| 0x8000 | numbers[0] << 10 | numbers[1] << 5 | numbers[2];
            let mut codes = (0..32).flat_map(|n| {
                (0..3).map(move |at| {
                    let mut numbers = NONE;
                    numbers[at] = n;
                    code(numbers)
                })
            });
            return double(codes.find(|&code| syllable(code) == Some(c))?);
        }
        _ => (),
    }
    let [row, column] = write(c)?.map(|byte| byte - 0x21);
    let (lead, row) = match row {
        0..=11 => (0xd9, row),
        41.. => (0xe0, row - 41),
        _ => return None,
    };
    let trail = match column {
        _ if row % 2 == 1 => 0xa1 + column,
        ..0x4e => 0x31 + column,
        _ => 0x91 - 0x4e + column,
    };
    Some(([lead + row / 2, trail], 2))
}
