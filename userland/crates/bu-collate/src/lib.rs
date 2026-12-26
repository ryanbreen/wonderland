//! Key comparisons for join, ls, and sort. Equal keys stay equal so callers can
//! choose stable sorting, a secondary key, or a final whole-line comparison.
#![forbid(unsafe_code)]
use std::cmp::Ordering;

mod general;
mod own;
mod raw;
mod weights;
pub use general::general_rank;
pub use bu_bytes::find_byte as find;
pub use raw::{bytes, word};
pub use weights::{Collation, Weights, PRIMARY_ROOM};

/// Entries that start with a dot come first, the shortest names before all.
fn priority(mut name: impl Iterator<Item = u8>) -> u8 {
    match (name.next(), name.next(), name.next()) {
        (None, ..) => 0,
        (Some(b'.'), None, _) => 1,
        (Some(b'.'), Some(b'.'), None) => 2,
        (Some(b'.'), ..) => 3,
        _ => 4,
    }
}

/// The length of a name without the longest chain of extensions that leaves
/// something of it, and the length of all of it.
fn stem(name: impl Iterator<Item = u8>) -> (usize, usize) {
    let mut len = 0;
    let mut chain = None;
    let mut last = 0;
    for b in name {
        let fits = match b {
            b'.' => {
                // Two dots in a row, or one at the front, end no extension.
                if last == b'.' || chain.is_none() {
                    chain = (len != 0).then_some(len);
                }
                true
            }
            b'0'..=b'9' => last != b'.',
            _ => b.is_ascii_alphabetic() || b == b'~',
        };
        if !fits {
            chain = None;
        }
        last = b;
        len += 1;
    }
    (chain.filter(|_| last != b'.').unwrap_or(len), len)
}

/// Where a byte comes in a version. A digit marks the end of the text before
/// a number, just like the end of the name.
const PLACES: [u8; 256] = {
    let mut places = [0; 256];
    let mut next = 1;
    let mut pass = 0;
    while pass < 3 {
        let mut b = 0;
        while b < 256 {
            let c = b as u8;
            let turn = match c {
                b'~' => 3,
                b'0'..=b'9' => 0,
                _ if c.is_ascii_alphabetic() => 1,
                _ => 2,
            };
            if turn == pass {
                places[b] = next;
                next += (pass != 0) as u8;
            }
            b += 1;
        }
        next += (pass == 0) as u8;
        pass += 1;
    }
    places
};
const NUMBER: u8 = PLACES[b'0' as usize];

fn runs(a: impl Iterator<Item = u8>, b: impl Iterator<Item = u8>) -> Ordering {
    let digit = |b: Option<&u8>| b.is_none_or(u8::is_ascii_digit);
    let (mut a, mut b) = (a.peekable(), b.peekable());
    loop {
        if digit(a.peek()) && digit(b.peek()) {
            while a.next_if_eq(&b'0').is_some() {}
            while b.next_if_eq(&b'0').is_some() {}
            let mut order = Ordering::Equal;
            loop {
                let x = a.next_if(u8::is_ascii_digit);
                let y = b.next_if(u8::is_ascii_digit);
                match (x, y) {
                    (Some(x), Some(y)) => order = order.then(x.cmp(&y)),
                    (None, None) => break,
                    // The longer number is the larger one.
                    _ => return x.cmp(&y),
                }
            }
            if !order.is_eq() {
                return order;
            }
            if a.peek().is_none() && b.peek().is_none() {
                return Ordering::Equal;
            }
        } else {
            let place = |b: Option<u8>| b.map_or(NUMBER, |b| PLACES[usize::from(b)]);
            let order = place(a.peek().copied()).cmp(&place(b.peek().copied()));
            if !order.is_eq() {
                return order;
            }
            a.next();
            b.next();
        }
    }
}

/// Version ordering including dot entries, tilde, and compound extensions.
pub fn version(
    a: impl Iterator<Item = u8> + Clone,
    b: impl Iterator<Item = u8> + Clone,
) -> Ordering {
    priority(a.clone()).cmp(&priority(b.clone())).then_with(|| {
        let ((x, whole_a), (y, whole_b)) = (stem(a.clone()), stem(b.clone()));
        let order = runs(a.clone().take(x), b.clone().take(y));
        if order.is_eq() && (x != whole_a || y != whole_b) {
            runs(a, b)
        } else {
            order
        }
    })
}

/// The most that `version_key` can add for a name of this length.
pub fn version_key_room(len: usize) -> usize {
    len.saturating_mul(3).saturating_add(8)
}

