//! Strings: rows of 16-bit code units, kept as bytes when all of them fit.
use std::{
    cmp::Ordering,
    hash::{Hash, Hasher},
    ops::Range,
    rc::Rc,
};

/// A string that is not a rope. `W` always holds a unit above 0xFF, so two equal strings
/// have the same form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsStr {
    L(Rc<[u8]>),
    W(Rc<[u16]>),
}
use JsStr::{L, W};

/// The longest string.
pub const MAX_LENGTH: usize = (1 << 29) - 24;

impl JsStr {
    pub fn empty() -> Self {
        L(Rc::from(&[][..]))
    }
    #[inline]
    pub fn len(&self) -> usize {
        match self {
            L(s) => s.len(),
            W(s) => s.len(),
        }
    }
    /// The bytes that the units take.
    #[inline]
    pub fn bytes(&self) -> usize {
        match self {
            L(s) => s.len(),
            W(s) => s.len() * 2,
        }
    }
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The unit at a place that exists.
    #[inline]
    pub fn at(&self, i: usize) -> u16 {
        match self {
            L(s) => s[i].into(),
            W(s) => s[i],
        }
    }
    #[inline]
    pub fn get(&self, i: usize) -> Option<u16> {
        match self {
            L(s) => s.get(i).map(|b| (*b).into()),
            W(s) => s.get(i).copied(),
        }
    }
    pub fn from_units(units: &[u16]) -> Self {
        if units.iter().all(|u| *u < 256) {
            L(units.iter().map(|u| *u as u8).collect())
        } else {
            W(units.into())
        }
    }
    pub fn from_latin1(bytes: &[u8]) -> Self {
        L(bytes.into())
    }
    pub fn slice(&self, range: Range<usize>) -> Self {
        match self {
            L(s) => L(s[range].into()),
            W(s) => Self::from_units(&s[range]),
        }
    }
    pub fn units(&self) -> impl DoubleEndedIterator<Item = u16> + '_ {
        (0..self.len()).map(|i| self.at(i))
    }
    pub fn to_units(&self) -> Vec<u16> {
        match self {
            L(s) => s.iter().map(|b| (*b).into()).collect(),
            W(s) => s.to_vec(),
        }
    }
    /// The code point at a place, and how many units it takes. A surrogate without its other
    /// half stands for itself.
    pub fn code_point(&self, i: usize) -> (u32, usize) {
        let first = self.at(i);
        if first & 0xFC00 == 0xD800 {
            if let Some(second) = self.get(i + 1).filter(|u| u & 0xFC00 == 0xDC00) {
                return (pair(first, second), 2);
            }
        }
        (first.into(), 1)
    }
    pub fn code_points(&self) -> impl Iterator<Item = u32> + '_ {
        let mut i = 0;
        std::iter::from_fn(move || {
            (i < self.len()).then(|| {
                let (c, n) = self.code_point(i);
                i += n;
                c
            })
        })
    }
    /// Text for people, with U+FFFD in place of a single surrogate.
    pub fn to_text(&self) -> String {
        match self {
            L(s) => s.iter().map(|b| char::from(*b)).collect(),
            W(s) => String::from_utf16_lossy(s),
        }
    }
    /// The text, if all of it is ASCII.
    pub fn ascii(&self) -> Option<&str> {
        match self {
            L(s) if s.is_ascii() => std::str::from_utf8(s).ok(),
            _ => None,
        }
    }
    pub fn is(&self, text: &str) -> bool {
        matches!(self, L(s) if **s == *text.as_bytes())
    }
    /// The first place at or after `from` where `needle` is.
    pub fn find(&self, needle: &JsStr, from: usize) -> Option<usize> {
        let last = self.len().checked_sub(needle.len())?;
        if from > last {
            return None;
        }
        match (self, needle) {
            (_, n) if n.is_empty() => Some(from),
            (L(s), L(n)) => find(s, n, from),
            (W(s), W(n)) => find(s, n, from),
            (W(s), L(n)) => {
                let wide: Vec<u16> = n.iter().map(|b| (*b).into()).collect();
                find(s, &wide, from)
            }
            (L(_), W(_)) => None,
        }
    }
    /// The last place at or before `from` where `needle` is.
    pub fn rfind(&self, needle: &JsStr, from: usize) -> Option<usize> {
        let last = self.len().checked_sub(needle.len())?;
        (0..=from.min(last))
            .rev()
            .find(|i| self.matches(needle, *i))
    }
    /// Whether `needle` is at this place.
    pub fn matches(&self, needle: &JsStr, at: usize) -> bool {
        at + needle.len() <= self.len()
            && match (self, needle) {
                (L(s), L(n)) => s[at..at + n.len()] == **n,
                (W(s), W(n)) => s[at..at + n.len()] == **n,
                _ => (0..needle.len()).all(|i| self.at(at + i) == needle.at(i)),
            }
    }
    /// The number that this string is as the name of an element.
    pub fn index(&self) -> Option<u32> {
        let L(s) = self else { return None };
        let digits = s.len();
        if digits == 0 || digits > 10 || s[0] == b'0' && digits > 1 {
            return None;
        }
        let mut n = 0u64;
        for b in s.iter() {
            if !b.is_ascii_digit() {
                return None;
            }
            n = n * 10 + u64::from(b - b'0');
        }
        u32::try_from(n).ok().filter(|n| *n < u32::MAX)
    }
}

