use crate::color::Rules;
use std::io::{self, Write};

fn error(text: impl Into<String>) -> io::Error {
    io::Error::other(text.into())
}

/// What a field shows.
enum Kind {
    /// The text before the field alone.
    Text,
    /// An offset. The other offset, of the end, is shown once, after the data.
    Offset,
    Character,
    /// The text before the first zero byte.
    Text8,
    /// `_c`, `_p`, or `_u`.
    Named(u8),
    Signed,
    Unsigned,
    Float,
}

struct Field {
    literal: Vec<u8>,
    kind: Kind,
    /// `%`, the flags, the width, the precision, and a letter for `bu_fmt`.
    spec: String,
    left: bool,
    width: usize,
    precision: Option<usize>,
    /// The base and the padding of a number without other flags or a precision.
    plain: Option<(u64, u8)>,
    bytes: usize,
    colors: Option<Rules>,
}

pub struct Unit {
    repeat: Option<usize>,
    fields: Vec<Field>,
    /// The unit has the offset of the end.
    end: bool,
    /// What one round of the unit adds to the length of a block.
    size: usize,
}

pub struct Format(Vec<Unit>);

/// Digits at the front of a text, and what follows them.
fn digits(text: &[u8]) -> (&[u8], &[u8]) {
    text.split_at(text.iter().take_while(|b| b.is_ascii_digit()).count())
}
/// A count that is not written is no count. One that is too long is an error.
fn count(digits: &[u8]) -> Option<Option<usize>> {
    if digits.is_empty() {
        return Some(None);
    }
    let n = std::str::from_utf8(digits).ok()?.parse::<usize>().ok()?;
    (n <= 1 << 24).then_some(Some(n))
}

/// The text of a format: a few letters after a backslash have a meaning, and any other
/// character stands for itself.
fn unescaped(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.iter();
    while let Some(&b) = bytes.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        out.extend(bytes.next().map(|&b| match b {
            b'a' => 7,
            b'b' => 8,
            b'f' => 12,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 11,
            b => b,
        }));
    }
    out
}