/// Append bytes whose order is the version order of names without their
/// extensions. Names with equal keys still need `version`, unless this
/// returns true for both of them.
pub fn version_key(name: impl Iterator<Item = u8> + Clone, key: &mut Vec<u8>) -> bool {
    let (stem, whole) = stem(name.clone());
    key.push(priority(name.clone()));
    let mut rest = name.take(stem).peekable();
    while let Some(b) = rest.next() {
        key.push(PLACES[usize::from(b)]);
        if !b.is_ascii_digit() {
            continue;
        }
        let at = key.len();
        key.push(0);
        let mut digit = Some(b);
        while let Some(b) = digit {
            if b != b'0' || key.len() - at > 1 {
                key.push(b);
            }
            digit = rest.next_if(u8::is_ascii_digit);
        }
        let digits = key.len() - at - 1;
        key[at] = digits.min(255) as u8;
        if digits >= 255 {
            let long = (digits as u64).to_be_bytes();
            key.extend_from_slice(&long);
            key[at + 1..].rotate_right(long.len());
        }
        if digits == 0 && rest.peek().is_none() {
            // The end reads as a number, and as no digits.
            key.push(NUMBER);
            return stem == whole;
        }
    }
    key.extend_from_slice(&[NUMBER, 0, NUMBER]);
    stem == whole
}

fn unblank(s: &[u8]) -> &[u8] {
    &s[s.iter().take_while(|b| matches!(b, b' ' | b'\t')).count()..]
}

/// How the numbers of a locale are written, by its LC_NUMERIC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marks {
    pub point: u8,
    /// What can stand between the digits before the point.
    pub separator: Option<u8>,
}
impl Default for Marks {
    /// Those of the C locale.
    fn default() -> Self {
        Self {
            point: b'.',
            separator: None,
        }
    }
}

/// Calendar month, with unrecognized prefixes before January.
pub fn month(s: &[u8]) -> Option<u8> {
    let prefix = unblank(s).get(..3)?;
    [
        b"jan", b"feb", b"mar", b"apr", b"may", b"jun", b"jul", b"aug", b"sep", b"oct", b"nov",
        b"dec",
    ]
    .iter()
    .position(|m| prefix.eq_ignore_ascii_case(*m))
    .map(|i| i as u8 + 1)
}

/// A decimal number without the zeros that say nothing.
pub struct Decimal<'a> {
    /// -1, 0, or 1.
    pub sign: i8,
    whole: &'a [u8],
    fraction: &'a [u8],
    /// What follows it.
    rest: &'a [u8],
    /// What stands between some of the whole digits.
    separator: Option<u8>,
}
impl<'a> Decimal<'a> {
    /// Read the number at the front, after blanks that the caller removed.
    pub fn new(s: &'a [u8], marks: Marks) -> Self {
        fn digits(s: &[u8]) -> (&[u8], &[u8]) {
            s.split_at(s.iter().take_while(|b| b.is_ascii_digit()).count())
        }
        let text = s.strip_prefix(b"-").unwrap_or(s);
        let (mut whole, mut rest) = digits(text);
        let next = rest.first().copied();
        let separator = marks.separator.filter(|&b| next == Some(b));
        if let Some(separator) = separator {
            let is_mark = |b: &u8| *b == separator;
            let count = |s: &[u8]| {
                let digits = s.iter().take_while(|b| is_mark(b) || b.is_ascii_digit());
                digits.count()
            };
            (whole, rest) = text.split_at(count(text));
            let zeros = whole.iter().take_while(|b| is_mark(b) || **b == b'0');
            whole = &whole[zeros.count()..];
        }
        let point = |s: &'a [u8]| match s.split_first() {
            Some((&b, rest)) if b == marks.point => digits(rest),
            _ => (&[][..], s),
        };
        let (fraction, mut rest) = point(rest);
        if separator.is_some() {
            // A unit stands after a number without two marks together.
            rest = point(&text[grouped(text, separator)..]).1;
        }
        let whole = &whole[whole.iter().take_while(|&&b| b == b'0').count()..];
        let used = fraction.iter().rposition(|&b| b != b'0');
        let fraction = &fraction[..used.map_or(0, |i| i + 1)];
        let sign = if whole.is_empty() && fraction.is_empty() {
            0
        } else if s.starts_with(b"-") {
            -1
        } else {
            1
        };
        Self {
            sign,
            whole,
            fraction,
            rest,
            separator,
        }
    }
    /// The digits before the point.
    fn whole(&self) -> impl Iterator<Item = &u8> {
        self.whole.iter().filter(|b| b.is_ascii_digit())
    }
    fn length(&self) -> usize {
        match self.separator {
            None => self.whole.len(),
            Some(_) => self.whole().count(),
        }
    }
    /// The size in thousandths, or `most` for a number with more digits
    /// before the point than `digits`, and whether that is all of it.
    pub fn thousandths(&self, digits: usize, most: u64) -> (u64, bool) {
        if self.length() > digits {
            return (most, false);
        }
        let add = |n, &b: &u8| n * 10 + u64::from(b - b'0');
        let whole = match self.separator {
            None => self.whole.iter().fold(0, add),
            Some(_) => self.whole().fold(0, add),
        };
        let size = (0..3).fold(whole, |n, i| add(n, self.fraction.get(i).unwrap_or(&b'0')));
        (size, self.fraction.len() <= 3)
    }
    /// Compare the sizes, without the signs.
    pub fn magnitude(&self, other: &Self) -> Ordering {
        if self.separator.is_some() || other.separator.is_some() {
            let order = self.length().cmp(&other.length());
            return order
                .then_with(|| self.whole().cmp(other.whole()))
                .then_with(|| self.fraction.cmp(other.fraction));
        }
        (self.whole.len(), self.whole, self.fraction).cmp(&(
            other.whole.len(),
            other.whole,
            other.fraction,
        ))
    }
}

