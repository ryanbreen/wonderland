//! Character sets, line terminators, and the notes that follow them.

use std::borrow::Cow;

const NEL: u32 = 0x85;

/// ECMA-6 (ASCII) printing characters, and the controls of ECMA-48 that text
/// files hold: BEL, BS, HT, LF, VT, FF, CR, ESC, and NEL (ECMA-48 8.3.86).
fn plain(c: u32) -> bool {
    matches!(c, 7..=13 | 27 | 0x20..=0x7e | NEL)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Ascii,
    Utf8 { mark: bool },
    Utf16 { little: bool },
    Utf32 { little: bool },
    Latin1,
    Extended,
    Ebcdic { letters: bool },
}

/// What Debian's dd conv=ascii makes of each byte of EBCDIC, which POSIX, "dd",
/// describes. The bytes that ASCII has no character
/// for get the numbers over 127, and the new line of EBCDIC gets that of NEL.
const EBCDIC: [u8; 256] = [
    0x00, 0x01, 0x02, 0x03, 0x9c, 0x09, 0x86, 0x7f, 0x97, 0x8d, 0x8e, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
    0x10, 0x11, 0x12, 0x13, 0x9d, 0x85, 0x08, 0x87, 0x18, 0x19, 0x92, 0x8f, 0x1c, 0x1d, 0x1e, 0x1f,
    0x80, 0x81, 0x82, 0x83, 0x84, 0x0a, 0x17, 0x1b, 0x88, 0x89, 0x8a, 0x8b, 0x8c, 0x05, 0x06, 0x07,
    0x90, 0x91, 0x16, 0x93, 0x94, 0x95, 0x96, 0x04, 0x98, 0x99, 0x9a, 0x9b, 0x14, 0x15, 0x9e, 0x1a,
    0x20, 0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xd5, 0x2e, 0x3c, 0x28, 0x2b, 0x7c,
    0x26, 0xa9, 0xaa, 0xab, 0xac, 0xad, 0xae, 0xaf, 0xb0, 0xb1, 0x21, 0x24, 0x2a, 0x29, 0x3b, 0x7e,
    0x2d, 0x2f, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xcb, 0x2c, 0x25, 0x5f, 0x3e, 0x3f,
    0xba, 0xbb, 0xbc, 0xbd, 0xbe, 0xbf, 0xc0, 0xc1, 0xc2, 0x60, 0x3a, 0x23, 0x40, 0x27, 0x3d, 0x22,
    0xc3, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9,
    0xca, 0x6a, 0x6b, 0x6c, 0x6d, 0x6e, 0x6f, 0x70, 0x71, 0x72, 0x5e, 0xcc, 0xcd, 0xce, 0xcf, 0xd0,
    0xd1, 0xe5, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0xd2, 0xd3, 0xd4, 0x5b, 0xd6, 0xd7,
    0xd8, 0xd9, 0xda, 0xdb, 0xdc, 0xdd, 0xde, 0xdf, 0xe0, 0xe1, 0xe2, 0xe3, 0xe4, 0x5d, 0xe6, 0xe7,
    0x7b, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0xe8, 0xe9, 0xea, 0xeb, 0xec, 0xed,
    0x7d, 0x4a, 0x4b, 0x4c, 0x4d, 0x4e, 0x4f, 0x50, 0x51, 0x52, 0xee, 0xef, 0xf0, 0xf1, 0xf2, 0xf3,
    0x5c, 0x9f, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9,
    0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0xfa, 0xfb, 0xfc, 0xfd, 0xfe, 0xff,
];

#[derive(Debug)]
pub struct Text {
    encoding: Encoding,
    longest: usize,
    crlf: bool,
    cr: bool,
    lf: bool,
    nel: bool,
    escapes: bool,
    overstrikes: bool,
}

