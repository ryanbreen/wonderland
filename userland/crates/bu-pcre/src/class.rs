use super::{
    folds::FOLDS,
    properties::{NAMES, SETS},
};
use bu_bytes::Charset;
use std::{cell::Cell, sync::Arc};

/// The characters that have a property, as ranges in order.
#[derive(Clone)]
pub struct Property(Arc<[(u32, u32)]>);
impl Property {
    /// By a name that is in lower case and has no space, hyphen, or underscore. A script has
    /// `sc:` or `scx:` in front, and a class of direction `bc:`.
    pub fn named(name: &str) -> Option<Self> {
        let at = NAMES.binary_search_by_key(&name, |entry| entry.0).ok()?;
        let mut bytes = SETS[usize::from(NAMES[at].1)].iter();
        let mut next = || {
            let mut n = 0;
            loop {
                let byte = bytes.next()?;
                n = n << 7 | u32::from(byte & 127);
                if byte < &128 {
                    return Some(n);
                }
            }
        };
        let (mut ranges, mut at) = (vec![], 0);
        while let Some(gap) = next() {
            let start = at + gap;
            at = start + next()?;
            ranges.push((start, at));
        }
        Some(Self(ranges.into()))
    }
    /// Its characters, as the first of each range and the one after its last.
    pub fn ranges(&self) -> &[(u32, u32)] {
        &self.0
    }
    pub fn has(&self, c: char) -> bool {
        let c = c as u32;
        let after = self.0.partition_point(|range| range.0 <= c);
        after > 0 && c < self.0[after - 1].1
    }
}

/// What ends a character cluster, as in Unicode Standard Annex 29.
pub struct Clusters {
    kinds: Vec<(Cluster, Property)>,
    pictures: Property,
}
#[derive(Clone, Copy, PartialEq)]
enum Cluster {
    Return,
    Feed,
    Control,
    Extend,
    Joiner,
    Prepend,
    Spacing,
    Region,
    L,
    V,
    T,
    Lv,
    Lvt,
}
impl Clusters {
    pub fn new() -> Self {
        use Cluster::*;
        let names = [
            (Return, "cr"),
            (Feed, "lf"),
            (Control, "control"),
            (Extend, "extend"),
            (Joiner, "zwj"),
            (Prepend, "prepend"),
            (Spacing, "spacingmark"),
            (Region, "regionalindicator"),
            (L, "l"),
            (V, "v"),
            (T, "t"),
            (Lv, "lv"),
            (Lvt, "lvt"),
        ];
        let set = |name: &str| Property::named(name).expect("a set of the tables");
        Self {
            kinds: names
                .map(|(kind, name)| (kind, set(&format!("gcb:{name}"))))
                .into(),
            pictures: set("extpict"),
        }
    }
    fn kind(&self, c: char) -> Option<Cluster> {
        self.kinds
            .iter()
            .find(|(_, set)| set.has(c))
            .map(|(kind, _)| *kind)
    }
    /// Whether a cluster goes on from a character to the next one. The kinds of the two do not say that of a joiner before a
    /// picture, which needs a PICTURE before the joiner, nor of two regions, before the second of which there are ODD ones.
    fn goes_on(
        &self,
        before: Option<Cluster>,
        (c, after): (char, Option<Cluster>),
        picture: impl FnOnce() -> bool,
        odd: impl FnOnce() -> bool,
    ) -> bool {
        use Cluster::*;
        match (before, after) {
            (Some(Return), Some(Feed)) => true,
            (Some(Return | Feed | Control), _) | (_, Some(Return | Feed | Control)) => false,
            (Some(L), Some(L | V | Lv | Lvt)) => true,
            (Some(Lv | V), Some(V | T)) | (Some(Lvt | T), Some(T)) => true,
            (_, Some(Extend | Joiner | Spacing)) | (Some(Prepend), _) => true,
            (Some(Joiner), _) if self.pictures.has(c) => picture(),
            (Some(Region), Some(Region)) => odd(),
            _ => false,
        }
    }
    /// Whether a cluster ends or starts at a place in a text, as its own start and end do. KNOWN is the run of regions that was
    /// looked at last in this text. The other number says how many characters were looked at, beside the two at the place.
    pub fn part(
        &self,
        text: &[u8],
        pos: usize,
        charset: Charset,
        known: &Cell<(usize, usize)>,
    ) -> (bool, usize) {
        use Cluster::*;
        let before = charset.units(&text[..pos]).next_back();
        let after = charset.units(&text[pos..]).next();
        let character = |unit| super::character(unit, charset);
        let width = before.map_or(1, |unit| unit.width());
        let (Some(b), Some(a)) = (before.and_then(character), after.and_then(character)) else {
            return (true, 0);
        };
        if b.is_ascii() && a.is_ascii() {
            return ((b, a) != ('\r', '\n'), 0);
        }
        // The characters before the last one, each with the place where it starts.
        let mut at = pos - width;
        let mut back = charset.units(&text[..at]).rev().map_while(|unit| {
            at -= unit.width();
            Some((at, character(unit)?))
        });
        let looked = Cell::new(0);
        let look = || looked.set(looked.get() + 1);
        let goes_on = if self.kind(b) == Some(Region) && self.kind(a) == Some(Region) {
            // All regions are as wide as this one, so the start of their run says how many there are.
            let (mut start, end) = known.get();
            if !(start < pos && pos <= end) {
                let first = back.inspect(|_| look()).take_while(|&(at, c)| {
                    self.kind(c) == Some(Region) && !(start < end && at + width == end)
                });
                let first = first.last().map_or(pos - width, |(at, _)| at);
                start = if start < end && first == end { start } else { first };
                known.set((start, pos));
            }
            (pos - start) / width % 2 == 1
        } else {
            let picture = || {
                let last = back.by_ref().inspect(|_| look());
                let mut last = last.skip_while(|&(_, c)| {
                    !self.pictures.has(c) && matches!(self.kind(c), Some(Extend | Joiner))
                });
                last.next().is_some_and(|(_, c)| self.pictures.has(c))
            };
            self.goes_on(self.kind(b), (a, self.kind(a)), picture, || false)
        };
        (!goes_on, looked.get())
    }
    /// The bytes of the cluster at the front of a text.
    pub fn first(&self, text: &[u8], charset: Charset) -> Option<usize> {
        use Cluster::*;
        let mut units = charset.units(text);
        let first = units.next()?;
        let mut size = first.width();
        let start = super::character(first, charset)?;
        let mut kind = self.kind(start);
        // Whether a picture and what extends it came before, and how many regions.
        let mut picture = self.pictures.has(start);
        let mut regions = usize::from(kind == Some(Region));
        for unit in units {
            let Some(c) = super::character(unit, charset) else {
                break;
            };
            let next = self.kind(c);
            if !self.goes_on(kind, (c, next), || picture, || regions % 2 == 1) {
                break;
            }
            picture = self.pictures.has(c) || picture && matches!(next, Some(Extend | Joiner));
            regions += usize::from(next == Some(Region));
            kind = next;
            size += unit.width();
        }
        Some(size)
    }
}

