//! Character sets. A caller handling a BOM chooses the byte order before
//! decoding. Unassigned bytes never become replacement characters.
use super::east_asian::{self, Set, NAMES, SETS};
use super::extra::{Extra, State};
use super::tables::TABLES;
use super::{korean, single_byte, utf7};

#[derive(Clone, Copy, Debug)]
pub enum Charset {
    Ascii,
    Single(&'static str, &'static [u16; 128]),
    /// A set of single_byte.tsv. Some have other characters in the bytes of ASCII.
    Byte(u8),
    /// UTF-7, or that of the names of mailboxes.
    Utf7(bool),
    Ucs2(bool),
    Iso2022Kr,
    Johab,
    Utf8,
    Utf16(bool),
    Utf32(bool),
    EastAsian(&'static Set),
    /// One that only `extra::parse` knows.
    Extra(&'static Extra),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// What starts here is no character. To go on, pass over this many bytes.
    Invalid(usize),
    /// The input ends inside a character or an escape sequence.
    Short,
}

pub fn names() -> impl Iterator<Item = &'static str> {
    let first = single_byte::names().filter_map(|mut names| names.next());
    first.chain(NAMES.iter().map(|names| names[0]))
}

/// Whether a set, by the first of its names, can be that of a locale. Programs take
/// the bytes of ASCII for its characters there, wherever they find them.
pub fn fits_locale(name: &str) -> bool {
    let wide = ["ISO-2022", "UTF-16", "UTF-32", "UTF-7", "UCS-2", "UNICODE"];
    !wide.iter().any(|start| name.starts_with(start)) && single_byte::has_ascii(name)
}

/// Whether the text of a set begins with a mark of its order.
pub fn has_mark(name: &str) -> bool {
    let marked = ["UTF-16", "UTF16", "UTF-32", "UTF32", "UNICODE", "CSUNICODE"];
    marked.iter().any(|set| set.eq_ignore_ascii_case(name))
}

/// The other names of the sets.
pub fn aliases() -> impl Iterator<Item = &'static str> {
    let others = single_byte::names().flat_map(|names| names.skip(1));
    others.chain(NAMES.iter().flat_map(|names| &names[1..]).copied())
}

