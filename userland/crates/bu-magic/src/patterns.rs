//! Pattern files, as the magic(5) manual page describes them. What that page
//! leaves open, such as how strong each test is, was learned by running the
//! reference on small pattern files.
mod parse;
mod run;
mod show;

use bu_regex::Regex;
use std::cmp::{Ordering, Reverse};

pub use run::{search, Bounds, Found, Options};

/// The most bytes that a message keeps.
const MESSAGE_LIMIT: usize = 63;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Order {
    Native,
    Little,
    Big,
    /// PDP-11: big-endian halves, each of them little-endian.
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clock {
    Utc,
    Local,
    /// 100-nanosecond steps since 1601.
    Windows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Integer(usize, Order),
    Float(usize, Order),
    Date(usize, Order, Clock),
    DosDate(Order),
    DosTime(Order),
    /// Seven bits in each of four bytes.
    Id3(Order),
    Text,
    Counted,
    Text16(Order),
    Regex,
    Search,
    Octal,
    Guid(Order),
    Offset,
    Default,
    Clear,
    Name,
    Use,
    Indirect,
}
impl Kind {
    /// Tests of a string, which take flags and no mask.
    fn is_text(self) -> bool {
        matches!(
            self,
            Self::Text | Self::Counted | Self::Text16(_) | Self::Regex | Self::Search | Self::Octal
        )
    }
    /// The size of the value, for the kinds that compare numbers.
    fn width(self) -> Option<usize> {
        match self {
            Self::Integer(width, _) | Self::Float(width, _) | Self::Date(width, ..) => Some(width),
            Self::DosDate(_) | Self::DosTime(_) => Some(2),
            Self::Id3(_) => Some(4),
            Self::Offset => Some(8),
            _ => None,
        }
    }
}

/// How a string is compared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Flags {
    /// `W`: a run of blanks stands for one at least as long.
    compact: bool,
    /// `w`: blanks can be missing.
    optional: bool,
    /// `c`: lower case in the pattern also matches upper case.
    lower: bool,
    /// `C`: the other way around.
    upper: bool,
    text: bool,
    binary: bool,
    trim: bool,
    word: bool,
    /// `s`: the next relative offset counts from the start of the match.
    start: bool,
    /// `l`: the range of a regex counts lines.
    lines: bool,
}
impl Flags {
    /// One bit each. Between equal tests, the larger number is tried first.
    fn bits(self) -> u64 {
        let flags = [
            self.compact,
            self.optional,
            self.lower,
            self.upper,
            self.start,
            self.text,
            self.binary,
            self.lines,
            self.trim,
            self.word,
        ];
        let set = flags.iter().enumerate().filter(|flag| *flag.1);
        set.map(|(i, _)| 1 << i).sum()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Amount {
    Number(i64),
    /// Read from the file, this far from the pointer itself.
    At(i64),
}

/// An offset that is read from the file.
#[derive(Clone, Copy, Debug)]
struct Pointer {
    relative: bool,
    letter: u8,
    signed: bool,
    change: Option<(u8, Amount)>,
}

#[derive(Clone, Copy, Debug)]
struct Place {
    offset: i64,
    /// Counts back from the end.
    from_end: bool,
    /// Counts from the end of the match one level up.
    relative: bool,
    pointer: Option<Pointer>,
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    None,
    Number(u64),
    Float(f64),
    Bytes(Vec<u8>),
}

struct Line {
    number: usize,
    level: usize,
    place: Place,
    kind: Kind,
    /// The name of the type as it was written.
    type_name: String,
    unsigned: bool,
    flags: Flags,
    range: usize,
    /// The length prefix of a counted string, and whether it counts itself.
    prefix: (usize, Order, bool),
    /// `indirect/r`
    from_entry: bool,
    mask: Option<(u8, u64)>,
    operator: u8,
    value: Value,
    regex: Option<Regex>,
    /// `\b`: no blank before the message.
    joined: bool,
    message: Vec<u8>,
    mime: Vec<u8>,
    apple: Vec<u8>,
    extensions: Vec<u8>,
    strength: Option<(u8, u64)>,
}

/// A line at level 0 and the lines below it. One without strength is not tried.
struct Entry {
    file: usize,
    lines: Vec<Line>,
    strength: u64,
    text: bool,
}

/// The patterns of one path of -m.
#[derive(Default)]
pub struct Patterns {
    files: Vec<Vec<u8>>,
    entries: Vec<Entry>,
    named: Vec<Entry>,
}

/// Some lines were wrong. The warnings say which ones.
#[derive(Debug)]
pub struct Unusable;

impl Patterns {
    /// Each file has a name for the warnings and its text.
    pub fn parse(
        files: Vec<(Vec<u8>, Vec<u8>)>,
        warn: &mut dyn FnMut(String),
    ) -> (Self, Result<(), Unusable>) {
        let mut patterns = Self {
            files: Vec::new(),
            entries: Vec::new(),
            named: Vec::new(),
        };
        let mut sound = true;
        for (index, (name, text)) in files.into_iter().enumerate() {
            sound &= parse::file(&mut patterns, index, &name, &text, warn);
            patterns.files.push(name);
        }
        patterns.entries.sort_by(order);
        let result = if sound { Ok(()) } else { Err(Unusable) };
        (patterns, result)
    }

    /// The last file that has the name counts, and there the first place.
    fn name(&self, name: &[u8]) -> Option<&Entry> {
        let wanted = |entry: &&Entry| matches!(&entry.lines[0].value, Value::Bytes(b) if b == name);
        let entries = self.named.iter().rev().filter(wanted);
        entries.max_by_key(|entry| entry.file)
    }
}

/// Whether the front bytes are those of a database that the reference compiled.
pub fn is_foreign_database(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1c, 0x04, 0x1e, 0xf1]) || bytes.starts_with(&[0xf1, 0x1e, 0x04, 0x1c])
}