// The classes hold ASCII characters alone, as PCRE2's do unless a pattern asks
// for Unicode properties.
fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
fn space(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ')
}
pub fn vertical(c: char) -> bool {
    matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}
fn horizontal(c: char) -> bool {
    c == '\u{180e}' || c.is_whitespace() && !vertical(c)
}

/// The letters whose case does not matter.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    None,
    /// Those of ASCII, where a byte is a character.
    Ascii,
    /// All, but none of ASCII with one that is not.
    Restricted,
    All,
}

/// The other characters that are C without regard to case, by the simple mappings of Unicode.
pub fn others(c: char) -> impl Iterator<Item = char> {
    let next = |n: u32| {
        let at = FOLDS.binary_search_by_key(&n, |pair| pair.0).ok()?;
        Some(FOLDS[at].1)
    };
    let mut n = c as u32;
    std::iter::from_fn(move || {
        n = next(n).filter(|&n| n != c as u32)?;
        char::from_u32(n)
    })
}

/// The characters that have a case, as pairs with the next in the cycle of their cases.
pub fn cased() -> &'static [(u32, u32)] {
    FOLDS
}

pub fn equal(a: char, b: char, fold: Fold) -> bool {
    a == b || folded_in(b, a, a, fold)
}

// Follow the simple-fold cycle so a range can contain any equivalent,
// even when neither endpoint is the canonical folded character.
fn folded_in(c: char, lo: char, hi: char, fold: Fold) -> bool {
    match fold {
        Fold::None => return false,
        Fold::Ascii => {
            let other = char::from_u32(c as u32 ^ 0x20);
            return c.is_ascii_alphabetic() && other.is_some_and(|c| (lo..=hi).contains(&c));
        }
        Fold::All | Fold::Restricted => {}
    }
    let mut n = c as u32;
    while let Ok(i) = FOLDS.binary_search_by_key(&n, |pair| pair.0) {
        n = FOLDS[i].1;
        if n == c as u32 {
            break;
        }
        let apart = fold == Fold::Restricted && (n < 128) != c.is_ascii();
        if (lo as u32..=hi as u32).contains(&n) && !apart {
            return true;
        }
    }
    false
}