/// Names are looked up as the reference does it, once the common ones are not found:
/// without the bytes that are in no name.
pub(crate) fn is_name(name: &str, known: &str) -> bool {
    // A caller may have taken the slash at the end for an empty list of modes.
    let known = known.strip_suffix('/').unwrap_or(known);
    let name = name.strip_suffix('/').unwrap_or(name);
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
        Self::common(name).or_else(|| {
            let has = |set: &&Set| set.names.iter().any(|known| is_name(name, known));
            if let Some(set) = SETS.iter().find(has) {
                return Some(Self::EastAsian(set));
            }
            match single_byte::find(|known| is_name(name, known))? {
                (Some(set), _) => Some(Self::Byte(set)),
                (None, "UTF-7") => Some(Self::Utf7(false)),
                (None, "UTF-7-IMAP") => Some(Self::Utf7(true)),
                (None, "UCS-2" | "UNICODE") => Some(Self::Ucs2(false)),
                (None, "UCS-2BE") => Some(Self::Ucs2(true)),
                (None, "ISO-2022-KR") => Some(Self::Iso2022Kr),
                (None, "JOHAB") => Some(Self::Johab),
                (None, first) => Self::common(first),
            }
        })
    }

    /// The sets that have a table of their own, by names in any spelling.
    fn common(name: &str) -> Option<Self> {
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
            Self::Byte(set) => single_byte::name(set),
            Self::Utf7(false) => "UTF-7",
            Self::Utf7(true) => "UTF-7-IMAP",
            Self::Ucs2(false) => "UCS-2",
            Self::Ucs2(true) => "UCS-2BE",
            Self::Iso2022Kr => "ISO-2022-KR",
            Self::Johab => "JOHAB",
            Self::EastAsian(set) => set.names[0],
            Self::Extra(set) => set.names[0],
        }
    }

    /// For a set whose text can begin with a mark of its order: the set in the order of
    /// this text's mark, and how many bytes the mark takes.
    pub fn by_mark(self, text: &[u8]) -> Option<(Self, usize)> {
        let orders = match self {
            Self::Ucs2(_) => [Self::Ucs2(false), Self::Ucs2(true)],
            Self::Utf16(_) => [Self::Utf16(false), Self::Utf16(true)],
            Self::Utf32(_) => [Self::Utf32(false), Self::Utf32(true)],
            _ => return None,
        };
        let width = self.unit_size();
        let mut orders = orders.into_iter();
        let order = orders.find(|set| set.decode(text) == Ok(('\u{feff}', width)))?;
        Some((order, width))
    }

    /// The most bytes that a character has in the set's published map. That of TCVN has a
    /// letter and its mark as one character, and those of CP1255 and CP1258 have not.
    pub fn max_bytes(self) -> usize {
        match self {
            Self::Byte(set) if self.marks() > 0 || single_byte::has_accents(set) => 2,
            Self::Ascii | Self::Single(..) | Self::Byte(_) => 1,
            Self::Ucs2(_) | Self::Johab => 2,
            Self::EastAsian(set) => set.max_bytes(),
            _ => 4,
        }
    }

    pub fn unit_size(self) -> usize {
        match self {
            Self::Utf16(_) | Self::Ucs2(_) => 2,
            Self::Utf32(_) => 4,
            _ => 1,
        }
    }

    /// How many marks can follow a letter to make another character. In the page for
    /// Hebrew a letter has a dot in it, and one for its sound.
    fn marks(self) -> u8 {
        match self {
            Self::Single("CP1255", _) => 2,
            Self::Single("CP1258", _) => 1,
            Self::Byte(set) if single_byte::name(set).starts_with("TCVN") => 1,
            _ => 0,
        }
    }

    /// Whether the set has neither shifts nor pairs of characters with one code.
    fn is_plain(self) -> bool {
        match self {
            Self::EastAsian(set) => !set.is_shifted() && !set.has_pairs(),
            Self::Extra(set) => set.is_plain,
            Self::Utf7(_) | Self::Iso2022Kr => false,
            _ => true,
        }
    }

    /// The first character and its length. A Decoder also knows the sets with
    /// shifts, and the pairs of characters that one code stands for.
    fn decode(self, input: &[u8]) -> Result<(char, usize), Error> {
        let first = *input.first().ok_or(Error::Short)?;
        let invalid = Error::Invalid(self.unit_size());
        match self {
            Self::EastAsian(set) => set.decode(input),
            Self::Extra(set) => {
                let (c, length) = (set.read)(&mut State::default(), input)?;
                c.map(|c| (c, length)).ok_or(invalid)
            }
            Self::Utf8 | Self::Ascii | Self::Single(..) if first < 128 => {
                Ok((char::from(first), 1))
            }
            Self::Ascii => Err(invalid),
            Self::Single(_, map) => match map[usize::from(first) - 128] {
                0xffff => Err(invalid),
                n => char::from_u32(n.into()).map(|c| (c, 1)).ok_or(invalid),
            },
            Self::Byte(set) if single_byte::is_accent(set, first) => {
                let letter = *input.get(1).ok_or(Error::Short)?;
                let c = single_byte::read_accented(set, first, letter);
                // What follows an accent goes with it, unless it is none of ASCII's signs.
                let is_sign = (b' '..=0x7f).contains(&letter);
                c.map(|c| (c, 2))
                    .ok_or(if is_sign { Error::Invalid(2) } else { invalid })
            }
            Self::Byte(set) => {
                let c = single_byte::read(set, first);
                c.map(|c| (c, 1)).ok_or(invalid)
            }
            Self::Utf7(mailbox) => {
                let (c, length) = utf7::Run::default().next(mailbox, input)?;
                c.map(|c| (c, length)).ok_or(invalid)
            }
            Self::Iso2022Kr if first < 128 => Ok((char::from(first), 1)),
            Self::Iso2022Kr => Err(invalid),
            Self::Johab => korean::read_johab(input),
            Self::Ucs2(big) => {
                let (c, length) = Self::Utf16(big).decode(input).map_err(|_| match input {
                    [_, _, ..] => invalid,
                    _ => Error::Short,
                })?;
                let is_one = length == 2;
                is_one.then_some((c, length)).ok_or(invalid)
            }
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
                let Some(at) = map.iter().position(|&n| n == cp) else {
                    return self.apart(c, buf);
                };
                buf[0] = 128 + at as u8;
                Some(&buf[..1])
            }
            Self::Byte(set) => {
                if let Some(byte) = single_byte::write(set, c) {
                    buf[0] = byte;
                    return Some(&buf[..1]);
                }
                if let Some(bytes) = single_byte::write_accented(set, c) {
                    buf[..2].copy_from_slice(&bytes);
                    return Some(&buf[..2]);
                }
                self.apart(c, buf)
            }
            Self::Utf7(_) | Self::Iso2022Kr | Self::Extra(_) => None,
            Self::Johab => {
                let ([first, second], length) = korean::write_johab(c)?;
                (buf[0], buf[1]) = (first, second);
                Some(&buf[..length])
            }
            Self::Ucs2(_) if c > '\u{ffff}' => None,
            Self::Ucs2(big) => Self::Utf16(big).encode(c, buf),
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

    /// The bytes of a letter and the marks that follow it, for a character that the
    /// set has no byte for.
    fn apart(self, c: char, buf: &mut [u8; 4]) -> Option<&[u8]> {
        let is_vietnamese = match (self, c) {
            _ if self.marks() == 0 => return None,
            // Those are read there, but not written, as in the reference.
            (Self::Byte(_), '\u{1e4c}' | '\u{1e4d}' | '\u{1e78}' | '\u{1e79}') => return None,
            _ => matches!(self, Self::Single("CP1258", _)),
        };
        let one = |c| {
            let mut buf = [0; 4];
            let bytes = self.encode(c, &mut buf)?;
            Some((bytes.len(), buf))
        };
        let (length, bytes) = match c {
            // Unicode has these twice.
            '\u{340}' if is_vietnamese => one('\u{300}')?,
            '\u{341}' if is_vietnamese => one('\u{301}')?,
            '\u{1fee}' => one('\u{385}')?,
            _ => single_byte::decompose(c).find_map(|[letter, mark]| {
                let ((length, mut bytes), (_, last)) = (one(letter)?, one(mark)?);
                *bytes.get_mut(length)? = last[0];
                Some((length + 1, bytes))
            })?,
        };
        *buf = bytes;
        Some(&buf[..length])
    }
}

