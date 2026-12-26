//! Character maps, charmap(5), and repertoire maps, repertoiremap(5).
use crate::lexer;
use crate::report::Report;
use bu_locale::charset::{Charset, Encoder};
use std::collections::HashMap;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// An encoded character. Every published character map needs four bytes at
/// most, and UTF-8 as first defined needs six.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Encoded {
    bytes: [u8; 7],
    len: u8,
}
impl Encoded {
    pub fn new(bytes: &[u8]) -> Option<Self> {
        let mut to = [0; 7];
        to.get_mut(..bytes.len())?.copy_from_slice(bytes);
        Some(Self {
            bytes: to,
            len: bytes.len() as u8,
        })
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
    fn next(mut self) -> Option<Self> {
        for byte in self.bytes[..usize::from(self.len)].iter_mut().rev() {
            let (value, carry) = byte.overflowing_add(1);
            *byte = value;
            if !carry {
                return Some(self);
            }
        }
        None
    }
}

pub struct Charmap {
    pub name: Vec<u8>,
    pub max: u32,
    /// The characters by code point, and by encoding.
    by_code: Vec<(u32, Encoded)>,
    by_bytes: Vec<(Encoded, u32)>,
    named: HashMap<Vec<u8>, Encoded>,
    /// The columns of the characters in `by_code`.
    columns: Vec<u8>,
}

impl Charmap {
    pub fn builtin(charset: Charset) -> Self {
        let mut map = Self {
            name: charset.name().as_bytes().to_vec(),
            max: match charset {
                Charset::Utf8 => 6,
                _ => charset.max_bytes() as u32,
            },
            by_code: Vec::new(),
            by_bytes: Vec::new(),
            named: HashMap::new(),
            columns: Vec::new(),
        };
        let mut encoder = Encoder::new(charset);
        let mut bytes = Vec::new();
        for c in '\0'..=char::MAX {
            bytes.clear();
            if encoder.push(c, &mut bytes) {
                encoder.finish(&mut bytes);
                // The published map of CP1258 has no character that is a letter and a mark.
                if bytes.len() <= charset.max_bytes() {
                    map.by_code
                        .extend(Encoded::new(&bytes).map(|b| (c as u32, b)));
                }
            }
        }
        map.index();
        let columns = |&(c, _): &(u32, Encoded)| {
            char::from_u32(c)
                .map(bu_locale::wcwidth)
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or(1)
        };
        map.columns = map.by_code.iter().map(columns).collect();
        map
    }

    pub fn parse(path: &Path, data: &[u8], report: &Report) -> Self {
        let mut parser = Parser {
            file: path.as_os_str().as_bytes(),
            report,
            line: 0,
            escape: b'\\',
            comment: b'#',
            min: None,
        };
        let mut map = parser.charmap(data);
        if map.name.is_empty() {
            map.name = path.file_name().unwrap_or_default().as_bytes().to_vec();
        }
        map
    }

    fn index(&mut self) {
        // The first definition of a character counts.
        self.by_code.sort_by_key(|&(c, _)| c);
        self.by_code.dedup_by_key(|&mut (c, _)| c);
        self.by_bytes = self.by_code.iter().map(|&(c, b)| (b, c)).collect();
        self.by_bytes.sort();
        self.by_bytes.dedup_by_key(|&mut (b, _)| b);
    }

    pub fn encode(&self, c: u32) -> Option<&[u8]> {
        let at = self.by_code.binary_search_by_key(&c, |&(c, _)| c).ok()?;
        Some(self.by_code[at].1.as_bytes())
    }
    pub fn decode(&self, bytes: &[u8]) -> Option<u32> {
        let key = Encoded::new(bytes)?;
        let at = self.by_bytes.binary_search_by_key(&key, |&(b, _)| b).ok()?;
        Some(self.by_bytes[at].1)
    }
    pub fn named(&self, name: &[u8]) -> Option<&[u8]> {
        self.named.get(name).map(Encoded::as_bytes)
    }

    /// The characters with their columns.
    pub fn widths(&self) -> impl Iterator<Item = (u32, u8)> + '_ {
        self.by_code
            .iter()
            .zip(&self.columns)
            .map(|(&(c, _), &width)| (c, width))
    }

