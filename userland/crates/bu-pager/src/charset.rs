//! less(1) NATIONAL CHARACTER SETS: which bytes are text, and how the others
//! show. A set other than UTF-8 has one byte for each character.
use super::options::Options;
use bu_bytes::{ByteSlice, Unit};
use std::os::unix::ffi::OsStrExt;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Text,
    Control,
    Binary,
}

/// The sets by name, as LESSCHARDEF would spell them.
const SETS: &[(&str, &[u8])] = &[
    ("ascii", b"8bcccbcc18b95.b"),
    ("dos", b"8bcccbcc18b95.b."),
    (
        "ebcdic",
        b"5bc6bcc7bcc41b.9b7.9b5.b..8b6.10b6.b9.7b9.8b8.17b3.3b9.7b9.8b8.6b10.b.b.b.",
    ),
    ("IBM-1047", b"4cbcbc3b9cbccbccbb4c6bcc5b3cbbc4bc4bccbc191.b"),
    ("iso8859", b"8bcccbcc18b95.33b."),
    ("koi8-r", b"8bcccbcc18b95.b128."),
    ("latin1", b"8bcccbcc18b95.33b."),
    ("latin9", b"8bcccbcc18b95.33b."),
    ("next", b"8bcccbcc18b95.bb125.bb"),
    ("windows", b"8bcccbcc18b95.b.b11.b.bb12.b."),
];

/// How a byte or a code point that is no text shows: what stands before the
/// number, its printf(3) conversion, and what stands behind it.
#[derive(Clone)]
struct Form {
    before: Vec<u8>,
    zero: bool,
    width: usize,
    conversion: u8,
    after: Vec<u8>,
}
impl Form {
    fn read(text: &[u8]) -> Self {
        let mut form = Self {
            before: Vec::new(),
            zero: false,
            width: 0,
            conversion: 0,
            after: Vec::new(),
        };
        let mut rest = text;
        while let Some((&c, tail)) = rest.split_first() {
            let part = if form.conversion == 0 {
                &mut form.before
            } else {
                &mut form.after
            };
            rest = tail;
            if c != b'%' || tail.first() == Some(&b'%') {
                part.push(c);
                rest = &tail[usize::from(c == b'%')..];
                continue;
            }
            if form.conversion != 0 {
                part.push(c);
                continue;
            }
            form.zero = tail.starts_with(b"0");
            let digits = tail.iter().take_while(|c| c.is_ascii_digit()).count();
            let width = std::str::from_utf8(&tail[..digits]).ok();
            form.width = width.and_then(|s| s.parse().ok()).unwrap_or(0).min(16);
            let tail = &tail[digits..];
            let tail = tail.strip_prefix(b"l").unwrap_or(tail);
            form.conversion = tail.first().copied().unwrap_or(b'X');
            rest = tail.get(1..).unwrap_or_default();
        }
        form
    }
    fn show(&self, value: u32) -> Vec<u8> {
        let digits = match self.conversion {
            0 => String::new(),
            b'x' => format!("{value:x}"),
            b'o' => format!("{value:o}"),
            b'd' | b'i' | b'u' => value.to_string(),
            b'c' => char::from_u32(value)
                .filter(|c| !c.is_control())
                .map(String::from)
                .unwrap_or_default(),
            _ => format!("{value:X}"),
        };
        let mut out = self.before.clone();
        let fill = if self.zero { b'0' } else { b' ' };
        out.extend(std::iter::repeat_n(
            fill,
            self.width.saturating_sub(digits.len()),
        ));
        out.extend(digits.bytes());
        out.extend_from_slice(&self.after);
        super::layout::printable(&out)
    }
}

#[derive(Clone)]
pub(crate) struct Charset {
    /// None for UTF-8.
    classes: Option<Box<[Class; 256]>>,
    byte: Form,
    point: Form,
    /// The attribute that LESSBINFMT names, instead of standout.
    pub style: Option<&'static [u8]>,
}
impl Default for Charset {
    fn default() -> Self {
        Self {
            classes: None,
            byte: Form::read(b"<%02X>"),
            point: Form::read(b"<U+%04lX>"),
            style: None,
        }
    }
}

fn classes(definition: &[u8]) -> Option<Box<[Class; 256]>> {
    let mut list = Vec::new();
    let mut rest = definition;
    while !rest.is_empty() {
        let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        let count = std::str::from_utf8(&rest[..digits]).ok()?;
        let count = if digits == 0 { 1 } else { count.parse().ok()? };
        let class = match rest.get(digits)? {
            b'.' => Class::Text,
            b'c' => Class::Control,
            b'b' => Class::Binary,
            _ => return None,
        };
        list.extend(std::iter::repeat_n(class, usize::min(count, 256)));
        rest = &rest[digits + 1..];
    }
    let last = *list.last()?;
    list.resize(256, last);
    list.into_boxed_slice().try_into().ok()
}

