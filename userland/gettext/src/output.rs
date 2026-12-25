//! The character set of the output, from "The OUTPUT_CHARSET variable" and
//! "Charset conversion" in the GNU gettext manual.
use bu_locale::charset::{Charset, Decoder, Encoder};
use locale::translit::Translit;
use std::cell::OnceCell;
use std::env;
use std::os::unix::ffi::OsStrExt;

pub struct Output {
    /// Nothing is translated without a known character set.
    to: Option<Charset>,
    /// Whether the text begins with a byte order mark.
    mark: bool,
    /// What stands for a character that the set does not have.
    translit: OnceCell<Translit>,
}

impl Output {
    /// OUTPUT_CHARSET comes before the character set of the locale.
    pub fn new() -> Self {
        match env::var_os("OUTPUT_CHARSET").filter(|name| !name.is_empty()) {
            Some(name) => Self::named(name.as_bytes()),
            None => {
                let (name, translit) = locale::character_set();
                Self {
                    translit: translit.map(OnceCell::from).unwrap_or_default(),
                    ..Self::named(&name)
                }
            }
        }
    }

    pub fn named(name: &[u8]) -> Self {
        let plain = trimmed(name);
        Self {
            to: charset(name),
            mark: [&b"UTF-16"[..], b"UTF-32"]
                .iter()
                .any(|name| plain.eq_ignore_ascii_case(name)),
            translit: OnceCell::new(),
        }
    }

    /// Convert a text from the character set of its catalog, if there is one.
    /// A text with bytes that are not in the set has no conversion.
    pub fn convert(&self, from: Option<Charset>, text: &[u8]) -> Option<Vec<u8>> {
        let Some(from) = from else {
            return Some(text.to_vec());
        };
        let to = self.to?;
        if from.name() == to.name() && !self.mark {
            return Some(text.to_vec());
        }
        let mut chars = Vec::with_capacity(text.len());
        let mut rest = text;
        let mut decoder = Decoder::new(from);
        while !rest.is_empty() {
            let (c, length) = decoder.next(rest).ok()?;
            chars.extend(c);
            rest = &rest[length..];
        }
        if decoder.is_cut() {
            return None;
        }
        let mut out = Vec::with_capacity(text.len());
        let mut encoder = Encoder::new(to);
        if self.mark {
            encoder.push('\u{feff}', &mut out);
        }
        let mut rest = &chars[..];
        while let Some((&c, tail)) = rest.split_first() {
            if encoder.push(c, &mut out) {
                rest = tail;
            } else {
                let translit = self.translit.get_or_init(locale::replacements);
                rest = &rest[translit.replace(rest, &mut encoder, &mut out)?..];
            }
        }
        encoder.finish(&mut out);
        Some(out)
    }
}

/// A name without quotes and other bytes that are in no name, which the
/// reference ignores wherever they stand, and without what follows two slashes.
fn trimmed(name: &[u8]) -> Vec<u8> {
    let mut name: Vec<u8> = name
        .iter()
        .copied()
        .filter(|b| b.is_ascii_alphanumeric() || b"-_.,:/".contains(b))
        .collect();
    if let Some(end) = name.windows(2).position(|pair| pair == b"//") {
        name.truncate(end);
    }
    if name.ends_with(b"/") || name.ends_with(b",") {
        name.pop();
    }
    name
}

/// A character set that can be converted. An empty name is that of the locale.
pub fn charset(name: &[u8]) -> Option<Charset> {
    let mut name = trimmed(name);
    if name.is_empty() {
        name = locale::character_set().0;
    }
    Charset::parse(std::str::from_utf8(&name).ok()?)
}