    /// The characters whose bytes are from one value to another.
    pub fn between(&self, from: Encoded, to: Encoded) -> impl Iterator<Item = u32> + '_ {
        let start = self.by_bytes.partition_point(|&(b, _)| b < from);
        self.by_bytes[start..]
            .iter()
            .take_while(move |&&(b, _)| b <= to)
            .filter(move |&&(b, _)| b.len == from.len)
            .map(|&(_, c)| c)
    }

    /// Whether it has every character, so that none needs another in its place.
    pub fn is_complete(&self) -> bool {
        self.name == b"UTF-8"
    }

    /// Whether the characters that ISO C needs have the bytes of ASCII.
    pub fn is_ascii_compatible(&self) -> bool {
        let printed = (0x20..0x7f).filter(|&c| !b"$@`".contains(&(c as u8)));
        [0, 9, 11, 12]
            .into_iter()
            .chain(printed)
            .all(|c| self.encode(c) == Some(&[c as u8]))
    }
}

struct Parser<'a> {
    file: &'a [u8],
    report: &'a Report,
    line: usize,
    escape: u8,
    comment: u8,
    min: Option<u32>,
}

/// One line that is being read.
struct Line<'a>(&'a [u8]);
impl<'a> Line<'a> {
    fn trim(&mut self) {
        self.0 = self.0.trim_ascii_start();
    }
    fn word(&mut self) -> &'a [u8] {
        self.trim();
        let end = self
            .0
            .iter()
            .position(u8::is_ascii_whitespace)
            .unwrap_or(self.0.len());
        let (word, rest) = self.0.split_at(end);
        self.0 = rest;
        word
    }
    fn number(&mut self) -> Option<u32> {
        std::str::from_utf8(self.word()).ok()?.parse().ok()
    }
    /// The name in `<name>`, or nothing when the line goes on with something
    /// else.
    fn name(&mut self, escape: u8) -> Option<Vec<u8>> {
        self.trim();
        let mut rest = self.0.strip_prefix(b"<")?;
        let mut name = Vec::new();
        loop {
            let (&b, tail) = rest.split_first()?;
            rest = tail;
            match b {
                b'>' => break,
                _ if b == escape => {
                    let (&b, tail) = rest.split_first()?;
                    name.push(b);
                    rest = tail;
                }
                _ => name.push(b),
            }
        }
        self.0 = rest;
        Some(name)
    }
    fn dots(&mut self) -> usize {
        self.trim();
        let n = self.0.iter().take_while(|&&b| b == b'.').count();
        self.0 = &self.0[n..];
        n
    }
    /// A run of escaped bytes, such as `/xe2/x80/x8b`.
    fn bytes(&mut self, escape: u8) -> Option<Vec<u8>> {
        self.trim();
        let mut out = Vec::new();
        while let Some(rest) = self.0.strip_prefix(&[escape]) {
            let (base, max, digits) = match rest.first()? {
                b'x' => (16, 2, &rest[1..]),
                b'd' => (10, 3, &rest[1..]),
                _ => (8, 3, rest),
            };
            let n = digits
                .iter()
                .take(max)
                .take_while(|&&b| char::from(b).is_digit(base))
                .count();
            let value = std::str::from_utf8(&digits[..n]).ok()?;
            out.push(u8::try_from(u32::from_str_radix(value, base).ok()?).ok()?);
            self.0 = &digits[n..];
        }
        (!out.is_empty()).then_some(out)
    }
}

/// The names from one to another, with the code points of those that have one.
pub fn sequence(from: &[u8], to: &[u8], hexadecimal: bool) -> Option<Vec<Vec<u8>>> {
    let base = if hexadecimal { 16 } else { 10 };
    let digits = |name: &[u8]| {
        name.iter()
            .rev()
            .take_while(|&&b| char::from(b).is_digit(base))
            .count()
    };
    let n = digits(from).min(digits(to));
    let (prefix, first) = from.split_at(from.len() - n);
    let (same, last) = to.split_at(to.len() - n);
    let value = |s: &[u8]| u32::from_str_radix(std::str::from_utf8(s).ok()?, base).ok();
    let (first, last) = (value(first)?, value(last)?);
    // No character map has more characters than Unicode.
    if prefix != same || last < first || last - first > 0x10_ffff {
        return None;
    }
    Some(
        (first..=last)
            .map(|v| {
                let number = if hexadecimal {
                    format!("{v:0n$X}")
                } else {
                    format!("{v:0n$}")
                };
                [prefix, number.as_bytes()].concat()
            })
            .collect(),
    )
}