/// The lines that count, which -C writes and -m reads again.
pub fn compile(files: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"# Compiled by file -C\n".to_vec();
    for (_, text) in files {
        for line in text.split(|&b| b == b'\n') {
            if !parse::is_comment(line) {
                out.extend(line);
                out.push(b'\n');
            }
        }
    }
    out
}

/// The strongest first. Between equals, the reference compares its records from
/// the first byte, so the same fields decide here.
fn order(a: &Entry, b: &Entry) -> Ordering {
    fn key(entry: &Entry) -> impl Ord + '_ {
        let line = &entry.lines[0];
        let pointer = line.place.pointer;
        let front = u8::from(pointer.is_some())
            | u8::from(line.place.relative) << 1
            | u8::from(pointer.is_some_and(|p| p.relative)) << 2
            | u8::from(line.unsigned) << 3
            | u8::from(line.joined) << 4
            | u8::from(line.place.from_end) << 7;
        let factor = line.strength.map_or(0, |(_, factor)| factor);
        let (length, value) = match &line.value {
            Value::Bytes(bytes) => {
                let prefix = usize::from(line.kind == Kind::Counted);
                (bytes.len() + prefix, bytes.clone())
            }
            Value::Number(n) => (0, n.to_le_bytes().to_vec()),
            Value::Float(n) if line.kind.width() == Some(4) => {
                (0, (*n as f32).to_le_bytes().to_vec())
            }
            Value::Float(n) => (0, n.to_le_bytes().to_vec()),
            Value::None => (0, Vec::new()),
        };
        let mask = match line.mask {
            Some((_, mask)) => mask,
            None => line.range as u64 | line.flags.bits() << 32,
        };
        (
            Reverse(entry.strength),
            Reverse((front, factor, line.operator, length, rank(line.kind))),
            Reverse((
                line.place.offset.to_le_bytes(),
                mask.to_le_bytes(),
                value,
                &line.message,
            )),
        )
    }
    key(a).cmp(&key(b))
}

