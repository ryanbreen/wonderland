//! Translations in the character set of the locale. Nearly every locale has UTF-8. The tables of the
//! others are files beside our catalogs, so that no program carries them.
//!
//! A table has six bytes for each character past ASCII: its number in three, and its code in three, which
//! zeros fill up. Both are big-endian, and the characters are in order.
use std::borrow::Cow;

pub enum Charset {
    Utf8,
    /// ASCII, and the characters of a table.
    Set(Vec<u8>),
}

type Entry = [u8; 6];

/// What stands for a mark that a set does not have, as Debian's programs write it. A letter has nothing,
/// and the message stays English.
const MARKS: &[(char, &str)] = &[
    ('\u{a0}', " "),
    ('«', "<<"),
    ('»', ">>"),
    ('‐', "-"),
    ('‑', "-"),
    ('–', "-"),
    ('—', "--"),
    ('‘', "'"),
    ('’', "'"),
    ('‚', ","),
    ('“', "\""),
    ('”', "\""),
    ('„', ",,"),
    ('•', "o"),
    ('…', "..."),
    ('\u{202f}', " "),
    ('‹', "<"),
    ('›', ">"),
    ('→', "->"),
    ('−', "-"),
];
/// German has „ and “ also as » and «, which smaller sets do have.
const GERMAN: &[(char, char)] = &[('„', '»'), ('“', '«'), ('”', '»')];

impl Charset {
    pub fn ascii() -> Self {
        Self::Set(Vec::new())
    }

    pub fn table(mut bytes: Vec<u8>) -> Self {
        bytes.truncate(bytes.len() / 6 * 6);
        Self::Set(bytes)
    }

    fn entries(table: &[u8]) -> &[Entry] {
        table.as_chunks().0
    }

    /// The code of a character past ASCII, without the zeros.
    fn code(table: &[u8], c: char) -> Option<[u8; 3]> {
        let entries = Self::entries(table);
        let number = &u32::from(c).to_be_bytes()[1..];
        let at = entries.binary_search_by(|entry| entry[..3].cmp(number)).ok()?;
        entries[at][3..].try_into().ok()
    }

    /// A text of a catalog in this set, or nothing if a byte is no character.
    pub fn decode<'a>(&self, text: &'a [u8]) -> Option<Cow<'a, str>> {
        let table = match self {
            Self::Set(table) if !text.is_ascii() => table,
            _ => return std::str::from_utf8(text).ok().map(Cow::Borrowed),
        };
        let mut out = String::with_capacity(text.len() * 2);
        let mut rest = text;
        while let Some(&first) = rest.first() {
            if first.is_ascii() {
                out.push(char::from(first));
                rest = &rest[1..];
                continue;
            }
            // No code is the start of a longer one.
            let found = (1..=rest.len().min(3)).find_map(|length| {
                let mut code = [0; 3];
                code[..length].copy_from_slice(&rest[..length]);
                let entry = Self::entries(table).iter().find(|entry| entry[3..] == code)?;
                let number = u32::from_be_bytes([0, entry[0], entry[1], entry[2]]);
                Some((char::from_u32(number)?, length))
            });
            let (c, length) = found?;
            out.push(c);
            rest = &rest[length..];
        }
        Some(out.into())
    }

    /// A translation for a locale with this set. Its codes are carried in characters that
    /// [`bu_sys::carried`] makes bytes of when the message is written, because a message is a `String`
    /// until then. Nothing if the set lacks a letter.
    pub fn encode<'a>(&self, text: &'a str, is_german: bool) -> Option<Cow<'a, str>> {
        let table = match self {
            Self::Set(table) if !text.is_ascii() => table,
            _ => return Some(text.into()),
        };
        let mut out = String::with_capacity(text.len() * 2);
        for c in text.chars() {
            if c.is_ascii() {
                out.push(c);
                continue;
            }
            let other = || GERMAN.iter().find(|(mark, _)| is_german && *mark == c).map(|&(_, other)| other);
            match Self::code(table, c).or_else(|| Self::code(table, other()?)) {
                Some(code) => out.extend(code.into_iter().filter(|&b| b != 0).map(bu_sys::carry)),
                None => out.push_str(MARKS.iter().find(|(mark, _)| *mark == c)?.1),
            }
        }
        Some(out.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latin() -> Charset {
        // «, ß, ä, and the two bytes of a character of a larger set.
        Charset::table(vec![0, 0, 0xab, 0xab, 0, 0, 0, 0, 0xdf, 0xdf, 0, 0, 0, 0, 0xe4, 0xe4, 0, 0, 0, 0x65, 0xe5, 0xc6, 0xfc, 0])
    }

    #[test]
    fn both_ways() {
        let set = latin();
        assert_eq!(set.decode(b"gr\xdf: \xe4").as_deref(), Some("grß: ä"));
        assert_eq!(set.decode(b"\xc6\xfc").as_deref(), Some("日"));
        for broken in [&b"\xc6"[..], b"\xe5", b"\xfc\xc6"] {
            assert_eq!(set.decode(broken), None);
        }
        let written = |text| Some(bu_sys::carried(set.encode(text, false)?.as_bytes()).into_owned());
        assert_eq!(written("grß „日“…").unwrap(), b"gr\xdf ,,\xc6\xfc\"...");
        let german = set.encode("„ß“", true).unwrap();
        assert_eq!(*bu_sys::carried(german.as_bytes()), *b",,\xdf\xab");
        assert!(written("größer").is_none());
        assert_eq!(Charset::ascii().encode("plain", false).as_deref(), Some("plain"));
        assert!(Charset::ascii().encode("ß", false).is_none());
        assert_eq!(Charset::Utf8.encode("ß", false).as_deref(), Some("ß"));
        assert_eq!(Charset::Utf8.decode(b"\xff"), None);
    }
}