/// `cut` says that the file goes on after these bytes.
pub fn classify(bytes: &[u8], cut: bool) -> Option<Text> {
    if bytes.is_empty() {
        return None;
    }
    let single = || bytes.iter().map(|&b| u32::from(b));
    if single().all(plain) {
        return Some(Text::new(Encoding::Ascii, single()));
    }
    if let Some((text, mark)) = utf8(bytes, cut) {
        return Some(Text::new(
            Encoding::Utf8 { mark },
            text.chars().map(u32::from),
        ));
    }
    if let Some((units, little)) = utf32(bytes) {
        return Some(Text::new(Encoding::Utf32 { little }, units.into_iter()));
    }
    if let Some((units, little)) = utf16(bytes) {
        return Some(Text::new(Encoding::Utf16 { little }, units.into_iter()));
    }
    // ISO/IEC 8859-1 puts its printing characters at A0 through FF. The bytes
    // between are ECMA-48 C1 controls, which other 8-bit sets use for letters.
    if single().all(|c| plain(c) || c >= 0xa0) {
        return Some(Text::new(Encoding::Latin1, single()));
    }
    if single().all(|c| plain(c) || c >= 0x80) {
        return Some(Text::new(Encoding::Extended, single()));
    }
    let other = || bytes.iter().map(|&b| EBCDIC[usize::from(b)].into());
    if other().all(|c| plain(c) || c >= 0xa0) {
        let letters = other().any(|c| c >= 0xa0);
        return Some(Text::new(Encoding::Ebcdic { letters }, other()));
    }
    None
}

/// The same without the NUL bytes that fill up the last block of some files.
pub fn padded(bytes: &[u8], cut: bool) -> Option<Text> {
    let end = bytes.iter().rposition(|&b| b != 0)? + 1;
    if end < 2 || end == bytes.len() {
        return None;
    }
    // The last byte of UTF-16 can be zero, so an even length stays even.
    let half = bytes.len() % 2 == 0 && end % 2 == 1;
    classify(&bytes[..end + usize::from(half)], cut)
}

/// RFC 3629, with the signature of section 6. Text without a multibyte
/// character is ASCII, so at least one has to come before a cut sequence.
fn utf8(bytes: &[u8], cut: bool) -> Option<(&str, bool)> {
    let (body, mark) = match bytes.strip_prefix(b"\xef\xbb\xbf") {
        Some(body) if !body.is_empty() => (body, true),
        _ => (bytes, false),
    };
    let text = match std::str::from_utf8(body) {
        Ok(text) => text,
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&body[..e.valid_up_to()]).ok()?,
        Err(_) => return None,
    };
    let sound = text.bytes().all(|b| b >= 0x80 || plain(b.into()));
    (sound && (mark || cut || !text.is_ascii())).then_some((text, mark))
}