#[derive(Clone)]
pub struct Set {
    pub parts: Vec<Part>,
    pub inverted: bool,
    pub fold: Fold,
    /// A bit for each character of ASCII that is in it.
    ascii: u128,
}
#[derive(Clone)]
pub enum Part {
    Literal(char),
    Range(char, char),
    Kind(char),
    Posix(String, bool),
    Property(Property, bool),
}
impl Set {
    pub fn new(parts: Vec<Part>, inverted: bool, fold: Fold) -> Self {
        let mut set = Self {
            parts,
            inverted,
            fold,
            ascii: 0,
        };
        let bits = (0..128).filter(|&b| set.decide(char::from(b)));
        set.ascii = bits.fold(0, |bits, b| bits | 1 << b);
        set
    }
    #[inline]
    pub fn has_ascii(&self, byte: u8) -> bool {
        // A shift of half of it takes far fewer steps than one of all.
        let half = self.ascii >> (byte & 64);
        half as u64 >> (byte & 63) & 1 != 0
    }
    /// How many characters of ASCII at the start of TEXT are in it, one after another.
    pub fn run(&self, text: &[u8]) -> usize {
        // A bit for each byte. Those that are not ASCII have none.
        let bits = [self.ascii as u64, (self.ascii >> 64) as u64, 0, 0];
        let only = |text: &[u8]| {
            let ends = |&b: &u8| bits[usize::from(b >> 6)] >> (b & 63) & 1 == 0;
            text.iter().position(ends).unwrap_or(text.len())
        };
        // A period stops at one character alone, which whole blocks are compared with.
        let Some(stop) = self.lacks() else {
            return only(text);
        };
        let mut at = 0;
        for block in text.chunks_exact(32) {
            if block.iter().fold(false, |hit, &b| hit | (b == stop) | (b >= 0x80)) {
                break;
            }
            at += block.len();
        }
        at + only(&text[at..])
    }
    /// The one character of ASCII that is not in it. Any other byte, if all are.
    fn lacks(&self) -> Option<u8> {
        match !self.ascii {
            0 => Some(0x80),
            rest if rest.is_power_of_two() => Some(rest.trailing_zeros() as u8),
            _ => None,
        }
    }
    /// The last place in TEXT with a character of ASCII in it, or with one that is not ASCII.
    pub fn last(&self, text: &[u8]) -> Option<usize> {
        let mut end = text.len();
        if self.ascii.is_power_of_two() {
            let one = self.ascii.trailing_zeros() as u8;
            for block in text.rchunks_exact(32) {
                if block.iter().fold(false, |hit, &b| hit | (b == one) | (b >= 0x80)) {
                    break;
                }
                end -= block.len();
            }
        }
        let text = &text[..end];
        text.iter().rposition(|&b| !b.is_ascii() || self.has_ascii(b))
    }
    pub fn matches(&self, c: char) -> bool {
        match u8::try_from(c) {
            Ok(b) if b.is_ascii() => self.has_ascii(b),
            _ => self.decide(c),
        }
    }
    fn decide(&self, c: char) -> bool {
        self.inverted
            != self.parts.iter().any(|part| match *part {
                Part::Literal(a) => equal(a, c, self.fold),
                Part::Range(a, b) => (a..=b).contains(&c) || folded_in(c, a, b, self.fold),
                Part::Kind(k) => {
                    k.is_ascii_uppercase()
                        != match k.to_ascii_lowercase() {
                            'd' => c.is_ascii_digit(),
                            'w' => word(c),
                            's' => space(c),
                            'h' => horizontal(c),
                            'v' => vertical(c),
                            '.' => true,
                            'n' => c != '\n',
                            _ => unreachable!(),
                        }
                }
                Part::Property(ref set, neg) => neg != set.has(c),
                Part::Posix(ref name, neg) => {
                    neg != posix(name, c, self.fold != Fold::None).unwrap()
                }
            })
    }
}
/// The characters outside ASCII that a set has.
pub enum High {
    None,
    All,
    These(Vec<char>),
    Unknown,
}

pub fn high(set: &Set) -> High {
    let mut these = Vec::new();
    for part in &set.parts {
        match *part {
            Part::Literal(c) if c.is_ascii() => {}
            Part::Range(_, c) if c.is_ascii() => {}
            Part::Literal(c) if set.fold == Fold::None => these.push(c),
            Part::Kind('d' | 'w' | 's') | Part::Posix(_, false) => {}
            Part::Kind('.' | 'n' | 'D' | 'W' | 'S') | Part::Posix(_, true) => {
                return if set.inverted { High::None } else { High::All }
            }
            _ => return High::Unknown,
        }
    }
    // Without a regard to case, these two are the only ones that go with ASCII.
    let folded = ['\u{17f}', '\u{212a}'];
    these.extend(folded.iter().filter(|&&c| set.matches(c) != set.inverted));
    match (these.is_empty(), set.inverted) {
        (true, false) => High::None,
        (true, true) => High::All,
        (false, false) => High::These(these),
        (false, true) => High::Unknown,
    }
}

pub fn posix(name: &str, c: char, fold: bool) -> Option<bool> {
    Some(match name {
        "alpha" => c.is_ascii_alphabetic(),
        "alnum" => c.is_ascii_alphanumeric(),
        "ascii" => c.is_ascii(),
        "blank" => matches!(c, '\t' | ' '),
        "cntrl" => c.is_ascii_control(),
        "digit" => c.is_ascii_digit(),
        "graph" => c.is_ascii_graphic(),
        "print" => c.is_ascii_graphic() || c == ' ',
        "lower" => c.is_ascii_lowercase() || fold && c.is_ascii_uppercase(),
        "upper" => c.is_ascii_uppercase() || fold && c.is_ascii_lowercase(),
        "space" => space(c),
        "word" => word(c),
        "punct" => c.is_ascii_punctuation(),
        "xdigit" => c.is_ascii_hexdigit(),
        _ => return None,
    })
}