fn find<T: PartialEq + Copy>(text: &[T], needle: &[T], from: usize) -> Option<usize> {
    let first = needle[0];
    let last = text.len() - needle.len();
    let mut at = from;
    while at <= last {
        at += text[at..=last].iter().position(|c| *c == first)?;
        if text[at..at + needle.len()] == *needle {
            return Some(at);
        }
        at += 1;
    }
    None
}

pub fn pair(high: u16, low: u16) -> u32 {
    0x10000 + ((u32::from(high) & 0x3FF) << 10 | u32::from(low) & 0x3FF)
}

impl From<&str> for JsStr {
    fn from(s: &str) -> Self {
        if s.is_ascii() {
            L(s.as_bytes().into())
        } else if s.chars().all(|c| u32::from(c) < 256) {
            L(s.chars().map(|c| c as u8).collect())
        } else {
            W(s.encode_utf16().collect())
        }
    }
}
impl From<String> for JsStr {
    fn from(s: String) -> Self {
        s.as_str().into()
    }
}
impl Hash for JsStr {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            L(s) => state.write(s),
            W(s) => s.iter().for_each(|u| state.write_u16(*u)),
        }
    }
}
impl PartialOrd for JsStr {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for JsStr {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (L(a), L(b)) => a.cmp(b),
            (W(a), W(b)) => a.cmp(b),
            _ => self.units().cmp(other.units()),
        }
    }
}

/// A string that grows, in bytes until a unit does not fit.
#[derive(Default)]
pub struct Builder {
    bytes: Vec<u8>,
    units: Option<Vec<u16>>,
}
impl Builder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.units.as_ref().map_or(self.bytes.len(), Vec::len)
    }
    fn wide(&mut self) -> &mut Vec<u16> {
        let bytes = &mut self.bytes;
        self.units
            .get_or_insert_with(|| std::mem::take(bytes).into_iter().map(u16::from).collect())
    }
    #[inline]
    pub fn unit(&mut self, u: u16) {
        match &mut self.units {
            Some(units) => units.push(u),
            None if u < 256 => self.bytes.push(u as u8),
            None => self.wide().push(u),
        }
    }
    pub fn point(&mut self, c: u32) {
        if c < 0x10000 {
            self.unit(c as u16)
        } else {
            let c = c - 0x10000;
            self.unit(0xD800 | (c >> 10) as u16);
            self.unit(0xDC00 | (c & 0x3FF) as u16);
        }
    }
    pub fn text(&mut self, s: &str) {
        if s.is_ascii() {
            self.latin1(s.as_bytes())
        } else {
            s.chars().for_each(|c| self.point(c.into()))
        }
    }
    fn latin1(&mut self, s: &[u8]) {
        match &mut self.units {
            Some(units) => units.extend(s.iter().map(|b| u16::from(*b))),
            None => self.bytes.extend_from_slice(s),
        }
    }
    pub fn push(&mut self, s: &JsStr) {
        self.part(s, 0..s.len())
    }
    pub fn part(&mut self, s: &JsStr, range: Range<usize>) {
        match s {
            L(s) => self.latin1(&s[range]),
            W(s) if self.units.is_some() || s[range.clone()].iter().any(|u| *u > 255) => {
                self.wide().extend_from_slice(&s[range])
            }
            W(s) => self.bytes.extend(s[range].iter().map(|u| *u as u8)),
        }
    }
    pub fn finish(self) -> JsStr {
        match self.units {
            Some(units) => W(units.into()),
            None => L(self.bytes.into()),
        }
    }
}

/// White space and line ends, as `trim` and `Number` know them (sections 12.2 and 12.3).
pub fn is_space(u: u16) -> bool {
    matches!(
        u,
        9..=13 | 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF
    )
}
pub fn trim(s: &JsStr, start: bool, end: bool) -> JsStr {
    let mut from = 0;
    let mut to = s.len();
    while start && from < to && is_space(s.at(from)) {
        from += 1;
    }
    while end && from < to && is_space(s.at(to - 1)) {
        to -= 1;
    }
    if to - from == s.len() {
        s.clone()
    } else {
        s.slice(from..to)
    }
}
