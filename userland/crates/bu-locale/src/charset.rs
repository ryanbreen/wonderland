//! Character sets. A caller handling a BOM chooses the byte order before
//! decoding. Unassigned bytes never become replacement characters.
use super::east_asian::{self, Set, NAMES, SETS};
use super::tables::TABLES;

#[derive(Clone, Copy, Debug)]
pub enum Charset {
    Ascii,
    Single(&'static str, &'static [u16; 128]),
    Utf8,
    Utf16(bool),
    Utf32(bool),
    EastAsian(&'static Set),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// What starts here is no character. To go on, pass over this many bytes.
    Invalid(usize),
    /// The input ends inside a character or an escape sequence.
    Short,
}

pub fn names() -> impl Iterator<Item = &'static str> {
    [
        "ASCII", "UTF-8", "UTF-16", "UTF-16BE", "UTF-16LE", "UTF-32", "UTF-32BE", "UTF-32LE",
    ]
    .into_iter()
    .chain(TABLES.iter().map(|t| t.0))
    .chain(NAMES.iter().map(|names| names[0]))
}

/// Whether a set, by the first of its names, can be that of a locale. Programs take
/// the bytes of ASCII for its characters there, wherever they find them.
pub fn fits_locale(name: &str) -> bool {
    let wide = ["ISO-2022", "UTF-16", "UTF-32"];
    !wide.iter().any(|start| name.starts_with(start))
}

/// The other names of the East Asian sets.
pub fn aliases() -> impl Iterator<Item = &'static str> {
    NAMES.iter().flat_map(|names| &names[1..]).copied()
}

/// The names of the East Asian sets are looked up as the reference does it:
/// without the bytes that are in no name.
fn is_name(name: &str, known: &str) -> bool {
    name.bytes()
        .filter(|b| b.is_ascii_alphanumeric() || b"-_.,:/".contains(b))
        .map(|b| b.to_ascii_uppercase())
        .eq(known.bytes())
}

fn normalized(s: &str) -> impl Iterator<Item = u8> + '_ {
    s.bytes()
        .filter(|b| !matches!(b, b'-' | b'_' | b' ' | b'.'))
        .map(|b| b.to_ascii_uppercase())
}

/// The characters of the bytes from 128 in the set of MS-DOS in Western Europe,
/// for a program that needs no other set.
pub const CODE_PAGE_850: &[u16; 128] = {
    let mut at = 0;
    while !matches!(TABLES[at].0.as_bytes(), b"CP850") {
        at += 1;
    }
    TABLES[at].1
};

