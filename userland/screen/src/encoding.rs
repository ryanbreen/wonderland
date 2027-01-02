//! How programs in windows, and terminals, write their characters.
use bu_locale::charset::{Charset, Decoder, Encoder, Error};
use std::borrow::Cow;

/// A place in `ALL`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Encoding(u8);

/// The names of the encodings here, and those of their published character sets.
const ALL: [(&str, &str); 22] = [
    ("UTF-8", ""),
    ("ISO8859-1", ""),
    ("eucJP", "EUC-JP"),
    ("SJIS", "SJIS"),
    ("eucKR", "EUC-KR"),
    ("eucCN", "GB2312"),
    ("Big5", "BIG5"),
    ("GBK", "GBK"),
    ("KOI8-R", "KOI8-R"),
    ("KOI8-U", "KOI8-U"),
    ("CP1251", "CP1251"),
    ("ISO8859-2", "ISO-8859-2"),
    ("ISO8859-3", "ISO-8859-3"),
    ("ISO8859-4", "ISO-8859-4"),
    ("ISO8859-5", "ISO-8859-5"),
    ("ISO8859-6", "ISO-8859-6"),
    ("ISO8859-7", "ISO-8859-7"),
    ("ISO8859-8", "ISO-8859-8"),
    ("ISO8859-9", "ISO-8859-9"),
    ("ISO8859-10", "ISO-8859-10"),
    ("ISO8859-15", "ISO-8859-15"),
    ("jis", "ISO-2022-JP"),
];

/// No escape sequence that is passed over is longer.
const LONGEST: usize = 1 << 16;

impl Encoding {
    pub const UTF8: Self = Self(0);
    pub const LATIN1: Self = Self(1);

    pub fn named(name: &str) -> Option<Self> {
        let plain = |name: &str| name.to_ascii_lowercase().replace(['-', '_'], "");
        let name = plain(name);
        let name = match name.as_str() {
            "c" | "88591" | "latin1" => "iso88591",
            "euc" => "eucjp",
            "koi8" => "koi8r",
            name => name,
        };
        (0..)
            .zip(ALL)
            .find(|(_, (own, _))| plain(own) == name)
            .map(|(at, _)| Self(at))
    }

    /// The encoding of a locale such as `ja_JP.eucJP@x`: that of its files, if it is installed, or else the one in its name.
    /// macOS has a locale that is only called UTF-8, and its users bring that name to other systems.
    pub fn of_locale(locale: &str, installed: Option<&str>) -> Self {
        let named = || {
            locale
                .split_once('.')
                .map_or("", |(_, set)| set.split('@').next().unwrap_or_default())
        };
        let set = installed.unwrap_or_else(|| {
            if Self::named(locale) == Some(Self::UTF8) {
                locale
            } else {
                named()
            }
        });
        Self::named(match set.to_ascii_lowercase().as_str() {
            "shift_jis" | "shiftjis" => "SJIS",
            "gb2312" => "eucCN",
            "windows-1251" => "CP1251",
            _ => set,
        })
        .unwrap_or(Self::LATIN1)
    }

    /// As a number for the server, which is of the same program. It is never 0.
    pub fn number(self) -> u32 {
        u32::from(self.0) + 1
    }
    pub fn numbered(number: u32) -> Option<Self> {
        u8::try_from(number.checked_sub(1)?)
            .ok()
            .filter(|&at| usize::from(at) < ALL.len())
            .map(Self)
    }

