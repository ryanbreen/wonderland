//! How programs in windows write their characters: UTF-8, or one byte each as in Latin 1.
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding { Utf8, Latin1 }

impl Encoding {
    pub fn named(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().replace('-', "").as_str() { "utf8" => Some(Self::Utf8), "iso88591" | "88591" | "latin1" => Some(Self::Latin1), _ => None }
    }

    /// Whether screen(1) knows a name that is none of these two.
    pub fn is_foreign(name: &str) -> bool {
        const KNOWN: [&str; 24] = ["c", "eucjp", "sjis", "euckr", "euccn", "big5", "gbk", "koi8r", "koi8u", "cp1251", "iso88592", "iso88593", "iso88594", "iso88595", "iso88596", "iso88597", "iso88598", "iso88599", "iso885910", "iso885915", "jis", "big5hkscs", "euctw", "gb18030"];
        KNOWN.contains(&name.to_ascii_lowercase().replace(['-', '_'], "").as_str())
    }

    /// The name for the status line. Latin 1 has none.
    pub fn name(self) -> &'static str { match self { Self::Utf8 => "UTF-8", Self::Latin1 => "" } }

    /// What a program wrote, for a terminal that reads UTF-8.
    pub fn from_program(self, bytes: &[u8]) -> Cow<'_, [u8]> { if self == Self::Utf8 { Cow::Borrowed(bytes) } else { widened(bytes) } }

    /// What someone typed, for the program.
    pub fn to_program(self, bytes: &[u8]) -> Cow<'_, [u8]> {
        if self == Self::Utf8 || bytes.is_ascii() { return Cow::Borrowed(bytes); }
        let mut out = Vec::with_capacity(bytes.len());
        for chunk in bytes.utf8_chunks() {
            out.extend(chunk.valid().chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')));
            out.extend_from_slice(chunk.invalid());
        }
        Cow::Owned(out)
    }
}

/// Latin 1 in UTF-8.
pub fn widened(bytes: &[u8]) -> Cow<'_, [u8]> {
    if bytes.is_ascii() { return Cow::Borrowed(bytes); }
    Cow::Owned(bytes.iter().map(|&byte| char::from(byte)).collect::<String>().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_byte_for_a_character() {
        assert_eq!(&*Encoding::Latin1.from_program(b"a\xe9"), "aé".as_bytes());
        assert_eq!(&*Encoding::Latin1.to_program("é€\u{e9}".as_bytes()), b"\xe9?\xe9");
        assert_eq!((Encoding::named("UTF-8"), Encoding::named("koi8-r"), Encoding::is_foreign("KOI8-R")), (Some(Encoding::Utf8), None, true));
    }
}
