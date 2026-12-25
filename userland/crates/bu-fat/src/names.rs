//! Code pages, and the rules for the label of a volume (FAT specification,
//! section 6.1). A label holds one byte for each character in most pages, and
//! two for those of East Asia in theirs.
use bu_locale::charset::{Charset, Decoder, Encoder, CODE_PAGE_850};
use std::{ffi::OsStr, fmt::Write, os::unix::ffi::OsStrExt};

/// The bytes that a label has on the disk.
pub const LABEL: usize = 11;
/// What the boot sector says when a volume has no label.
pub const NO_NAME: [u8; LABEL] = *b"NO NAME    ";
/// The marker of a free directory entry. A name that begins with this byte
/// has 0x05 in its place there.
const FREE: u8 = 0xe5;

/// How a DOS code page writes characters.
#[derive(Clone, Copy)]
pub struct CodePage {
    number: u32,
    charset: Charset,
}
impl Default for CodePage {
    fn default() -> Self {
        Self {
            number: 850,
            charset: Charset::Single("CP850", CODE_PAGE_850),
        }
    }
}

/// Page 858 is page 850 with the euro sign in place of the dotless i.
const EURO: (u8, char) = (0xd5, '€');

impl CodePage {
    /// The page of an option's value: a decimal number, and a page that is known.
    pub fn parse(text: &OsStr) -> Result<Self, String> {
        let digits = text
            .to_str()
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()));
        let Some(number) = digits.and_then(|s| s.parse::<u32>().ok()) else {
            return Err(format!("Invalid codepage : {}", text.to_string_lossy()));
        };
        // The numbers that the reference takes, and the page that is 850 but for the euro sign.
        let name = format!("CP{}", if number == 858 { 850 } else { number });
        match Charset::parse(&name) {
            Some(charset @ (Charset::Single(..) | Charset::EastAsian(_))) => {
                Ok(Self { number, charset })
            }
            _ => Err(format!(
                "Cannot initialize conversion from codepage {number} to UTF-8: Invalid argument\n\
                 Cannot initialize conversion from UTF-8 to codepage {number}: Invalid argument"
            )),
        }
    }

    /// The bytes of a text, or the character that the page lacks.
    fn encode(&self, text: &str) -> Result<Vec<u8>, char> {
        let mut encoder = Encoder::new(self.charset);
        let mut out = Vec::with_capacity(text.len());
        for c in text.chars() {
            match (self.number, c) {
                (858, c) if c == EURO.1 => out.push(EURO.0),
                (858, 'ı') => return Err(c),
                _ if encoder.push(c, &mut out) => {}
                _ => return Err(c),
            }
        }
        Ok(out)
    }

    /// A name with 0x80 in place of the bytes of each character that has two, whose
    /// second one may look like a letter or a sign.
    pub fn singles(&self, mut bytes: [u8; LABEL]) -> [u8; LABEL] {
        if matches!(self.charset, Charset::Single(..)) {
            return bytes;
        }
        let mut decoder = Decoder::new(self.charset);
        let mut at = 0;
        while at < LABEL {
            let taken = decoder
                .next(&bytes[at..])
                .map_or(1, |(_, taken)| taken.max(1));
            if taken > 1 {
                bytes[at..at + taken].fill(0x80);
            }
            at += taken;
        }
        bytes
    }
    /// A name with uppercase letters in place of those from a to z.
    pub fn raise(&self, bytes: [u8; LABEL]) -> [u8; LABEL] {
        let singles = self.singles(bytes);
        std::array::from_fn(|i| match singles[i] {
            b if b.is_ascii_lowercase() => b.to_ascii_uppercase(),
            _ => bytes[i],
        })
    }

    /// The text of a name. A byte that stands for nothing, and a control
    /// character, is shown by its number, so that it cannot reach a terminal.
    pub fn decode(&self, bytes: &[u8]) -> String {
        let mut decoder = Decoder::new(self.charset);
        let mut out = String::with_capacity(bytes.len());
        let mut rest = bytes;
        while let Some(&first) = rest.first() {
            let (shown, taken) = match decoder.next(rest) {
                _ if self.number == 858 && first == EURO.0 => (Some(EURO.1), 1),
                Ok(found) => found,
                Err(_) => (None, 1),
            };
            let taken = taken.max(1);
            match shown {
                Some(c) if !is_hidden(c) => out.push(c),
                _ => rest[..taken].iter().for_each(|b| {
                    let _ = write!(out, "\\{b:03o}");
                }),
            }
            rest = &rest[taken..];
        }
        out
    }
}