    /// The name for the status line. Latin 1 has none.
    pub fn name(self) -> &'static str {
        if self == Self::LATIN1 {
            ""
        } else {
            ALL[usize::from(self.0)].0
        }
    }

    /// Whether escape sequences choose what the next bytes are.
    fn is_shifted(self) -> bool {
        self.name() == "jis"
    }

    /// Whether it is neither of the two that need no table.
    pub fn has_table(self) -> bool {
        self.0 > 1
    }

    /// Whether a character is one byte here, as lines and boxes are in KOI8-R.
    pub fn has_byte(self, c: char) -> bool {
        let mut text = [0; 4];
        let bytes = self.write(c.encode_utf8(&mut text).as_bytes());
        bytes.len() == 1 && (*bytes != *b"?" || c == '?')
    }

    fn charset(self) -> Charset {
        Charset::parse(ALL[usize::from(self.0)].1).unwrap_or(Charset::Ascii)
    }

    /// A whole text in UTF-8.
    pub fn read(self, bytes: &[u8]) -> Vec<u8> {
        let mut reader = Reader::default();
        let mut out = reader.read(self, bytes).into_owned();
        if !reader.rest.is_empty() {
            out.extend("\u{fffd}".bytes());
        }
        out
    }

    /// A text in UTF-8, for a program with this encoding. Bytes that are no UTF-8 stay.
    pub fn write(self, bytes: &[u8]) -> Cow<'_, [u8]> {
        self.recode(bytes, |_| 1)
    }

    /// The same for a terminal, on which what takes the place of a character is as wide.
    pub fn draw(self, bytes: &[u8]) -> Cow<'_, [u8]> {
        self.recode(bytes, bu_mux::text::columns)
    }

    fn recode(self, bytes: &[u8], width: fn(char) -> usize) -> Cow<'_, [u8]> {
        if self == Self::UTF8 || bytes.is_ascii() {
            return Cow::Borrowed(bytes);
        }
        let mut encoder = self.has_table().then(|| Encoder::new(self.charset()));
        let has_ascii = !self.is_shifted();
        let mut out = Vec::with_capacity(bytes.len());
        for chunk in bytes.utf8_chunks() {
            for c in chunk.valid().chars() {
                match &mut encoder {
                    None => out.push(u8::try_from(u32::from(c)).unwrap_or(b'?')),
                    // The published set of SJIS has two other characters there, and a shell needs these.
                    Some(_) if has_ascii && c.is_ascii() => out.push(c as u8),
                    Some(encoder) => {
                        if !encoder.push(c, &mut out) {
                            for _ in 0..width(c) {
                                encoder.push('?', &mut out);
                            }
                        }
                    }
                }
            }
            if let Some(encoder) = &mut encoder {
                encoder.finish(&mut out);
            }
            out.extend_from_slice(chunk.invalid());
        }
        Cow::Owned(out)
    }
}

/// What came of a character or an escape sequence at the end of the last bytes, and what those before them began.
#[derive(Default)]
pub struct Reader {
    decoder: Option<(Encoding, Decoder)>,
    rest: Vec<u8>,
}

impl Reader {
    /// Whether an escape sequence began and did not end. The key Escape alone looks like that too.
    pub fn is_in_sequence(&self) -> bool {
        self.rest.first() == Some(&27)
    }

    /// What came of that sequence, which is no longer waited for.
    pub fn give_up(&mut self) -> Vec<u8> {
        String::from_utf8_lossy(&std::mem::take(&mut self.rest))
            .into_owned()
            .into_bytes()
    }

    /// What a program or a terminal wrote, in UTF-8.
    pub fn read<'a>(&mut self, encoding: Encoding, bytes: &'a [u8]) -> Cow<'a, [u8]> {
        if !encoding.has_table() {
            self.decoder = None;
            self.rest.clear();
            return if encoding == Encoding::UTF8 {
                Cow::Borrowed(bytes)
            } else {
                widened(bytes)
            };
        }
        if self
            .decoder
            .as_ref()
            .is_none_or(|(own, _)| *own != encoding)
        {
            (self.decoder, self.rest) = (
                Some((encoding, Decoder::new(encoding.charset()))),
                Vec::new(),
            );
        }
        let Some((_, decoder)) = &mut self.decoder else {
            return Cow::Borrowed(bytes);
        };
        let is_shifted = encoding.is_shifted();
        if self.rest.is_empty() && !is_shifted && bytes.is_ascii() {
            return Cow::Borrowed(bytes);
        }
        self.rest.extend_from_slice(bytes);
        let mut input = &self.rest[..];
        let mut out = Vec::with_capacity(input.len() * 3 / 2);
        while let Some(&first) = input.first() {
            // The letters of a sequence for the terminal are no characters of two bytes, whatever came before them.
            if first == 27 && is_shifted {
                match sequence(input) {
                    Some(0) => {}
                    Some(length) => {
                        out.extend_from_slice(String::from_utf8_lossy(&input[..length]).as_bytes());
                        input = &input[length..];
                        continue;
                    }
                    None => break,
                }
            }
            if first < 128 && !is_shifted {
                out.push(first);
                input = &input[1..];
                continue;
            }
            match decoder.next(input) {
                Ok((c, length)) => {
                    if let Some(c) = c {
                        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                    }
                    input = &input[length..];
                }
                Err(Error::Short) => break,
                Err(Error::Invalid(length)) => {
                    out.extend("\u{fffd}".bytes());
                    input = &input[length.clamp(1, input.len())..];
                }
            }
        }
        let used = self.rest.len() - input.len();
        self.rest.drain(..used);
        Cow::Owned(out)
    }
}