impl Unit {
    fn parse(
        repeat: Option<usize>,
        count: Option<usize>,
        text: &[u8],
        color: bool,
    ) -> io::Result<Self> {
        let count = count.filter(|&n| n > 0);
        let mut fields = Vec::new();
        let mut src = text;
        let mut literal = Vec::new();
        let mut end = false;
        let mut conversions = 0;
        while let Some(at) = src.iter().position(|&b| b == b'%') {
            literal.extend(unescaped(&src[..at]));
            let tail = &src[at + 1..];
            if let Some(rest) = tail.strip_prefix(b"%") {
                literal.push(b'%');
                src = rest;
                continue;
            }
            let flags = tail.iter().take_while(|b| b"#- +0".contains(b)).count();
            let (width, rest) = digits(&tail[flags..]);
            let (precision, rest) = match rest.strip_prefix(b".") {
                Some(rest) => {
                    let (digits, rest) = digits(rest);
                    (Some(digits), rest)
                }
                None => (None, rest),
            };
            // `_a` and `_A` have one more letter, the base.
            let len = match rest {
                [b'_', b'a' | b'A', ..] => 3,
                [b'_', ..] => 2,
                _ => 1,
            };
            let code = String::from_utf8_lossy(&rest[..len.min(rest.len())]).into_owned();
            let unknown = || error(format!("bad conversion character %{code}"));
            let whole = |n| self::count(n).ok_or_else(|| error("bad format"));
            let width = whole(width)?.unwrap_or(0);
            let precision = precision.map(whole).transpose()?.map(|n| n.unwrap_or(0));
            let (kind, sizes, letter): (_, &[usize], _) = match code.as_bytes() {
                [b'_', which @ (b'a' | b'A'), base @ (b'd' | b'o' | b'x')] => {
                    end |= *which == b'A';
                    (Kind::Offset, &[0], *base)
                }
                b"c" => (Kind::Character, &[1], b'c'),
                b"_c" | b"_p" | b"_u" => (Kind::Named(code.as_bytes()[1]), &[1], b's'),
                b"s" => (Kind::Text8, &[], b's'),
                [letter @ (b'd' | b'i')] => (Kind::Signed, &[4, 1, 2, 8], *letter),
                [letter @ (b'o' | b'u' | b'x' | b'X')] => (Kind::Unsigned, &[4, 1, 2, 8], *letter),
                [letter @ (b'e' | b'E' | b'f' | b'g' | b'G')] => (Kind::Float, &[8, 4], *letter),
                _ => return Err(unknown()),
            };
            let bytes = match kind {
                Kind::Offset => 0,
                Kind::Text8 => count
                    .or(precision.filter(|&n| n > 0))
                    .ok_or_else(|| error("%s requires a precision or a byte count"))?,
                _ => count.unwrap_or(sizes[0]),
            };
            if !sizes.is_empty() && !sizes.contains(&bytes) {
                return Err(error(format!(
                    "bad byte count for conversion character {code}"
                )));
            }
            conversions += usize::from(bytes > 0);
            if count.is_some() && conversions > 1 {
                return Err(error("byte count with multiple conversion characters"));
            }
            src = &rest[len..];
            let mut colors = None;
            if let Some(rest) = src.strip_prefix(b"_L") {
                let rules = rest.strip_prefix(b"[");
                let rules = rules.and_then(|r| Some((r, r.iter().position(|&b| b == b']')?)));
                let (rest, at) = rules.ok_or_else(|| error("bad conversion character %_L"))?;
                if color {
                    let rules = Rules::parse(&rest[..at], bytes)
                        .ok_or_else(|| error("bad byte count for conversion character _L"))?;
                    colors = Some(rules);
                }
                src = &rest[at + 1..];
            }
            let layout = String::from_utf8_lossy(&tail[..tail.len() - rest.len()]);
            let base = match letter {
                b'o' => Some(8),
                b'd' if matches!(kind, Kind::Offset) => Some(10),
                b'u' => Some(10),
                b'x' => Some(16),
                _ => None,
            };
            let padding = match &tail[..flags] {
                b"" => Some(b' '),
                b"0" => Some(b'0'),
                _ => None,
            };
            let plain = base.zip(padding).filter(|_| precision.is_none());
            fields.push(Field {
                literal: std::mem::take(&mut literal),
                kind,
                spec: format!("%{layout}{}", letter as char),
                left: tail[..flags].contains(&b'-'),
                width,
                precision,
                plain,
                bytes,
                colors,
            });
        }
        literal.extend(unescaped(src));
        if !literal.is_empty() {
            fields.push(Field {
                literal,
                kind: Kind::Text,
                spec: String::new(),
                left: false,
                width: 0,
                precision: None,
                plain: None,
                bytes: 0,
                colors: None,
            });
        }
        let size = count.unwrap_or_else(|| fields.iter().map(|f| f.bytes).sum());
        Ok(Self {
            repeat,
            fields,
            end,
            size,
        })
    }
    pub fn has_end(&self) -> bool {
        self.end
    }
    /// Show the offset of the end, with the text around it.
    pub fn finish(&self, out: &mut impl Write, offset: u64) -> io::Result<()> {
        for field in &self.fields {
            match field.kind {
                Kind::Text => out.write_all(&field.literal)?,
                Kind::Offset => field.print(out, offset, &[])?,
                _ => {}
            }
        }
        Ok(())
    }
}

