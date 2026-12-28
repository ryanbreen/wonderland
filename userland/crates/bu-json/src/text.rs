//! The text of strings, for programs that read or write too much JSON for a [`Json`](crate::Json)
//! of all of it.

const ONES: u64 = 0x0101_0101_0101_0101;
const HIGHS: u64 = 0x8080_8080_8080_8080;

/// The first byte of a word that is BYTE has its high bit set in the result. Bits after that
/// one can be set too.
fn has(word: u64, byte: u8) -> u64 {
    let zero = word ^ (ONES * u64::from(byte));
    zero.wrapping_sub(ONES) & !zero & HIGHS
}

/// How many bytes come before the first quote, backslash, or control character, and whether
/// they are all ASCII. With DELETE, U+007F counts as a control character too.
#[inline]
pub fn plain<const DELETE: bool>(bytes: &[u8]) -> (usize, bool) {
    let mut high = 0;
    let mut at = 0;
    while let Some(word) = bytes.get(at..at + 8) {
        let word = u64::from_le_bytes(word.try_into().unwrap_or_default());
        // A byte below the space loses its high bit to the one above it.
        let control = word.wrapping_sub(ONES * 0x20) & !word & HIGHS;
        let mut found = control | has(word, b'"') | has(word, b'\\');
        if DELETE {
            found |= has(word, 0x7f);
        }
        if found != 0 {
            let before = found.trailing_zeros() / 8;
            // The bytes before the one that was found.
            high |= word & HIGHS & ((1 << (8 * before)) - 1);
            return (at + before as usize, high == 0);
        }
        high |= word & HIGHS;
        at += 8;
    }
    let mut ascii = high == 0;
    for &byte in &bytes[at..] {
        if matches!(byte, b'"' | b'\\' | 0..=0x1f) || DELETE && byte == 0x7f {
            break;
        }
        ascii &= byte.is_ascii();
        at += 1;
    }
    (at, ascii)
}

/// What is wrong with an escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// There is no such escape.
    Escape,
    /// `\u` with less than four bytes after it.
    Short,
    /// `\u` without four hexadecimal digits.
    Digits,
    /// The first half of a pair without the second one.
    Pair,
    /// A control character that is no escape.
    Control,
}

fn unit(digits: &[u8]) -> Option<u32> {
    digits.get(..4)?.iter().try_fold(0, |unit, &digit| {
        Some(unit << 4 | char::from(digit).to_digit(16)?)
    })
}

/// Add the text between two quotes to OUT, with its escapes replaced. The second half of a
/// surrogate pair on its own becomes U+FFFD.
pub fn unescape(mut text: &[u8], out: &mut Vec<u8>) -> Result<(), Fault> {
    loop {
        let (count, _) = plain::<false>(text);
        out.extend_from_slice(&text[..count]);
        text = &text[count..];
        let [byte, rest @ ..] = text else { return Ok(()) };
        let (b'\\', [letter, rest @ ..]) = (*byte, rest) else {
            return Err(if *byte == b'\\' { Fault::Escape } else { Fault::Control });
        };
        text = rest;
        if *letter == b'u' {
            let wrong = if text.len() < 4 { Fault::Short } else { Fault::Digits };
            let mut code = unit(text).ok_or(wrong)?;
            text = &text[4..];
            if (0xd800..0xdc00).contains(&code) {
                let second = text.strip_prefix(b"\\u").and_then(unit);
                let second = second.filter(|low| (0xdc00..0xe000).contains(low));
                code = 0x10000 + ((code - 0xd800) << 10) + second.ok_or(Fault::Pair)? - 0xdc00;
                text = &text[6..];
            }
            let c = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            continue;
        }
        let escape = super::LETTERS.iter().find(|(name, _)| *name as u8 == *letter);
        out.push(match escape {
            Some((_, meaning)) => *meaning as u8,
            None if *letter == b'/' => b'/',
            None => return Err(Fault::Escape),
        });
    }
}