/// Whether a character is not seen, or changes the order of those around it, so that
/// a name could look like another one.
pub fn is_hidden(c: char) -> bool {
    let is_mark = matches!(c, '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}');
    c.is_control() || is_mark
}

/// Why a label is refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    TooLong,
    Control,
    Punctuation,
    LeadingSpace,
    /// The page lacks a character, or the argument is not UTF-8: a whole line.
    Text(String),
}

/// A label as an argument gives it: UTF-8, padded with blanks here.
pub fn encode(page: &CodePage, arg: &OsStr) -> Result<[u8; LABEL], Refusal> {
    let text = |first: u8| {
        Refusal::Text(format!(
            "Cannot convert input sequence '\\x{first:02X}' from codeset 'UTF-8' to 'CP{}': \
             Invalid or incomplete multibyte or wide character",
            page.number
        ))
    };
    let name =
        std::str::from_utf8(arg.as_bytes()).map_err(|e| text(arg.as_bytes()[e.valid_up_to()]))?;
    let bytes = page.encode(name).map_err(|c| {
        let mut first = [0; 4];
        c.encode_utf8(&mut first);
        text(first[0])
    })?;
    if name.chars().count() > LABEL {
        return Err(Refusal::TooLong);
    }
    if bytes.len() > LABEL {
        return Err(Refusal::Text(format!(
            "Cannot convert input string '{name}' to 'CP{}': String is too long",
            page.number
        )));
    }
    let mut label = [b' '; LABEL];
    label[..bytes.len()].copy_from_slice(&bytes);
    Ok(label)
}

/// Whether a label has characters that some systems cannot show.
pub fn is_lowercase(arg: &OsStr) -> bool {
    arg.to_str()
        .is_some_and(|s| s.chars().any(char::is_lowercase))
}

/// The characters that no label may have, in the order that the reference names them.
const PUNCTUATION: &[u8] = b"*?.,;:/\\|+=<>[]\"";

/// Refuse a label with a byte that the specification forbids.
pub fn validate(label: &[u8; LABEL]) -> Result<(), Refusal> {
    if label.iter().any(|&b| b < b' ') {
        Err(Refusal::Control)
    } else if label.iter().any(|b| PUNCTUATION.contains(b)) {
        Err(Refusal::Punctuation)
    } else if label[0] == b' ' && *label != [b' '; LABEL] {
        Err(Refusal::LeadingSpace)
    } else {
        Ok(())
    }
}

/// The name of a directory entry from a label, and back.
pub fn to_entry(mut label: [u8; LABEL]) -> [u8; LABEL] {
    if label[0] == FREE {
        label[0] = 5;
    }
    label
}
pub fn from_entry(mut name: [u8; LABEL]) -> [u8; LABEL] {
    if name[0] == 5 {
        name[0] = FREE;
    }
    name
}

#[test]
fn labels_follow_their_code_page() {
    let page = |n: &str| CodePage::parse(OsStr::new(n)).unwrap();
    let encoded = |n: &str, s: &str| encode(&page(n), OsStr::new(s));
    assert_eq!(encoded("850", "ÕBC").unwrap(), *b"\xe5BC        ");
    assert_eq!(encoded("858", "€").unwrap(), *b"\xd5          ");
    assert_eq!(
        encoded("932", "日本語").unwrap(),
        *b"\x93\xfa\x96\x7b\x8c\xea     "
    );
    assert_eq!(encoded("850", "éééééééééééé"), Err(Refusal::TooLong));
    assert!(matches!(
        encoded("932", "日本語日本語"),
        Err(Refusal::Text(_))
    ));
    assert!(matches!(encoded("850", "α"), Err(Refusal::Text(_))));
    assert_eq!(page("858").decode(b"\xd5\x1b"), "€\\033");
    assert_eq!(page("932").decode(b"\x93\xfa"), "日");
    assert!(CodePage::parse(OsStr::new("65001")).is_err());
    assert!(CodePage::parse(OsStr::new("+850")).is_err());
    // The second byte of these is that of a small letter, and of a backslash.
    assert_eq!(
        page("932").raise(*b"a\x83\x61b\x83\x5c     "),
        *b"A\x83\x61B\x83\x5c     "
    );
    assert_eq!(
        page("932").singles(*b"a\x83\x5c.       "),
        *b"a\x80\x80.       "
    );
    let label = encoded("850", "ÕBC").unwrap();
    assert_eq!(to_entry(label)[0], 5);
    assert_eq!(from_entry(to_entry(label)), label);
}