/// The code in use in ISO-2022-JP, RFC 1468, or ISO-2022-KR, which has two.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shift {
    #[default]
    Ascii,
    Roman,
    Double,
}

/// Reads characters one after the other.
#[derive(Clone, Debug)]
pub struct Decoder {
    pub charset: Charset,
    shift: Shift,
    /// The second character of a pair, if the first one has been read.
    second: Option<char>,
    run: utf7::Run,
    marks: u8,
    state: State,
}
impl Decoder {
    pub fn new(charset: Charset) -> Self {
        Self {
            charset,
            shift: Shift::Ascii,
            second: None,
            run: utf7::Run::default(),
            marks: charset.marks(),
            state: State::default(),
        }
    }

    /// Whether each character is read for itself, whatever came before it or follows.
    pub fn is_plain(&self) -> bool {
        self.marks == 0 && self.charset.is_plain()
    }

    /// Whether the input so far ends inside a character, though each byte was taken.
    pub fn is_cut(&self) -> bool {
        self.run.is_cut()
    }

    /// Whether any character can become another one by what comes after it.
    pub fn looks_ahead(&self) -> bool {
        self.marks > 0 || matches!(self.charset, Charset::Extra(_))
    }

    /// Whether what comes after a character can make another one of it.
    pub fn goes_on(&self, c: char) -> bool {
        if let Charset::Extra(set) = self.charset {
            return (set.goes_on)(c);
        }
        self.marks > 0 && single_byte::is_letter(c)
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
        if let Charset::Extra(set) = self.charset {
            return (set.read)(&mut self.state, input);
        }
        if let Charset::Utf7(mailbox) = self.charset {
            return self.run.next(mailbox, input);
        }
        if let Charset::Iso2022Kr = self.charset {
            return self.korean(input);
        }
        let (mut c, mut length) = self.charset.decode(input)?;
        for _ in 0..self.marks {
            let Ok((mark, 1)) = self.charset.decode(&input[length..]) else {
                break;
            };
            let Some(whole) = single_byte::compose(c, mark) else {
                break;
            };
            (c, length) = (whole, length + 1);
        }
        Ok((Some(c), length))
    }

