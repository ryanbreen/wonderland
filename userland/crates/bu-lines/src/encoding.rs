//! How a file writes its characters: Vim's reference manual, encoding-names, fileencoding,
//! fileencodings, bomb, and ++bad. In the editor the text is UTF-8.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Encoding {
    /// The bytes stay as they are.
    #[default]
    Plain,
    Utf8,
    Latin1,
    /// ISO/IEC 8859-15.
    Latin9,
    /// Windows code page 1252.
    Cp1252,
    Utf16,
    Utf16Le,
    Ucs2,
    Ucs2Le,
}
use Encoding::*;

/// The other names of an encoding come after the one that shows.
const NAMES: &[(Encoding, &[&str])] = &[
    (Plain, &[""]),
    (Utf8, &["utf-8", "utf8", "default"]),
    (
        Latin1,
        &["latin1", "latin-1", "iso-8859-1", "iso8859-1", "ansi"],
    ),
    (Latin9, &["iso-8859-15", "iso8859-15", "latin9"]),
    (Cp1252, &["cp1252", "8bit-cp1252"]),
    (Utf16, &["utf-16", "utf16", "utf-16be"]),
    (Utf16Le, &["utf-16le", "utf16le"]),
    (Ucs2, &["ucs-2", "ucs2", "ucs-2be"]),
    (Ucs2Le, &["ucs-2le", "ucs2le"]),
];

/// The characters of cp1252 from 0x80 on. Those with no character have the same number.
const CP1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];
/// Where ISO/IEC 8859-15 has other characters than ISO/IEC 8859-1.
const LATIN9: [(u8, char); 8] = [
    (0xa4, '€'),
    (0xa6, 'Š'),
    (0xa8, 'š'),
    (0xb4, 'Ž'),
    (0xb8, 'ž'),
    (0xbc, 'Œ'),
    (0xbd, 'œ'),
    (0xbe, 'Ÿ'),
];
const MARK: char = '\u{feff}';

/// What takes the place of a byte that is no character.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Bad {
    #[default]
    Keep,
    Drop,
    Put(u8),
}

impl Encoding {
    pub(crate) fn from_name(name: &[u8]) -> Option<Self> {
        let name = name.to_ascii_lowercase();
        let same = |known: &&str| known.as_bytes() == name;
        let found = NAMES
            .iter()
            .find(|(_, names)| names.iter().any(|n| same(&n)));
        found.map(|(encoding, _)| *encoding)
    }
    pub(crate) fn name(self) -> &'static str {
        let found = NAMES.iter().find(|(encoding, _)| *encoding == self);
        found.map_or("", |(_, names)| names[0])
    }
    /// Whether the text of a file in it is another one than its bytes.
    pub(crate) fn converts(self) -> bool {
        !matches!(self, Plain | Utf8)
    }
    /// The encoding whose mark is at the start of a file, and the length of the mark.
    pub(crate) fn marked(data: &[u8]) -> Option<(Self, usize)> {
        let known = [Utf8, Utf16, Utf16Le];
        let marks = known.map(|encoding| (encoding, encoding.mark()));
        let found = marks.into_iter().find(|(_, mark)| data.starts_with(mark));
        found.map(|(encoding, mark)| (encoding, mark.len()))
    }
    pub(crate) fn mark(self) -> Vec<u8> {
        match self {
            Utf16 | Utf16Le | Ucs2 | Ucs2Le => self.unit(MARK as u16).to_vec(),
            Utf8 | Plain => MARK.to_string().into_bytes(),
            _ => Vec::new(),
        }
    }
    fn unit(self, unit: u16) -> [u8; 2] {
        match self {
            Utf16Le | Ucs2Le => unit.to_le_bytes(),
            _ => unit.to_be_bytes(),
        }
    }

    /// The text of a file that has only characters of the encoding.
    pub(crate) fn decode(self, data: &[u8]) -> Option<Vec<u8>> {
        let chars = |char: fn(u8) -> char| {
            let mut text = String::with_capacity(data.len() + data.len() / 8);
            text.extend(data.iter().map(|&b| char(b)));
            Some(text.into_bytes())
        };
        match self {
            Plain | Utf8 => None,
            Latin1 => chars(char::from),
            Latin9 => chars(|b| {
                let other = LATIN9.iter().find(|(at, _)| *at == b);
                other.map_or(b.into(), |(_, char)| *char)
            }),
            Cp1252 => chars(|b| match b {
                0x80..0xa0 => CP1252[usize::from(b - 0x80)],
                b => b.into(),
            }),
            Utf16 | Utf16Le | Ucs2 | Ucs2Le => {
                let pairs = data.chunks_exact(2);
                let whole = pairs.remainder().is_empty();
                let little = matches!(self, Utf16Le | Ucs2Le);
                let units = pairs.map(|pair| match little {
                    true => u16::from_le_bytes([pair[0], pair[1]]),
                    false => u16::from_be_bytes([pair[0], pair[1]]),
                });
                let text: Result<String, _> = char::decode_utf16(units).collect();
                text.ok().filter(|_| whole).map(String::into_bytes)
            }
        }
    }

    /// What the file gets for a text, or the line with a character that it cannot have.
    pub(crate) fn encode(self, text: &[u8]) -> Result<Vec<u8>, usize> {
        let mut data = Vec::with_capacity(text.len());
        let line = |at| text[..at].iter().filter(|&&b| b == b'\n').count() + 1;
        let known = std::str::from_utf8(text).map_err(|e| line(e.valid_up_to()))?;
        for (at, char) in known.char_indices() {
            let code = u32::from(char);
            let byte = match self {
                Utf16 | Utf16Le => {
                    let units = &mut [0; 2];
                    let units = char.encode_utf16(units).iter();
                    data.extend(units.flat_map(|&unit| self.unit(unit)));
                    continue;
                }
                Ucs2 | Ucs2Le => {
                    let unit = u16::try_from(code).map_err(|_| line(at))?;
                    data.extend(self.unit(unit));
                    continue;
                }
                Latin9 if LATIN9.iter().any(|&(_, other)| other == char) => {
                    let found = LATIN9.iter().find(|(_, other)| *other == char);
                    found.map(|(b, _)| *b)
                }
                Latin9 if LATIN9.iter().any(|&(b, _)| u32::from(b) == code) => None,
                Cp1252 if !(0..0x80).contains(&code) && !(0xa0..0x100).contains(&code) => {
                    let at = CP1252.iter().position(|&other| other == char);
                    at.map(|at| at as u8 + 0x80)
                }
                _ => u8::try_from(code).ok(),
            };
            data.push(byte.ok_or_else(|| line(at))?);
        }
        Ok(data)
    }
}