/// The place of each type in the order of the reference's records.
fn rank(kind: Kind) -> usize {
    use {Clock::*, Kind::*, Order::*};
    let kinds = [
        Integer(1, Native),
        Integer(2, Native),
        Integer(4, Native),
        Text,
        Date(4, Native, Utc),
        Integer(2, Big),
        Integer(4, Big),
        Date(4, Big, Utc),
        Integer(2, Little),
        Integer(4, Little),
        Date(4, Little, Utc),
        Counted,
        Date(4, Native, Local),
        Date(4, Big, Local),
        Date(4, Little, Local),
        Regex,
        Text16(Big),
        Text16(Little),
        Search,
        Date(4, Middle, Utc),
        Date(4, Middle, Local),
        Integer(4, Middle),
        Integer(8, Native),
        Integer(8, Little),
        Integer(8, Big),
        Date(8, Native, Utc),
        Date(8, Little, Utc),
        Date(8, Big, Utc),
        Date(8, Native, Local),
        Date(8, Little, Local),
        Date(8, Big, Local),
        Float(4, Native),
        Float(4, Big),
        Float(4, Little),
        Float(8, Native),
        Float(8, Big),
        Float(8, Little),
        Date(8, Native, Windows),
        Date(8, Little, Windows),
        Date(8, Big, Windows),
        Guid(Native),
        Offset,
        DosDate(Native),
        DosDate(Little),
        DosDate(Big),
        DosTime(Native),
        DosTime(Little),
        DosTime(Big),
        Octal,
    ];
    kinds.iter().position(|&k| k == kind).unwrap_or(kinds.len())
}

/// How early a pattern is tried. Longer and more exact tests come first.
fn strength(line: &Line) -> u64 {
    let length = match &line.value {
        Value::Bytes(bytes) => bytes.len(),
        _ => 0,
    } as i64;
    let size = match line.kind {
        Kind::Default | Kind::Clear | Kind::Name | Kind::Use | Kind::Indirect => return 0,
        Kind::Text | Kind::Octal => length * 10,
        Kind::Counted => (length + 1) * 10,
        Kind::Text16(_) => length * 10 / 2,
        Kind::Guid(_) => 160,
        Kind::Search | Kind::Regex => {
            let known = match (&line.value, line.kind) {
                (Value::Bytes(bytes), Kind::Regex) => literal(bytes),
                _ => length,
            };
            known.max(1) * (10 / known.max(1)).max(1)
        }
        kind => kind.width().unwrap_or(0) as i64 * 10,
    };
    let mut strength = 20 + size;
    match line.operator {
        b'x' | b'!' => strength = 0,
        b'=' => strength += 10,
        b'<' | b'>' => strength -= 20,
        b'&' | b'^' => strength -= 10,
        _ => {}
    }
    let mut strength = strength.max(1) as u64;
    if let Some((operator, factor)) = line.strength {
        strength = match operator {
            b'+' => strength + factor,
            b'-' => strength.saturating_sub(factor),
            b'*' => strength * factor,
            _ => strength.checked_div(factor).unwrap_or(strength),
        }
        .max(1);
    }
    // A test that says nothing leads to others.
    strength + u64::from(line.message.is_empty())
}

/// How many characters of a regular expression match only themselves. A
/// bracket expression counts as one.
fn literal(pattern: &[u8]) -> i64 {
    let mut count = 0;
    let mut bytes = pattern.iter();
    while let Some(&b) = bytes.next() {
        match b {
            b'\\' => {
                count += 1;
                bytes.next();
            }
            b'?' | b'*' | b'.' | b'+' | b'^' | b'$' => {}
            b'[' => {
                count += 1;
                bytes.find(|&&b| b == b']');
            }
            b'{' => {
                bytes.find(|&&b| b == b'}');
            }
            _ => count += 1,
        }
    }
    count
}