/// The length of the digits at the front, with single separators between them.
pub fn grouped(s: &[u8], separator: Option<u8>) -> usize {
    let mut end = 0;
    while let Some(digit) = s[end..].iter().position(|b| !b.is_ascii_digit()) {
        end += digit;
        let is_between = digit != 0 && separator == s.get(end).copied();
        if !is_between || !s.get(end + 1).is_some_and(u8::is_ascii_digit) {
            return end;
        }
        end += 1;
    }
    s.len()
}

fn human(s: &[u8], fold: bool, marks: Marks) -> (Decimal<'_>, u8) {
    let number = Decimal::new(unblank(s), marks);
    let unit = number.rest.first().copied();
    let unit = unit.map(|b| if fold { b.to_ascii_uppercase() } else { b });
    let power = match unit {
        Some(b'k' | b'K') => 1,
        Some(b'M') => 2,
        Some(b'G') => 3,
        Some(b'T') => 4,
        Some(b'P') => 5,
        Some(b'E') => 6,
        Some(b'Z') => 7,
        Some(b'Y') => 8,
        Some(b'R') => 9,
        Some(b'Q') => 10,
        _ => 0,
    };
    (number, power)
}

/// Compare signs, then unit ranks, then exact decimal magnitudes. No
/// conversion between units is implied, even for values above 1024. Folding
/// takes units in lower case.
pub fn human_numeric(a: &[u8], b: &[u8], fold: bool, marks: Marks) -> Ordering {
    let ((a, high), (b, low)) = (human(a, fold, marks), human(b, fold, marks));
    if a.sign != b.sign || a.sign == 0 {
        return a.sign.cmp(&b.sign);
    }
    let order = high.cmp(&low).then_with(|| a.magnitude(&b));
    if a.sign < 0 {
        order.reverse()
    } else {
        order
    }
}

/// A number that puts no two sizes in the wrong order, and whether it says
/// all that `human_numeric` compares.
pub fn human_rank(s: &[u8], fold: bool, marks: Marks) -> (u64, bool) {
    const UNIT: u64 = 1_000_000_000_000_000;
    const ZERO: u64 = 11 * UNIT;
    let (number, power) = human(s, fold, marks);
    let (size, whole) = number.thousandths(12, UNIT - 1);
    let size = u64::from(power) * UNIT + size;
    match number.sign {
        0 => (ZERO, true),
        1 => (ZERO + size, whole),
        _ => (ZERO - size, whole),
    }
}

#[test]
fn version_keys_and_ranks_agree_with_the_comparisons() {
    let mut state = 7u64;
    let mut next = |below: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) as usize % below
    };
    let long = "7".repeat(300);
    let parts = [
        "0",
        "0",
        "1",
        "9",
        "05",
        "10",
        ".",
        ".",
        "a",
        "Z",
        "~",
        "-",
        "\u{e9}",
        " ",
        "k",
        "M",
        "Q",
        "1000",
        "999999999999",
        "1234567890123",
        "0.0001",
        ".5",
        "inf",
        "nan",
        "e2",
        "0x1p",
        &long,
    ];
    let mut words = vec![String::new(), ".".into(), "..".into()];
    for _ in 0..400 {
        words.push((0..next(6)).map(|_| parts[next(parts.len())]).collect());
    }
    for a in &words {
        for b in &words {
            let (a, b) = (a.as_bytes(), b.as_bytes());
            let order = version(a.iter().copied(), b.iter().copied());
            let (mut x, mut y) = (Vec::new(), Vec::new());
            let whole = version_key(a.iter().copied(), &mut x);
            let both = version_key(b.iter().copied(), &mut y) && whole;
            assert!(x.len() <= version_key_room(a.len()));
            if x != y || both {
                assert_eq!(x.cmp(&y), order, "{a:?} {b:?}");
            }
            let spaced = Marks {
                point: b'.',
                separator: Some(b' '),
            };
            for marks in [Marks::default(), spaced] {
                let order = human_numeric(a, b, false, marks);
                let rank = |s| human_rank(s, false, marks);
                let ((x, whole), (y, all)) = (rank(a), rank(b));
                if x != y || whole && all {
                    assert_eq!(x.cmp(&y), order, "{a:?} {b:?}");
                }
            }
        }
    }
}