impl Format {
    /// `color` says whether to color what the format names.
    pub fn parse(text: impl AsRef<[u8]>, color: bool) -> io::Result<Self> {
        let whole = text.as_ref();
        let bad = || error(format!("bad format {{{}}}", String::from_utf8_lossy(whole)));
        let mut text = whole.trim_ascii();
        let mut units = Vec::new();
        while !text.is_empty() {
            let (repeat, rest) = digits(text);
            if !repeat.is_empty() && !rest.starts_with(b"/") && rest == rest.trim_ascii_start() {
                return Err(bad());
            }
            let mut rest = rest.trim_ascii_start();
            let mut size: &[u8] = &[];
            if let Some(after) = rest.strip_prefix(b"/") {
                (size, rest) = digits(after.trim_ascii_start());
                if !size.is_empty() && rest == rest.trim_ascii_start() {
                    return Err(bad());
                }
                rest = rest.trim_ascii_start();
            }
            let quoted = rest.strip_prefix(b"\"").ok_or_else(bad)?;
            let end = quoted.iter().position(|&b| b == b'"').ok_or_else(bad)?;
            let (repeat, size) = (count(repeat).ok_or_else(bad)?, count(size).ok_or_else(bad)?);
            units.push(Unit::parse(repeat, size, &quoted[..end], color)?);
            text = quoted[end + 1..].trim_ascii_start();
        }
        Ok(Self(units))
    }
    pub fn size(&self) -> usize {
        self.0
            .iter()
            .map(|u| u.size.saturating_mul(u.repeat.unwrap_or(1)))
            .fold(0, usize::saturating_add)
    }
    pub fn units(&self) -> impl Iterator<Item = &Unit> {
        self.0.iter()
    }
    pub fn print(
        &self,
        out: &mut impl Write,
        offset: u64,
        data: &[u8],
        block: usize,
    ) -> io::Result<()> {
        let mut pos = 0;
        // What follows the offset of the end is not shown.
        let units = self.0.iter().take_while(|u| !u.end);
        for (index, u) in units.enumerate() {
            let times = u.repeat.unwrap_or_else(|| {
                if index + 1 == self.0.len() && u.size > 0 {
                    1 + (block - self.size()) / u.size
                } else {
                    1
                }
            });
            for i in 0..times {
                for (j, f) in u.fields.iter().enumerate() {
                    if matches!(f.kind, Kind::Text) {
                        let mut text = f.literal.as_slice();
                        if times > 1 && i + 1 == times && j + 1 == u.fields.len() {
                            // The last round has no blank at its end.
                            if let [rest @ .., b' ' | b'\t'..=b'\r'] = text {
                                text = rest;
                            }
                        }
                        out.write_all(text)?;
                    } else if pos >= data.len() && data.len() < block {
                        f.blank(out, offset.wrapping_add(pos as u64))?;
                    } else {
                        let there = &data[pos..(pos + f.bytes).min(data.len())];
                        f.print(out, offset.wrapping_add(pos as u64), there)?;
                    }
                    pos += f.bytes;
                }
            }
        }
        Ok(())
    }
}

/// The most digits of a number, in octal.
const DIGITS: usize = 22;
const CONTROLS: [&str; 32] = [
    "nul", "soh", "stx", "etx", "eot", "enq", "ack", "bel", "bs", "ht", "lf", "vt", "ff", "cr",
    "so", "si", "dle", "dc1", "dc2", "dc3", "dc4", "nak", "syn", "etb", "can", "em", "sub", "esc",
    "fs", "gs", "rs", "us",
];