    fn korean(&mut self, input: &[u8]) -> Result<(Option<char>, usize), Error> {
        match *input.first().ok_or(Error::Short)? {
            korean::OUT => self.shift = Shift::Double,
            korean::IN => self.shift = Shift::Ascii,
            _ if input.starts_with(korean::HEADER) => return Ok((None, korean::HEADER.len())),
            _ if korean::HEADER.starts_with(input) => return Err(Error::Short),
            _ => {
                let found = match self.shift {
                    Shift::Double => korean::read(input),
                    _ => self.charset.decode(input),
                };
                return found.map(|(c, length)| (Some(c), length));
            }
        }
        Ok((None, 1))
    }

    fn shifted(&mut self, set: &Set, input: &[u8]) -> Result<(Option<char>, usize), Error> {
        let first = *input.first().ok_or(Error::Short)?;
        if first == 0x1b {
            let shift = match input.first_chunk().ok_or(Error::Short)? {
                b"\x1b(B" => Some(Shift::Ascii),
                b"\x1b(J" => Some(Shift::Roman),
                b"\x1b$@" | b"\x1b$B" => Some(Shift::Double),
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
            (Shift::Double, 0x21..=0x7e) => {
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
    run: utf7::Run,
    has_header: bool,
    state: State,
}
impl Encoder {
    pub fn new(charset: Charset) -> Self {
        Self {
            charset,
            shift: Shift::Ascii,
            first: None,
            run: utf7::Run::default(),
            has_header: false,
            state: State::default(),
        }
    }

    /// Whether each character is written for itself, whatever came before it or follows.
    pub fn is_plain(&self) -> bool {
        self.charset.is_plain()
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
        if let Charset::Extra(set) = self.charset {
            return (set.write)(&mut self.state, c, out);
        }
        if let Charset::Utf7(mailbox) = self.charset {
            self.run.push(mailbox, c, out);
            return true;
        }
        if let Charset::Iso2022Kr = self.charset {
            self.begin(out);
            let double = korean::write(c);
            let is_there = c.is_ascii() || double.is_some();
            if is_there {
                let shift = double.map_or(Shift::Ascii, |_| Shift::Double);
                self.turn(shift, out);
                out.extend(double.as_ref().map_or(&[c as u8][..], |bytes| bytes));
            }
            return is_there;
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
                Some((bytes, length)) => (Shift::Double, bytes, length),
                None => return false,
            },
        };
        self.turn(shift, out);
        out.extend(&bytes[..length]);
        true
    }

    /// The header of ISO-2022-KR, once.
    fn begin(&mut self, out: &mut Vec<u8>) {
        if !self.has_header && matches!(self.charset, Charset::Iso2022Kr) {
            out.extend(korean::HEADER);
        }
        self.has_header = true;
    }

    fn turn(&mut self, shift: Shift, out: &mut Vec<u8>) {
        let is_korean = matches!(self.charset, Charset::Iso2022Kr);
        if self.shift != shift {
            out.extend::<&[u8]>(match shift {
                Shift::Ascii if is_korean => &[korean::IN],
                _ if is_korean => &[korean::OUT],
                Shift::Ascii => b"\x1b(B",
                Shift::Roman => b"\x1b(J",
                Shift::Double => b"\x1b$B",
            });
            self.shift = shift;
        }
    }

    /// Write what is held back, and return to ASCII.
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        self.release(out);
        self.begin(out);
        self.turn(Shift::Ascii, out);
        if let Charset::Extra(set) = self.charset {
            (set.finish)(&mut self.state, out);
        }
        if let Charset::Utf7(mailbox) = self.charset {
            self.run.close(mailbox, None, out);
        }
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