impl Charset {
    pub fn parse(name: &str) -> Option<Self> {
        let eq = |n: &str| normalized(name).eq(normalized(n));
        if eq("ASCII") || eq("US-ASCII") || eq("ANSI_X3.4-1968") || eq("646") {
            return Some(Self::Ascii);
        }
        if eq("UTF8") {
            return Some(Self::Utf8);
        }
        if eq("UTF16") || eq("UTF16LE") {
            return Some(Self::Utf16(false));
        }
        if eq("UTF16BE") {
            return Some(Self::Utf16(true));
        }
        if eq("UTF32") || eq("UTF32LE") || eq("UCS4LE") {
            return Some(Self::Utf32(false));
        }
        if eq("UTF32BE") || eq("UCS4BE") || eq("UCS4") {
            return Some(Self::Utf32(true));
        }
        let canonical = if eq("LATIN1") || eq("L1") || eq("ISO-IR-100") {
            "ISO-8859-1"
        } else if eq("LATIN2") || eq("L2") {
            "ISO-8859-2"
        } else if eq("LATIN9") || eq("L9") {
            "ISO-8859-15"
        } else {
            name
        };
        TABLES
            .iter()
            .find(|(n, _)| {
                normalized(n).eq(normalized(canonical))
                    || n.strip_prefix("CP").is_some_and(|id| {
                        normalized(name).eq(b"WINDOWS".iter().copied().chain(id.bytes()))
                            || id == name
                    })
            })
            .map(|&(n, t)| Self::Single(n, t))
            .or_else(|| {
                let has = |set: &&Set| set.names.iter().any(|known| is_name(name, known));
                SETS.iter().find(has).map(Self::EastAsian)
            })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ascii => "ANSI_X3.4-1968",
            Self::Utf8 => "UTF-8",
            Self::Utf16(false) => "UTF-16LE",
            Self::Utf16(true) => "UTF-16BE",
            Self::Utf32(false) => "UTF-32LE",
            Self::Utf32(true) => "UTF-32BE",
            Self::Single(n, _) => n,
            Self::EastAsian(set) => set.names[0],
        }
    }

    /// The most bytes that a character has.
    pub fn max_bytes(self) -> usize {
        match self {
            Self::Ascii | Self::Single(..) => 1,
            Self::EastAsian(set) => set.max_bytes(),
            _ => 4,
        }
    }

    pub fn unit_size(self) -> usize {
        match self {
            Self::Utf16(_) => 2,
            Self::Utf32(_) => 4,
            _ => 1,
        }
    }

    /// The first character and its length. A Decoder also knows the sets with
    /// shifts, and the pairs of characters that one code stands for.
    fn decode(self, input: &[u8]) -> Result<(char, usize), Error> {
        let first = *input.first().ok_or(Error::Short)?;
        let invalid = Error::Invalid(self.unit_size());
        match self {
            Self::EastAsian(set) => set.decode(input),
            Self::Utf8 | Self::Ascii | Self::Single(..) if first < 128 => {
                Ok((char::from(first), 1))
            }
            Self::Ascii => Err(invalid),
            Self::Single(_, map) => match map[usize::from(first) - 128] {
                0xffff => Err(invalid),
                n => char::from_u32(n.into()).map(|c| (c, 1)).ok_or(invalid),
            },
            Self::Utf8 => {
                let width = match first {
                    0xc2..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf4 => 4,
                    _ => return Err(invalid),
                };
                core::str::from_utf8(&input[..input.len().min(width)])
                    .map_err(|e| {
                        if e.error_len().is_none() {
                            Error::Short
                        } else {
                            invalid
                        }
                    })?
                    .chars()
                    .next()
                    .map(|c| (c, width))
                    .ok_or(Error::Short)
            }
            Self::Utf16(big) => {
                let word = |bytes: &[u8]| {
                    let pair = bytes.first_chunk::<2>().ok_or(Error::Short)?;
                    Ok(if big {
                        u16::from_be_bytes(*pair)
                    } else {
                        u16::from_le_bytes(*pair)
                    })
                };
                let high = word(input)?;
                if (0xd800..=0xdbff).contains(&high) {
                    let low = word(&input[2..])?;
                    char::decode_utf16([high, low])
                        .next()
                        .unwrap()
                        .map(|c| (c, 4))
                        .map_err(|_| invalid)
                } else {
                    char::from_u32(high.into()).map(|c| (c, 2)).ok_or(invalid)
                }
            }
            Self::Utf32(big) => {
                let w = *input.first_chunk::<4>().ok_or(Error::Short)?;
                char::from_u32(if big {
                    u32::from_be_bytes(w)
                } else {
                    u32::from_le_bytes(w)
                })
                .map(|c| (c, 4))
                .ok_or(invalid)
            }
        }
    }

    /// The bytes of a character. An Encoder also knows the sets with shifts, and
    /// the pairs of characters that one code stands for.
    fn encode(self, c: char, buf: &mut [u8; 4]) -> Option<&[u8]> {
        match self {
            Self::EastAsian(set) => {
                let length;
                (*buf, length) = set.encode(c)?;
                Some(&buf[..length])
            }
            Self::Utf8 => Some(c.encode_utf8(buf).as_bytes()),
            Self::Ascii | Self::Single(..) if c.is_ascii() => {
                buf[0] = c as u8;
                Some(&buf[..1])
            }
            Self::Ascii => None,
            Self::Single(_, map) => {
                let cp = u16::try_from(c as u32).ok()?;
                if cp == 0xffff {
                    return None;
                }
                buf[0] = 128 + map.iter().position(|&n| n == cp)? as u8;
                Some(&buf[..1])
            }
            Self::Utf16(big) => {
                let mut tmp = [0; 2];
                let units = c.encode_utf16(&mut tmp);
                for (&n, dest) in units.iter().zip(buf.chunks_exact_mut(2)) {
                    dest.copy_from_slice(&if big {
                        n.to_be_bytes()
                    } else {
                        n.to_le_bytes()
                    });
                }
                Some(&buf[..units.len() * 2])
            }
            Self::Utf32(big) => {
                *buf = if big {
                    (c as u32).to_be_bytes()
                } else {
                    (c as u32).to_le_bytes()
                };
                Some(buf)
            }
        }
    }
}

/// The code in use in ISO-2022-JP, RFC 1468.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shift {
    #[default]
    Ascii,
    Roman,
    Kanji,
}

/// Reads characters one after the other.
#[derive(Clone, Debug)]
pub struct Decoder {
    pub charset: Charset,
    shift: Shift,
    /// The second character of a pair, if the first one has been read.
    second: Option<char>,
}
impl Decoder {
    pub fn new(charset: Charset) -> Self {
        Self {
            charset,
            shift: Shift::Ascii,
            second: None,
        }
    }

    /// The next character of the input, which goes on where the last one ended,
    /// and how many bytes it takes. An escape sequence is no character, and the
    /// first character of a pair takes no bytes.
    pub fn next(&mut self, input: &[u8]) -> Result<(Option<char>, usize), Error> {
        if let Charset::EastAsian(set) = self.charset {
            if set.is_shifted() {
                return self.shifted(set, input);
            }
            if let Some(second) = self.second.take() {
                return Ok((Some(second), 2));
            }
            if set.has_pairs() {
                let pair = input.first_chunk().and_then(east_asian::pair);
                if let Some((first, second)) = pair {
                    self.second = Some(second);
                    return Ok((Some(first), 0));
                }
            }
        }
        self.charset.decode(input).map(|(c, n)| (Some(c), n))
    }