impl Parser<'_> {
    fn error(&self, message: &str) {
        self.report.source(self.file, self.line, message);
    }

    fn charmap(&mut self, data: &[u8]) -> Charmap {
        let mut map = Charmap {
            name: Vec::new(),
            max: 0,
            by_code: Vec::new(),
            by_bytes: Vec::new(),
            named: HashMap::new(),
            columns: Vec::new(),
        };
        enum Part {
            Head,
            Map,
            After,
            Width,
        }
        let mut part = Part::Head;
        for text in data.split(|&b| b == b'\n') {
            self.line += 1;
            let mut line = Line(text);
            line.trim();
            if line.0.is_empty() || line.0[0] == self.comment {
                continue;
            }
            match part {
                Part::Head => match line.word() {
                    b"CHARMAP" => {
                        map.max = map.max.max(1);
                        part = Part::Map;
                    }
                    word => self.setting(&mut map, word, &mut line),
                },
                Part::Map => {
                    if line.0.starts_with(b"END") {
                        part = Part::After;
                        map.index();
                        map.columns = vec![1; map.by_code.len()];
                    } else {
                        self.character(&mut map, line);
                    }
                }
                Part::After => match line.word() {
                    b"WIDTH" => part = Part::Width,
                    b"WIDTH_DEFAULT" => match line.number().and_then(|n| u8::try_from(n).ok()) {
                        Some(n) => map.columns.fill(n),
                        None => self.error("value for WIDTH_DEFAULT must be an integer"),
                    },
                    b"WIDTH_VARIABLE" => {}
                    _ => self.error("WIDTH definition expected"),
                },
                Part::Width => {
                    if line.0.starts_with(b"END") {
                        part = Part::After;
                    } else if self.width(&mut map, line).is_none() {
                        self.error("syntax error in WIDTH definition: invalid width given");
                    }
                }
            }
        }
        if !matches!(part, Part::After) {
            self.error("syntax error in CHARMAP definition: premature end of file");
        }
        map
    }

    fn setting(&mut self, map: &mut Charmap, word: &[u8], line: &mut Line<'_>) {
        let value = Line(line.0).word();
        match word {
            b"<code_set_name>" => {
                map.name = value
                    .strip_prefix(b"\"")
                    .and_then(|v| v.strip_suffix(b"\""))
                    .unwrap_or(value)
                    .to_vec()
            }
            b"<comment_char>" | b"comment_char" if value.len() == 1 => self.comment = value[0],
            b"<escape_char>" | b"escape_char" if value.len() == 1 => self.escape = value[0],
            b"<mb_cur_max>" | b"<mb_cur_min>" => match line.number() {
                Some(n) if n > 0 && word == b"<mb_cur_max>" => map.max = n,
                Some(n) if n > 0 => self.min = Some(n),
                _ => self.error("value of mb_cur_min and mb_cur_max must be a positive number"),
            },
            // What ISO 2022 needs, which no locale does.
            b"<escseq>" | b"<addset>" | b"<include>" => {}
            _ => self.error("syntax error in prolog: invalid definition"),
        }
    }

    fn character(&self, map: &mut Charmap, mut line: Line<'_>) {
        let Some(from) = line.name(self.escape) else {
            return self.error("syntax error in CHARMAP definition: no symbolic name given");
        };
        let dots = line.dots();
        let list = if dots == 0 {
            vec![from]
        } else {
            let hexadecimal = dots == 2 || lexer::code(&from).is_some();
            let to = line.name(self.escape);
            let Some(list) = to.and_then(|to| sequence(&from, &to, hexadecimal)) else {
                return self.error(
                    "syntax error in CHARMAP definition: invalid names for character range",
                );
            };
            list
        };
        let Some(bytes) = line.bytes(self.escape) else {
            return self.error("syntax error in CHARMAP definition: invalid encoding given");
        };
        let len = bytes.len() as u32;
        if len < self.min.unwrap_or(map.max) {
            self.error("too few bytes in character encoding");
            return;
        }
        if len > map.max {
            self.error("too many bytes in character encoding");
            return;
        }
        let mut next = Encoded::new(&bytes);
        for name in list {
            let Some(bytes) = next else {
                return self.error("resulting bytes for range not representable.");
            };
            match lexer::code(&name) {
                Some(c) => map.by_code.push((c, bytes)),
                None => {
                    map.named.entry(name).or_insert(bytes);
                }
            }
            next = bytes.next();
        }
    }

    fn width(&self, map: &mut Charmap, mut line: Line<'_>) -> Option<()> {
        let from = line.name(self.escape)?;
        let to = if line.dots() > 0 {
            line.name(self.escape)?
        } else {
            from.clone()
        };
        let width = u8::try_from(line.number()?).ok()?;
        let find = |name: &[u8]| match lexer::code(name) {
            Some(c) => map.encode(c).and_then(Encoded::new),
            None => map.named.get(name).copied(),
        };
        if let (Some(from), Some(to)) = (find(&from), find(&to)) {
            let codes: Vec<u32> = map.between(from, to).collect();
            for c in codes {
                if let Ok(at) = map.by_code.binary_search_by_key(&c, |&(c, _)| c) {
                    map.columns[at] = width;
                }
            }
        } else {
            self.error("unknown character in WIDTH definition");
        }
        Some(())
    }
}