/// How many bytes at the end are the beginning of a character in UTF-8 that goes on.
pub fn unfinished(bytes: &[u8]) -> usize {
    let is_cut = |&length: &usize| {
        length <= bytes.len()
            && std::str::from_utf8(&bytes[bytes.len() - length..])
                .is_err_and(|error| error.valid_up_to() == 0 && error.error_len().is_none())
    };
    (1..4).find(is_cut).unwrap_or(0)
}

/// The same bytes, with `?` for each that belongs to no character in UTF-8.
pub fn legible(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        out.extend_from_slice(chunk.valid().as_bytes());
        if !chunk.invalid().is_empty() {
            out.push(b'?');
        }
    }
    out
}

/// How long the escape sequence is that a text begins with: 0 for one that chooses a set of characters, and nothing if there is no end of it yet.
fn sequence(input: &[u8]) -> Option<usize> {
    let end = match input.get(1)? {
        b'$' | b'(' => return (input.len() > 2).then_some(0),
        b'[' => input[2..]
            .iter()
            .position(|byte| !(b' '..=b'?').contains(byte))
            .map(|at| at + 3),
        b']' | b'P' | b'^' | b'_' | b'k' | b'X' => {
            (2..input.len()).find_map(|at| match input[at] {
                7 => Some(at + 1),
                b'\\' if input[at - 1] == 27 && at > 2 => Some(at + 1),
                _ => None,
            })
        }
        _ => input[1..]
            .iter()
            .position(|byte| !(b' '..=b'/').contains(byte))
            .map(|at| at + 2),
    };
    end.or((input.len() > LONGEST).then_some(1))
}