    fn shifted(&mut self, set: &Set, input: &[u8]) -> Result<(Option<char>, usize), Error> {
        let first = *input.first().ok_or(Error::Short)?;
        if first == 0x1b {
            let shift = match input.first_chunk().ok_or(Error::Short)? {
                b"\x1b(B" => Some(Shift::Ascii),
                b"\x1b(J" => Some(Shift::Roman),
                b"\x1b$@" | b"\x1b$B" => Some(Shift::Kanji),
                _ => None,
            };
            if let Some(shift) = shift {
                self.shift = shift;
                return Ok((None, 3));
            }
        }
        let c = match (self.shift, first) {
            (_, 0x80..) => return Err(Error::Invalid(1)),
            (Shift::Roman, b'\\') => '\u{a5}',
            (Shift::Roman, b'~') => '\u{203e}',
            (Shift::Kanji, 0x21..=0x7e) => {
                let second = *input.get(1).ok_or(Error::Short)?;
                let column = second.checked_sub(0x21).filter(|&n| n < 94);
                let cell = column.map(|n| u32::from(first - 0x21) * 94 + u32::from(n));
                let c = cell.and_then(|cell| set.read(cell));
                return c.map(|c| (Some(c), 2)).ok_or(Error::Invalid(1));
            }
            _ => char::from(first),
        };
        Ok((Some(c), 1))
    }
}

/// Writes characters one after the other.
#[derive(Clone, Debug)]
pub struct Encoder {
    pub charset: Charset,
    shift: Shift,
    /// A character that may be the first of a pair.
    first: Option<char>,
}
impl Encoder {
    pub fn new(charset: Charset) -> Self {
        Self {
            charset,
            shift: Shift::Ascii,
            first: None,
        }
    }

    /// Write a character, if the set has it.
    pub fn push(&mut self, c: char, out: &mut Vec<u8>) -> bool {
        if let Charset::EastAsian(set) = self.charset {
            if set.is_shifted() {
                return self.shifted(set, c, out);
            }
            if let Some(bytes) = self.first.and_then(|first| east_asian::paired(first, c)) {
                self.first = None;
                out.extend(bytes);
                return true;
            }
            self.release(out);
            if set.has_pairs() && matches!(c, '\u{ca}' | '\u{ea}') {
                self.first = Some(c);
                return true;
            }
        }
        let mut buffer = [0; 4];
        let bytes = self.charset.encode(c, &mut buffer);
        out.extend(bytes.unwrap_or_default());
        bytes.is_some()
    }

    fn release(&mut self, out: &mut Vec<u8>) {
        if let Some(first) = self.first.take() {
            let bytes = self.charset.encode(first, &mut [0; 4]).map(<[u8]>::to_vec);
            out.extend(bytes.unwrap_or_default());
        }
    }

    fn shifted(&mut self, set: &Set, c: char, out: &mut Vec<u8>) -> bool {
        let (shift, bytes, length) = match c {
            '\u{a5}' => (Shift::Roman, *b"\\\0\0\0", 1),
            '\u{203e}' => (Shift::Roman, *b"~\0\0\0", 1),
            _ => match set.encode(c) {
                // These are the same in the Roman set. The others that do not
                // print and the space return to ASCII, as in the reference.
                Some((bytes, 1))
                    if self.shift == Shift::Roman
                        && c.is_ascii_graphic()
                        && !matches!(c, '\\' | '~') =>
                {
                    (Shift::Roman, bytes, 1)
                }
                Some((bytes, 1)) => (Shift::Ascii, bytes, 1),
                Some((bytes, length)) => (Shift::Kanji, bytes, length),
                None => return false,
            },
        };
        self.turn(shift, out);
        out.extend(&bytes[..length]);
        true
    }

    fn turn(&mut self, shift: Shift, out: &mut Vec<u8>) {
        if self.shift != shift {
            out.extend(match shift {
                Shift::Ascii => b"\x1b(B",
                Shift::Roman => b"\x1b(J",
                Shift::Kanji => b"\x1b$B",
            });
            self.shift = shift;
        }
    }

    /// Write what is held back, and return to ASCII.
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        self.release(out);
        self.turn(Shift::Ascii, out);
    }
}

/// The bytes of a text, unless the set lacks one of its characters.
pub fn encode(charset: Charset, text: &str) -> Option<Vec<u8>> {
    let mut encoder = Encoder::new(charset);
    let mut out = Vec::with_capacity(text.len());
    if !text.chars().all(|c| encoder.push(c, &mut out)) {
        return None;
    }
    encoder.finish(&mut out);
    Some(out)
}