/// Symbolic names and their code points.
#[derive(Default)]
pub struct Repertoire(HashMap<Vec<u8>, u32>);

impl Repertoire {
    pub fn code(&self, name: &[u8]) -> Option<u32> {
        self.0.get(name).copied()
    }

    pub fn parse(file: &[u8], data: &[u8], report: &Report) -> Self {
        let mut parser = Parser {
            file,
            report,
            line: 0,
            escape: b'\\',
            comment: b'#',
            min: None,
        };
        let mut map = HashMap::new();
        let mut inside = false;
        let mut ended = false;
        for text in data.split(|&b| b == b'\n') {
            parser.line += 1;
            let mut line = Line(text);
            line.trim();
            if ended || line.0.is_empty() || line.0[0] == parser.comment {
                continue;
            }
            if !inside {
                let word = line.word();
                let value = line.word();
                match word {
                    b"comment_char" | b"<comment_char>" if value.len() == 1 => {
                        parser.comment = value[0]
                    }
                    b"escape_char" | b"<escape_char>" if value.len() == 1 => {
                        parser.escape = value[0]
                    }
                    b"CHARIDS" => inside = true,
                    _ => parser.error("syntax error in repertoire map definition"),
                }
                continue;
            }
            if line.0.starts_with(b"END") {
                ended = true;
                continue;
            }
            let entry = (|| {
                let from = line.name(parser.escape)?;
                let dots = line.dots();
                let list = if dots == 0 {
                    vec![from]
                } else {
                    let to = line.name(parser.escape)?;
                    sequence(&from, &to, dots == 2)?
                };
                let first = lexer::code(&line.name(parser.escape)?)?;
                Some((list, first))
            })();
            match entry {
                Some((list, first)) => {
                    for (name, c) in list.into_iter().zip(first..) {
                        map.entry(name).or_insert(c);
                    }
                }
                None => {
                    parser.error("syntax error in repertoire map definition: no Unicode name given")
                }
            }
        }
        if !ended {
            parser.error("syntax error in repertoire map definition: premature end of file");
        }
        Self(map)
    }
}

/// `locale -k ctype-mb-cur-max` says the same of the locales that Debian's localedef makes
/// with these maps. Its map of ISO_6937 doesn't say that a letter with an accent has two
/// bytes, so there localedef refuses those letters.
#[test]
fn a_built_in_map_has_no_longer_code_than_it_says() {
    for (name, max) in [
        ("CP1258", 1),
        ("CP1255", 1),
        ("TCVN5712-1", 2),
        ("JOHAB", 2),
        ("ISO_6937", 2),
    ] {
        let map = Charmap::builtin(Charset::parse(name).unwrap());
        assert_eq!(map.max, max, "{name}");
        let longest = map.by_code.iter().map(|(_, code)| u32::from(code.len));
        assert_eq!(longest.max(), Some(max), "{name}");
    }
}