/// Which characters get an escape that needs none by RFC 8259.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Escapes {
    None,
    /// U+007F.
    Delete,
    /// It, and all that are not ASCII.
    Ascii,
}

/// Add a string to OUT, with its quotes.
#[inline]
pub fn quote(text: &str, out: &mut Vec<u8>, escapes: Escapes) {
    out.push(b'"');
    let (count, ascii) = plain::<true>(text.as_bytes());
    if count == text.len() && (ascii || escapes != Escapes::Ascii) {
        out.extend_from_slice(text.as_bytes());
    } else {
        quote_all(text, out, escapes);
    }
    out.push(b'"');
}

fn quote_all(text: &str, out: &mut Vec<u8>, escapes: Escapes) {
    let mut rest = text;
    while !rest.is_empty() {
        let count = match escapes {
            // It looks no further than the first one that gets an escape.
            Escapes::Ascii => {
                let special = |byte| !matches!(byte, b' '..=b'~') || matches!(byte, b'"' | b'\\');
                rest.bytes().position(special).unwrap_or(rest.len())
            }
            _ => plain::<true>(rest.as_bytes()).0,
        };
        out.extend_from_slice(&rest.as_bytes()[..count]);
        let mut chars = rest[count..].chars();
        let Some(c) = chars.next() else { return };
        rest = chars.as_str();
        if c == '\x7f' && escapes == Escapes::None {
            out.push(0x7f);
        } else if let Some((letter, _)) = super::LETTERS.iter().find(|(_, meaning)| *meaning == c) {
            out.extend([b'\\', *letter as u8]);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                const DIGITS: &[u8; 16] = b"0123456789abcdef";
                out.extend_from_slice(b"\\u");
                out.extend([12, 8, 4, 0].map(|by| DIGITS[usize::from(*unit >> by & 15)]));
            }
        }
    }
}

#[test]
fn the_plain_part_ends_at_the_first_special_byte() {
    let mut text = "é".repeat(20).into_bytes();
    assert_eq!(plain::<true>(&text), (40, false));
    text.splice(..0, *b"abc");
    for at in 0..text.len() {
        for special in [b'"', b'\\', 0, 0x1f, 0x7f] {
            let mut text = text.clone();
            text[at] = special;
            assert_eq!(plain::<true>(&text), (at, at < 4), "{at} {special}");
            let end = if special == 0x7f { text.len() } else { at };
            assert_eq!(plain::<false>(&text).0, end);
        }
    }
}

#[test]
fn escapes_come_back_from_their_text() {
    let text = "a\"\\/\u{8}\u{c}\n\r\t\u{1}\u{7f}é😀";
    let written = |escapes| {
        let mut out = Vec::new();
        quote(text, &mut out, escapes);
        String::from_utf8(out).unwrap()
    };
    assert_eq!(written(Escapes::None), "\"a\\\"\\\\/\\b\\f\\n\\r\\t\\u0001\u{7f}é😀\"");
    assert_eq!(written(Escapes::Delete), "\"a\\\"\\\\/\\b\\f\\n\\r\\t\\u0001\\u007fé😀\"");
    let ascii = written(Escapes::Ascii);
    assert_eq!(ascii, r#""a\"\\/\b\f\n\r\t\u0001\u007f\u00e9\ud83d\ude00""#);
    let mut out = Vec::new();
    unescape(&ascii.as_bytes()[1..ascii.len() - 1], &mut out).unwrap();
    assert_eq!(out, text.as_bytes());
    for (bad, fault) in [
        ("\\x", Fault::Escape),
        ("\\", Fault::Escape),
        ("\\u12", Fault::Short),
        ("\\u12x4", Fault::Digits),
        ("\\ud800x", Fault::Pair),
        ("\\ud800\\u0041", Fault::Pair),
        ("\n", Fault::Control),
    ] {
        assert_eq!(unescape(bad.as_bytes(), &mut Vec::new()), Err(fault), "{bad:?}");
    }
}