/// Latin 1 in UTF-8.
pub fn widened(bytes: &[u8]) -> Cow<'_, [u8]> {
    if bytes.is_ascii() {
        return Cow::Borrowed(bytes);
    }
    Cow::Owned(
        bytes
            .iter()
            .map(|&byte| char::from(byte))
            .collect::<String>()
            .into_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_has_its_characters() {
        for (at, (name, _)) in ALL.iter().enumerate() {
            let encoding = Encoding::named(name).unwrap();
            assert_eq!(usize::from(encoding.0), at);
            assert_eq!(Encoding::numbered(encoding.number()), Some(encoding));
            assert!(
                !encoding.has_table() || !matches!(encoding.charset(), Charset::Ascii),
                "{name}"
            );
        }
        let names = [
            "UTF-8",
            "utf8",
            "c",
            "KOI8",
            "EUC-JP",
            "iso-8859-2",
            "nothing",
        ]
        .map(|name| Encoding::named(name).map(Encoding::name));
        assert_eq!(
            names,
            [
                Some("UTF-8"),
                Some("UTF-8"),
                Some(""),
                Some("KOI8-R"),
                Some("eucJP"),
                Some("ISO8859-2"),
                None
            ]
        );
        let locales = [
            "ja_JP.eucJP",
            "de_DE.ISO-8859-15@euro",
            "C.UTF-8",
            "C",
            "de_DE@euro",
            "ja_JP.SHIFT_JIS",
            "UTF-8",
            "utf8",
            "eucJP",
            "POSIX",
        ]
        .map(|name| Encoding::of_locale(name, None).name());
        assert_eq!(
            locales,
            [
                "eucJP",
                "ISO8859-15",
                "UTF-8",
                "",
                "",
                "SJIS",
                "UTF-8",
                "UTF-8",
                "",
                ""
            ]
        );
        let installed = [
            ("ja_JP", "EUC-JP"),
            ("de_DE@euro", "ISO-8859-15"),
            ("ru_RU", "ISO-8859-5"),
            ("zh_TW", "BIG5"),
            ("de_DE", "ISO-8859-1"),
            ("ja_JP.sjis", "SHIFT_JIS"),
            ("C", "ANSI_X3.4-1968"),
        ];
        assert_eq!(
            installed.map(|(name, set)| Encoding::of_locale(name, Some(set)).name()),
            ["eucJP", "ISO8859-15", "ISO8859-5", "Big5", "", "SJIS", ""]
        );
        assert_eq!(Encoding::numbered(99), None);
    }

    #[test]
    fn what_a_program_writes_and_gets() {
        assert_eq!(Encoding::LATIN1.read(b"a\xe9"), "aé".as_bytes());
        assert_eq!(
            &*Encoding::LATIN1.write("é€\u{e9}".as_bytes()),
            b"\xe9?\xe9"
        );
        for (name, bytes, text) in [
            ("eucJP", &b"\xc6\xfc\x8e\xb1|\xff!"[..], "日ｱ|\u{fffd}!"),
            ("SJIS", b"\x93\xfa\xb1\\~", "日ｱ\\~"),
            ("eucKR", b"\xc7\xd1", "한"),
            ("eucCN", b"\xd6\xd0", "中"),
            ("Big5", b"\xa4\xa4", "中"),
            ("GBK", b"\xe9F", "镕"),
            ("KOI8-U", b"\xa7", "ї"),
            ("CP1251", b"\xcf", "П"),
            ("ISO8859-7", b"\xe1", "α"),
            ("jis", b"\x1b$BF|\x1b[1m$\"\x1b(Bx", "日\x1b[1mあx"),
        ] {
            let encoding = Encoding::named(name).unwrap();
            assert_eq!(
                String::from_utf8(encoding.read(bytes)).unwrap(),
                text,
                "{name}"
            );
            if name != "eucJP" && name != "jis" {
                assert_eq!(&*encoding.write(text.as_bytes()), bytes, "{name}");
            }
            // It does not matter where a read ends.
            let mut reader = Reader::default();
            let parts: Vec<u8> = bytes
                .iter()
                .flat_map(|&byte| reader.read(encoding, &[byte]).into_owned())
                .collect();
            assert_eq!(String::from_utf8(parts).unwrap(), text, "{name}");
        }
        assert_eq!(
            &*Encoding::named("jis")
                .unwrap()
                .write("日本x\u{e9}".as_bytes()),
            b"\x1b$BF|K\\\x1b(Bx?"
        );
        assert_eq!(
            &*Encoding::named("KOI8-R")
                .unwrap()
                .draw("\x1b[1m日я\u{301}é".as_bytes()),
            b"\x1b[1m??\xd1?"
        );
    }

    #[test]
    fn a_character_can_be_cut_anywhere() {
        for (bytes, cut) in [
            (&b"a"[..], 0),
            (b"\xe6", 1),
            (b"a\xe6\x97", 2),
            ("日".as_bytes(), 0),
            (b"\xf0\x9f\x98", 3),
            (b"\xff", 0),
            (b"\x97", 0),
            (b"\xe6a", 0),
            (b"", 0),
            (b"\xe6\xe6", 1),
            (b"\xc3\xa9\xc3", 1),
        ] {
            assert_eq!(unfinished(bytes), cut, "{bytes:?}");
        }
        assert_eq!(legible(b"a\xffb\xe6\x97\x1b\xc3\xa9"), b"a?b?\x1b\xc3\xa9");
        // The Escape key alone, and what looks like more.
        let jis = Encoding::named("jis").unwrap();
        let mut reader = Reader::default();
        assert_eq!(
            (&*reader.read(jis, b"a\x1b"), reader.is_in_sequence()),
            (&b"a"[..], true)
        );
        assert_eq!(
            (&*reader.give_up(), reader.is_in_sequence()),
            (&b"\x1b"[..], false)
        );
        assert_eq!(
            (
                &*reader.read(jis, b"\x1b$BF|\x1b(B"),
                reader.is_in_sequence()
            ),
            ("日".as_bytes(), false)
        );
    }

    #[test]
    fn lines_are_bytes_only_in_some_encodings() {
        for (name, bytes) in [
            ("KOI8-R", "─│┼█·"),
            ("ISO8859-15", "·"),
            ("CP1251", "·"),
            ("ISO8859-5", ""),
            ("eucJP", ""),
            ("SJIS", ""),
            ("jis", ""),
        ] {
            let encoding = Encoding::named(name).unwrap();
            assert_eq!(
                "─│┼█·"
                    .chars()
                    .filter(|&c| encoding.has_byte(c))
                    .collect::<String>(),
                bytes,
                "{name}"
            );
        }
    }

    /// Whatever comes, the answer is a text, and what waits is short.
    #[test]
    fn any_bytes_become_a_text() {
        let mut seed = 0x9e37_79b9_u32;
        for at in 0..ALL.len() {
            let encoding = Encoding(at as u8);
            let mut reader = Reader::default();
            for _ in 0..200 {
                let bytes: Vec<u8> = (0..300)
                    .map(|_| {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        if seed & 0xf00 == 0 {
                            27
                        } else {
                            seed as u8
                        }
                    })
                    .collect();
                let out = reader.read(encoding, &bytes).into_owned();
                assert!(at == 0 || std::str::from_utf8(&out).is_ok());
                assert!(reader.rest.len() <= LONGEST + 300);
                let _ = encoding.write(&out);
            }
        }
    }
}
