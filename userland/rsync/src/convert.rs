//! Names in the character sets of two computers, for --iconv. Between them all are in UTF-8.
use crate::say::{Quit, Shown};
use bu_locale::charset::{Charset, Decoder, Encoder, Error};

/// What a character set lacks, or what is no text in it, and a character that is cut short.
const WRONG: &str = "Invalid or incomplete multibyte or wide character";
const SHORT: &str = "Invalid argument";
type Result<T> = std::result::Result<T, &'static str>;

/// The system's name for the set of the locale.
pub fn locale_name() -> &'static str {
    if bu_bytes::Charset::of_locale() == bu_bytes::Charset::Bytes { "ANSI_X3.4-1968" } else { "UTF-8" }
}

#[derive(Clone, Copy, Debug)]
pub struct Convert(Charset);

impl Convert {
    /// The set of this side. An empty name and a period stand for the one of the locale.
    pub fn new(name: &[u8]) -> std::result::Result<Self, Quit> {
        let ascii = bu_bytes::Charset::of_locale() == bu_bytes::Charset::Bytes;
        let set = match name {
            b"" | b"." => Some(if ascii { Charset::Ascii } else { Charset::Utf8 }),
            name => std::str::from_utf8(name).ok().and_then(Charset::parse),
        };
        let set = set.ok_or_else(|| Quit::saying(4, "rsync.c(134)", format!("iconv_open(\"UTF-8\", \"{}\") failed", Shown(name))))?;
        Ok(Self(set))
    }
    /// A name of this side as the other one hears it.
    pub fn out(self, name: &[u8]) -> Result<Vec<u8>> {
        change(self.0, Charset::Utf8, name)
    }
    /// A name from the other side.
    pub fn here(self, name: &[u8]) -> Result<Vec<u8>> {
        let name = change(Charset::Utf8, self.0, name)?;
        // No file has such a name, and a path would end in it.
        if name.contains(&0) { Err(WRONG) } else { Ok(name) }
    }
}

fn change(from: Charset, to: Charset, name: &[u8]) -> Result<Vec<u8>> {
    if name.is_ascii() && [from, to].iter().all(|set| matches!(set, Charset::Utf8 | Charset::Ascii | Charset::Single(..))) {
        return Ok(name.to_vec());
    }
    let (mut decoder, mut encoder) = (Decoder::new(from), Encoder::new(to));
    let (mut rest, mut out) = (name, Vec::with_capacity(name.len() * 2));
    while !rest.is_empty() {
        let (c, size) = decoder.next(rest).map_err(|error| match error {
            Error::Invalid(_) => WRONG,
            Error::Short => SHORT,
        })?;
        if c.is_some_and(|c| !encoder.push(c, &mut out)) {
            return Err(WRONG);
        }
        rest = &rest[size..];
    }
    encoder.finish(&mut out);
    Ok(out)
}

/// A name that cannot be converted, for a message: a server says each byte that is not ASCII by its number.
pub fn shown(name: &[u8], server: bool) -> String {
    if !server {
        return Shown(name).to_string();
    }
    name.iter().map(|b| if b.is_ascii_graphic() || *b == b' ' { char::from(*b).to_string() } else { format!("\\#{b:03o}") }).collect()
}

/// The same for an option that may not be there. A text that cannot be converted stays as it is: it is a
/// pattern or a path, and the other side says what is wrong with it.
pub fn out(convert: Option<Convert>, text: Vec<u8>) -> Vec<u8> {
    convert.and_then(|convert| convert.out(&text).ok()).unwrap_or(text)
}
pub fn here(convert: Option<Convert>, text: Vec<u8>) -> Vec<u8> {
    convert.and_then(|convert| convert.here(&text).ok()).unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::Convert;

    #[test]
    fn names_go_through_utf_8() {
        let latin = Convert::new(b"iso88591").ok().unwrap();
        assert_eq!(latin.out(b"caf\xe9").unwrap(), "caf\u{e9}".as_bytes());
        assert_eq!(latin.here("caf\u{e9}".as_bytes()).unwrap(), b"caf\xe9");
        // No euro in Latin 1, a character cut short, and a name that a path would end in.
        assert_eq!(latin.here("\u{20ac}".as_bytes()).unwrap_err(), super::WRONG);
        assert_eq!(latin.here(b"l\xe9").unwrap_err(), super::SHORT);
        assert!(Convert::new(b"utf16").ok().unwrap().here(b"a").is_err());
        assert!(Convert::new(b"nosuch").is_err());
    }
}