impl Charset {
    pub fn from_environment(opt: &Options) -> Result<Self, &'static str> {
        let var = |name: &str| opt.env(name).filter(|value| !value.is_empty());
        let mut set = Self::default();
        if let Some(name) = var("LESSCHARSET") {
            let name = name.as_bytes();
            if !matches!(name, b"utf-8" | b"UTF-8" | b"utf8" | b"UTF8") {
                let known = SETS.iter().find(|(known, _)| known.as_bytes() == name);
                let (_, definition) = known.ok_or("invalid charset name")?;
                set.classes = classes(definition);
            }
        } else if let Some(definition) = var("LESSCHARDEF") {
            set.classes = Some(classes(definition.as_bytes()).ok_or("invalid chardef")?);
        } else {
            let names: Vec<_> = ["LC_ALL", "LC_CTYPE", "LANG"]
                .into_iter()
                .filter_map(var)
                .collect();
            let unicode = names.iter().any(|name| {
                let name = name.to_ascii_lowercase();
                let name = name.as_bytes();
                [b"utf-8".as_slice(), b"utf8"]
                    .iter()
                    .any(|set| name.windows(set.len()).any(|part| part == *set))
            });
            // A system that names no locale at all has UTF-8.
            if !unicode && !names.is_empty() {
                set.classes = classes(SETS[0].1);
            }
        }
        for (name, point) in [("LESSBINFMT", false), ("LESSUTFBINFMT", true)] {
            let Some(text) = var(name) else { continue };
            let mut text = text.as_bytes();
            if let [b'*', kind, rest @ ..] = text {
                text = rest;
                set.style = match kind {
                    b'k' => Some(b"\x1b[5m"),
                    b'd' => Some(b"\x1b[1m"),
                    b'u' => Some(b"\x1b[4m"),
                    b'n' => Some(b""),
                    _ => None,
                };
            }
            let form = Form::read(text);
            if point {
                set.point = form
            } else {
                set.byte = form
            }
        }
        Ok(set)
    }

    /// The first character of `text`. A byte that is no ASCII is `Invalid`,
    /// except in UTF-8.
    pub fn unit(&self, text: &[u8]) -> Option<Unit> {
        let Some(classes) = &self.classes else {
            return text.units().next();
        };
        let &b = text.first()?;
        let ascii = b.is_ascii_control() || b.is_ascii() && classes[usize::from(b)] == Class::Text;
        Some(if ascii {
            Unit::Scalar(char::from(b))
        } else {
            Unit::Invalid(b)
        })
    }
    /// Whether a character is always one byte.
    pub fn is_bytes(&self) -> bool {
        self.classes.is_some()
    }
    /// Whether a byte that is no ASCII is a character of this set.
    pub fn is_text(&self, b: u8) -> bool {
        let class = |classes: &[Class; 256]| classes[usize::from(b)] == Class::Text;
        self.classes.as_deref().is_some_and(class)
    }
    pub fn byte(&self, b: u8) -> Vec<u8> {
        self.byte.show(b.into())
    }
    pub fn point(&self, c: char) -> Vec<u8> {
        self.point.show(c.into())
    }
}

/// Characters of Unicode that show as a number: the controls that a terminal
/// acts on, the separators of lines, and the ones for private use.
pub(crate) fn unprintable(c: char) -> bool {
    matches!(c, '\u{80}'..='\u{9f}' | '\u{2028}' | '\u{2029}')
        || matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10ffff}')
}

/// How many characters at the start of a file have no place in a text.
pub(crate) fn binaries(mut start: &[u8], opt: &Options) -> usize {
    let mut count = 0;
    while let Some(unit) = opt.charset.unit(start) {
        if opt.ansi && start[0] == 27 {
            // -R takes any sequence for a color.
            start = &start[opt.sequences.at(start).len()..];
            continue;
        }
        let binary = match unit {
            Unit::Scalar('\x08' | '\t' | '\n' | '\r' | '\x0c') => false,
            Unit::Scalar(c) => c.is_ascii_control() || unprintable(c),
            Unit::Invalid(b) => !opt.charset.is_text(b),
        };
        count += usize::from(binary);
        start = &start[unit.width()..];
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_and_forms() {
        for (name, definition) in SETS {
            assert!(classes(definition).is_some(), "{name}");
        }
        let latin = classes(b"8bcccbcc18b95.33b.").unwrap();
        assert!(latin[0xa0] == Class::Text && latin[0x9f] == Class::Binary);
        assert!(latin[usize::from(b'\t')] == Class::Control);
        assert!(classes(b"8q").is_none());
        assert_eq!(Form::read(b"<%02X>").show(9), b"<09>");
        assert_eq!(Form::read(b"%d%%").show(255), b"255%");
        assert_eq!(Form::read(b"(%04lx)").show(0xe000), b"(e000)");
        assert_eq!(Form::read(b"x").show(1), b"x");
    }
}