impl Field {
    /// Write what `show` writes, after the text before the field, in the field's color.
    fn colored<W: Write>(
        &self,
        out: &mut W,
        offset: u64,
        value: u64,
        data: &[u8],
        show: impl FnOnce(&mut W) -> io::Result<()>,
    ) -> io::Result<()> {
        let color = self
            .colors
            .as_ref()
            .and_then(|rules| rules.color(offset, value, data));
        if let Some(color) = color {
            write!(out, "\x1b[{color}m")?;
        }
        out.write_all(&self.literal)?;
        show(out)?;
        if color.is_some() {
            out.write_all(b"\x1b[0m")?;
        }
        Ok(())
    }
    /// The place of a field past the end of the data.
    fn blank(&self, out: &mut impl Write, offset: u64) -> io::Result<()> {
        let data = vec![0; if self.colors.is_some() { self.bytes } else { 0 }];
        self.colored(out, offset, 0, &data, |out| {
            write!(out, "{:1$}", "", self.width)
        })
    }
    fn pad(&self, out: &mut impl Write, text: &[u8]) -> io::Result<()> {
        let text = &text[..text.len().min(self.precision.unwrap_or(text.len()))];
        let blanks = self.width.saturating_sub(text.len());
        if !self.left {
            write!(out, "{:blanks$}", "")?;
        }
        out.write_all(text)?;
        if self.left {
            write!(out, "{:blanks$}", "")?;
        }
        Ok(())
    }
    fn print(&self, out: &mut impl Write, offset: u64, data: &[u8]) -> io::Result<()> {
        // An integer that the end of the data cuts has zeros there.
        let mut whole = [0; 8];
        let n = data.len().min(8);
        whole[..n].copy_from_slice(&data[..n]);
        let value = match self.kind {
            Kind::Offset => offset,
            _ => u64::from_le_bytes(whole),
        };
        self.colored(out, offset, value, data, |out| {
            let text = match self.kind {
                Kind::Text => return Ok(()),
                Kind::Character => {
                    // A character has no precision.
                    let blanks = self.width.saturating_sub(1);
                    let (before, after) = if self.left { (0, blanks) } else { (blanks, 0) };
                    write!(out, "{:before$}", "")?;
                    out.write_all(&data[..1])?;
                    return write!(out, "{:after$}", "");
                }
                Kind::Text8 => {
                    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
                    return self.pad(out, &data[..end]);
                }
                Kind::Named(which) => return self.named(out, which, data[0]),
                Kind::Signed => {
                    let shift = 64 - self.bytes * 8;
                    (((value << shift) as i64) >> shift).to_string()
                }
                Kind::Float => {
                    let value = match self.bytes {
                        4 => f64::from(f32::from_bits(value as u32)),
                        _ => f64::from_bits(value),
                    };
                    let text =
                        bu_fmt::real(&self.spec, value).ok_or_else(|| error("bad format"))?;
                    return out.write_all(text.as_bytes());
                }
                Kind::Offset | Kind::Unsigned => match self.plain {
                    Some((base, padding)) if self.width <= DIGITS => {
                        return self.digits(out, value, base, padding);
                    }
                    _ => value.to_string(),
                },
            };
            let text = bu_fmt::number(&self.spec, &text).ok_or_else(|| error("bad format"))?;
            out.write_all(text.as_bytes())
        })
    }
    /// A number as most formats ask for it, without a string for each one.
    fn digits(&self, out: &mut impl Write, value: u64, base: u64, padding: u8) -> io::Result<()> {
        let mut text = [padding; DIGITS];
        let mut at = DIGITS;
        let mut rest = value;
        loop {
            at -= 1;
            text[at] = b"0123456789abcdef"[(rest % base) as usize];
            rest /= base;
            if rest == 0 {
                break;
            }
        }
        out.write_all(&text[at.min(DIGITS - self.width)..])
    }
    fn named(&self, out: &mut impl Write, which: u8, b: u8) -> io::Result<()> {
        let escape = match b {
            _ if which == b'p' => None,
            0 => Some("\\0"),
            7 => Some("\\a"),
            8 => Some("\\b"),
            9 => Some("\\t"),
            10 => Some("\\n"),
            11 => Some("\\v"),
            12 => Some("\\f"),
            13 => Some("\\r"),
            _ => None,
        };
        match (which, b) {
            (_, b' '..=b'~') => self.pad(out, &[b]),
            (b'p', _) => self.pad(out, b"."),
            (b'u', 0..32) => self.pad(out, CONTROLS[usize::from(b)].as_bytes()),
            (b'u', 127) => self.pad(out, b"del"),
            (b'u', _) => self.pad(out, format!("{b:02x}").as_bytes()),
            _ => match escape {
                Some(text) => self.pad(out, text.as_bytes()),
                None => self.pad(out, format!("{b:03o}").as_bytes()),
            },
        }
    }
}