/// The encodings that an option names, or the first name that is not here. A mark at the
/// start of the file is one of them, as None.
pub(crate) fn encodings(list: &[u8]) -> Result<Vec<Option<Encoding>>, &[u8]> {
    let names = list.split(|&b| b == b',').filter(|name| !name.is_empty());
    names
        .map(|name| match name {
            b"ucs-bom" => Ok(None),
            _ => Encoding::from_name(name).map(Some).ok_or(name),
        })
        .collect()
}

/// Deal with the bytes of a text that are not UTF-8. Returns the line of the first one.
pub(crate) fn repair(data: &mut Vec<u8>, bad: Bad) -> Option<usize> {
    let first = std::str::from_utf8(data).err()?.valid_up_to();
    let line = data[..first].iter().filter(|&&b| b == b'\n').count() + 1;
    if bad != Bad::Keep {
        let mut text = Vec::with_capacity(data.len());
        for chunk in data.utf8_chunks() {
            text.extend_from_slice(chunk.valid().as_bytes());
            if let Bad::Put(b) = bad {
                text.resize(text.len() + chunk.invalid().len(), b);
            }
        }
        *data = text;
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_in_an_encoding_comes_back_as_it_was() {
        for (encoding, bytes, text) in [
            (Latin1, &b"caf\xe9 \x80\n"[..], "café \u{80}\n"),
            (Latin9, b"\xa4 \xe9 \xa5", "€ é ¥"),
            (Cp1252, b"\x80 \x81 \xe9 \x99", "€ \u{81} é ™"),
            (Utf16, b"\0h\xd8\x3d\xde\x00\0\n", "h😀\n"),
            (Utf16Le, b"h\0\x3d\xd8\x00\xde\n\0", "h😀\n"),
            (Ucs2, b"\x20\xac", "€"),
        ] {
            assert_eq!(encoding.decode(bytes).as_deref(), Some(text.as_bytes()));
            assert_eq!(encoding.encode(text.as_bytes()), Ok(bytes.to_vec()));
        }
        for (encoding, text) in [
            (Latin1, &b"a\n\xe2\x82\xac"[..]),
            (Latin9, "\n¤".as_bytes()),
            (Cp1252, "\nΩ".as_bytes()),
            (Ucs2, "\n😀".as_bytes()),
            (Latin1, b"\n\xff"),
        ] {
            assert_eq!(encoding.encode(text), Err(2), "{encoding:?}");
        }
        assert_eq!(Utf16.decode(b"\xd8\x3d"), None);
        assert_eq!(Utf16.decode(b"\0a\0"), None);
    }
}