/// RFC 2781. The byte order mark of section 3.2 is required.
fn utf16(bytes: &[u8]) -> Option<(Vec<u32>, bool)> {
    let (body, little) = match bytes.split_at_checked(2)? {
        (b"\xff\xfe", body) => (body, true),
        (b"\xfe\xff", body) => (body, false),
        _ => return None,
    };
    let units = body.chunks_exact(2).map(|pair| {
        let pair = [pair[0], pair[1]];
        if little {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    let mut text = Vec::with_capacity(body.len() / 2);
    let mut units = units.peekable();
    while let Some(unit) = units.next() {
        let c = match unit {
            // Section 2.2 joins a pair. One that the end cuts in half is let go.
            0xd800..=0xdbff => match units.next() {
                Some(low @ 0xdc00..=0xdfff) => {
                    0x10000 + ((u32::from(unit) & 0x3ff) << 10 | (u32::from(low) & 0x3ff))
                }
                None => break,
                Some(_) => return None,
            },
            0xdc00..=0xdfff | 0xfffe | 0xffff => return None,
            _ => unit.into(),
        };
        if c < 0x80 && !plain(c) {
            return None;
        }
        text.push(c);
    }
    Some((text, little))
}

/// The Unicode Standard, section 3.10 (D99 to D101), with its byte order mark.
/// In little-endian order the mark starts like that of UTF-16.
fn utf32(bytes: &[u8]) -> Option<(Vec<u32>, bool)> {
    let little = utf32_mark(bytes)?;
    let units = bytes[4..].chunks_exact(4).map(|unit| {
        let unit = [unit[0], unit[1], unit[2], unit[3]];
        let c = match little {
            true => u32::from_le_bytes(unit),
            false => u32::from_be_bytes(unit),
        };
        (c >= 0x80 || plain(c)).then_some(c)
    });
    Some((units.collect::<Option<_>>()?, little))
}

/// Whether the bytes after a mark of UTF-32 are in little-endian order.
pub fn utf32_mark(bytes: &[u8]) -> Option<bool> {
    match bytes.first_chunk()? {
        b"\xff\xfe\0\0" => Some(true),
        b"\0\0\xfe\xff" => Some(false),
        _ => None,
    }
}

impl Text {
    fn new(encoding: Encoding, chars: impl Iterator<Item = u32>) -> Self {
        let mut text = Self {
            encoding,
            longest: 0,
            crlf: false,
            cr: false,
            lf: false,
            nel: false,
            escapes: false,
            overstrikes: false,
        };
        let mut length = 0;
        let mut after_cr = false;
        for c in chars {
            // A CR counts once the next character shows that no LF follows.
            let newline = c == u32::from(b'\n');
            text.crlf |= after_cr && newline;
            text.cr |= after_cr && !newline;
            text.lf |= newline && !after_cr;
            text.nel |= c == NEL;
            text.escapes |= c == 27;
            text.overstrikes |= c == 8;
            after_cr = c == u32::from(b'\r');
            if newline || after_cr || c == NEL {
                length = 0;
            } else {
                length += 1;
                text.longest = text.longest.max(length);
            }
        }
        text
    }

    /// The text as UTF-8 without its byte order mark. A character of an 8-bit
    /// set becomes the one with its number.
    pub fn decode<'a>(&self, bytes: &'a [u8]) -> Cow<'a, [u8]> {
        match self.encoding {
            Encoding::Utf8 { mark: true } => bytes[3..].into(),
            Encoding::Utf16 { .. } => {
                let units = utf16(bytes).map(|(units, _)| units).unwrap_or_default();
                let chars = units.into_iter().filter_map(char::from_u32);
                chars.collect::<String>().into_bytes().into()
            }
            Encoding::Utf32 { .. } => {
                let units = utf32(bytes).map(|(units, _)| units).unwrap_or_default();
                let chars = units.into_iter().filter_map(char::from_u32);
                chars.collect::<String>().into_bytes().into()
            }
            Encoding::Latin1 | Encoding::Extended => {
                let chars = bytes.iter().map(|&b| char::from(b));
                chars.collect::<String>().into_bytes().into()
            }
            // Its lines are those that the tests of languages look for.
            Encoding::Ebcdic { .. } => {
                let chars = bytes.iter().map(|&b| match EBCDIC[usize::from(b)] {
                    0x85 => '\n',
                    c => c.into(),
                });
                chars.collect::<String>().into_bytes().into()
            }
            _ => bytes.into(),
        }
    }

    /// Names from the IANA character set registry.
    pub fn charset(&self) -> &'static str {
        match self.encoding {
            Encoding::Ascii => "us-ascii",
            Encoding::Utf8 { .. } => "utf-8",
            Encoding::Utf16 { little: true } => "utf-16le",
            Encoding::Utf16 { little: false } => "utf-16be",
            Encoding::Utf32 { little: true } => "utf-32le",
            Encoding::Utf32 { little: false } => "utf-32be",
            Encoding::Latin1 => "iso-8859-1",
            Encoding::Extended => "unknown-8bit",
            Encoding::Ebcdic { .. } => "ebcdic",
        }
    }

    pub fn describe(&self, executable: bool) -> String {
        let mut out = String::from(match self.encoding {
            Encoding::Ascii => "ASCII text",
            Encoding::Utf8 { mark: false } => "Unicode text, UTF-8 text",
            Encoding::Utf8 { mark: true } => "Unicode text, UTF-8 (with BOM) text",
            Encoding::Utf16 { little: true } => "Unicode text, UTF-16, little-endian text",
            Encoding::Utf16 { little: false } => "Unicode text, UTF-16, big-endian text",
            Encoding::Utf32 { little: true } => "Unicode text, UTF-32, little-endian text",
            Encoding::Utf32 { little: false } => "Unicode text, UTF-32, big-endian text",
            Encoding::Latin1 => "ISO-8859 text",
            Encoding::Extended => "Non-ISO extended-ASCII text",
            Encoding::Ebcdic { letters: false } => "EBCDIC text",
            Encoding::Ebcdic { letters: true } => "International EBCDIC text",
        });
        if executable {
            out.push_str(" executable");
        }
        if self.longest > 300 {
            out.push_str(&format!(", with very long lines ({})", self.longest));
        }
        let ends = [
            (self.crlf, "CRLF"),
            (self.cr, "CR"),
            (self.lf, "LF"),
            (self.nel, "NEL"),
        ];
        let names: Vec<_> = ends.iter().filter(|end| end.0).map(|end| end.1).collect();
        match names[..] {
            [] => out.push_str(", with no line terminators"),
            ["LF"] => {}
            _ => out.push_str(&format!(", with {} line terminators", names.join(", "))),
        }
        if self.escapes {
            out.push_str(", with escape sequences");
        }
        if self.overstrikes {
            out.push_str(", with overstriking");
        }
        out
    }
}
