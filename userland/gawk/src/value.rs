//! Scalars and numbers. A string keeps whether it came from input, because
//! comparing a numeric input field differs from comparing a quoted literal.
//! Short strings are stored in place; longer ones share their bytes, so a
//! field of a record or a copy of a variable costs no allocation.
use super::{
    exact::{self, Exact},
    held::{Held, LONG_TEXT},
    table::Table,
};
use bu_num::Context;
use std::{
    borrow::Cow,
    cell::RefCell,
    cmp::Ordering,
    io::Write,
    ops::{Deref, Range},
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed},
};

pub(super) type Array = Rc<RefCell<Table>>;

/// The longest string a value holds in place.
pub(super) const SHORT: usize = 21;

#[derive(Clone, Debug, Default)]
pub(super) enum Value {
    #[default]
    Unset,
    /// What an unset variable gives when it is read.
    Blank,
    /// A field that the record does not have. Lint says nothing of a variable that has it.
    Absent,
    Num(f64),
    Short {
        input: bool,
        len: u8,
        data: [u8; SHORT],
    },
    Long {
        input: bool,
        start: u32,
        len: u32,
        buf: Rc<Held>,
    },
    Whole {
        input: bool,
        buf: Rc<[u8]>,
    },
    // A string of 4 GiB or more fills its buffer.
    Huge {
        input: bool,
        buf: Rc<Held>,
    },
    /// A number that only -M has: a fraction, or a whole number of 54 bits or more.
    Big(Rc<Exact>),
    /// What mkbool gives: 1 or 0, which knows that it stands for a truth.
    Bool(bool),
    /// The text of a pattern like @/x/. As a number it is 0.
    Pattern(Rc<[u8]>),
    Arr(Array),
    // An untyped variable passed to a function. The variable and the
    // parameter share the cell, so what is made of either one is seen
    // through both. Only an array is shared: a value replaces one of them.
    Pending(Rc<RefCell<Shape>>),
}
use Value::*;

/// What became of a variable that was passed without a type.
#[derive(Debug, Default)]
pub(super) enum Shape {
    #[default]
    Open,
    /// It was read or assigned as a scalar, so it is no array.
    Scalar,
    Table(Array),
}

const _: () = assert!(std::mem::size_of::<Value>() == 24);

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Num(if b { 1. } else { 0. })
    }
}

/// A string that is put together from pieces and stays short.
#[derive(Default)]
pub(super) struct Pieces {
    data: [u8; SHORT],
    len: usize,
}
impl Pieces {
    /// Add S, if there is room.
    #[inline(always)]
    pub(super) fn add(&mut self, s: &[u8]) -> bool {
        let end = self.len + s.len();
        let Some(to) = self.data.get_mut(self.len..end) else {
            return false;
        };
        // Copies of a fixed size need no call.
        if let (Some(a), Some(b)) = (s.first_chunk::<8>(), s.last_chunk::<8>()) {
            if s.len() > 16 {
                to.copy_from_slice(s);
            } else if let Some(front) = to.first_chunk_mut() {
                *front = *a;
                if let Some(back) = to.last_chunk_mut() {
                    *back = *b;
                }
            }
        } else if let (Some(a), Some(b)) = (s.first_chunk::<4>(), s.last_chunk::<4>()) {
            if let Some(front) = to.first_chunk_mut() {
                *front = *a;
            }
            if let Some(back) = to.last_chunk_mut() {
                *back = *b;
            }
        } else if let ([a, .., b], [front, .., back]) = (s, &mut *to) {
            (*front, *back) = (*a, *b);
            if s.len() == 3 {
                to[1] = s[1];
            }
        } else if let ([a], [front]) = (s, to) {
            *front = *a;
        }
        self.len = end;
        true
    }
    #[inline(always)]
    pub(super) fn value(self) -> Value {
        Short {
            input: false,
            len: self.len as u8,
            data: self.data,
        }
    }
}

impl Value {
    /// Make this a text of one byte, which it mostly is already.
    #[inline(always)]
    pub(super) fn become_byte(&mut self, byte: u8) {
        if !matches!(self, Short { input: false, len: 1, data: [first, ..] } if *first == byte) {
            *self = Self::text(&[byte]);
        }
    }
    /// Drop this, without a call for what holds no memory.
    #[inline(always)]
    pub(super) fn discard(self) {
        match self {
            Num(_) | Short { .. } => std::mem::forget(self),
            v => drop(v),
        }
    }
    pub(super) fn text(s: &[u8]) -> Self {
        Self::string(s, false)
    }
    /// The text of N.
    #[inline]
    pub(super) fn integer(n: i64) -> Self {
        let mut rest = n.unsigned_abs();
        let len = rest.checked_ilog10().map_or(1, |log| log as usize + 1) + usize::from(n < 0);
        let mut data = [0; SHORT];
        data[0] = b'-';
        for i in (usize::from(n < 0)..len).rev() {
            data[i] = b'0' + (rest % 10) as u8;
            rest /= 10;
        }
        Short {
            input: false,
            len: len as u8,
            data,
        }
    }
    pub(super) fn input(s: &[u8]) -> Self {
        Self::string(s, true)
    }
    #[inline]
    fn string(s: &[u8], input: bool) -> Self {
        if s.len() <= SHORT {
            let mut data = [0; SHORT];
            data[..s.len()].copy_from_slice(s);
            return Short {
                input,
                len: s.len() as u8,
                data,
            };
        }
        if let (true, Ok(len)) = (s.len() >= LONG_TEXT, u32::try_from(s.len())) {
            return Long {
                input,
                start: 0,
                len,
                buf: Rc::new(s.to_vec().into()),
            };
        }
        Whole {
            input,
            buf: s.into(),
        }
    }
    /// All of BUF.
    pub(super) fn shared(buf: &Rc<Held>, input: bool) -> Self {
        if buf.len() <= SHORT {
            return Self::string(buf, input);
        }
        match u32::try_from(buf.len()) {
            Ok(len) => Long {
                input,
                start: 0,
                len,
                buf: buf.clone(),
            },
            Err(_) => Huge {
                input,
                buf: buf.clone(),
            },
        }
    }
    /// Part of BUF.
    #[inline]
    pub(super) fn slice(buf: &Rc<Held>, range: Range<usize>, input: bool) -> Self {
        let size = range.len();
        if size <= SHORT {
            // A copy of fixed size is a few instructions. What follows the
            // string in DATA is never read.
            if let Some(chunk) = buf
                .get(range.start..)
                .and_then(<[u8]>::first_chunk::<SHORT>)
            {
                return Short {
                    input,
                    len: size as u8,
                    data: *chunk,
                };
            }
            return Self::string(&buf[range], input);
        }
        match (u32::try_from(range.start), u32::try_from(size)) {
            (Ok(start), Ok(len)) => Long {
                input,
                start,
                len,
                buf: buf.clone(),
            },
            _ => Self::string(&buf[range], input),
        }
    }
    /// Where a long string is.
    pub(super) fn place(&self) -> Option<(&Held, Range<usize>)> {
        match self {
            Long {
                start, len, buf, ..
            } => Some((buf, *start as usize..*start as usize + *len as usize)),
            Huge { buf, .. } => Some((buf, 0..buf.len())),
            _ => None,
        }
    }
    /// A part of TEXT, which is the text of this value.
    pub(super) fn part(&self, text: &[u8], range: Range<usize>, input: bool) -> Self {
        if range.len() > SHORT {
            match self {
                Long { start, buf, .. } => {
                    let start = *start as usize;
                    return Self::slice(buf, start + range.start..start + range.end, input);
                }
                Huge { buf, .. } => return Self::slice(buf, range, input),
                _ => {}
            }
        }
        Self::string(&text[range], input)
    }
    /// The same as input that is to be kept.
    #[inline]
    pub(super) fn piece(&self, text: &[u8], range: Range<usize>) -> Self {
        // A copy of fixed size is a few instructions. What follows the string is never read.
        let chunk = text.get(range.start..).and_then(<[u8]>::first_chunk);
        match chunk {
            Some(chunk) if range.len() <= SHORT => Short {
                input: true,
                len: range.len() as u8,
                data: *chunk,
            },
            // What kept() would copy.
            _ if range.len() <= 4096 => Self::string(&text[range], true),
            _ => self.part(text, range, true).kept(),
        }
    }
    /// Put a piece in the place of OLD.
    #[inline(always)]
    pub(super) fn put_piece(&self, text: &[u8], range: Range<usize>, old: &mut Self) {
        let size = range.len();
        if let (Short { input, len, data }, true) = (&mut *old, size <= SHORT) {
            // One short text after another needs no value of its own on the way.
            let whole = text.get(..range.end).and_then(<[u8]>::last_chunk);
            if let Some(chunk) = text.get(range.start..).and_then(<[u8]>::first_chunk) {
                *data = *chunk;
            } else if let (Some(whole), Some(to), 1..=16) = (whole, data.first_chunk_mut(), size) {
                // Near the end of the text, the bytes before the string go out of a number.
                *to = (u128::from_le_bytes(*whole) >> (8 * (16 - size))).to_le_bytes();
            } else {
                data[..size].copy_from_slice(&text[range]);
            }
            (*input, *len) = (true, size as u8);
            return;
        }
        *old = self.piece(text, range);
    }
    /// The value to keep in a variable or an array. A copy leaves the buffer
    /// to the next record, and a short piece must not hold on to a much
    /// longer one.
    #[inline]
    pub(super) fn kept(self) -> Self {
        if let Long {
            input, len, buf, ..
        } = &self
        {
            let len = *len as usize;
            if len <= 4096 || buf.capacity() > 2 * len {
                return Self::string(self.bytes().unwrap_or_default(), *input);
            }
        }
        self
    }
    /// The memory outside of the value that its string takes. Values that
    /// share a buffer share its size.
    #[inline]
    pub(super) fn held(&self) -> usize {
        match self {
            Long { buf, .. } | Huge { buf, .. } => buf.capacity() / Rc::strong_count(buf),
            Whole { buf, .. } => buf.len() / Rc::strong_count(buf),
            _ => 0,
        }
    }
    /// The bytes of a string.
    #[inline]
    pub(super) fn bytes(&self) -> Option<&[u8]> {
        match self {
            Short { len, data, .. } => Some(&data[..usize::from(*len)]),
            Long {
                start, len, buf, ..
            } => Some(&buf[*start as usize..][..*len as usize]),
            Whole { buf, .. } => Some(buf),
            Huge { buf, .. } => Some(buf),
            Pattern(buf) => Some(buf),
            _ => None,
        }
    }
    #[inline]
    pub(super) fn is_input(&self) -> bool {
        matches!(
            self,
            Short { input: true, .. }
                | Long { input: true, .. }
                | Whole { input: true, .. }
                | Huge { input: true, .. }
        )
    }
    /// Whether this divides a text as a pattern where a string can be a character or a
    /// blank.
    pub(super) fn is_pattern(&self) -> bool {
        matches!(self, Pattern(s) if !matches!(&**s, b"" | b" "))
    }
    pub(super) fn array(&self) -> Option<Array> {
        match self {
            Arr(a) => Some(a.clone()),
            Pending(cell) => match &*cell.borrow() {
                Shape::Table(a) => Some(a.clone()),
                _ => None,
            },
            _ => None,
        }
    }
    /// Make a variable that has no type yet a scalar, wherever else it was passed.
    pub(super) fn settle(&mut self) {
        match self {
            Unset => *self = Blank,
            Pending(cell) => {
                let mut shape = cell.borrow_mut();
                if matches!(*shape, Shape::Open) {
                    *shape = Shape::Scalar;
                }
            }
            _ => {}
        }
    }
    pub(super) fn is_unset(&self) -> bool {
        match self {
            Unset | Blank | Absent => true,
            Pending(cell) => !matches!(*cell.borrow(), Shape::Table(_)),
            _ => false,
        }
    }
    #[inline]
    pub(super) fn num(&self) -> f64 {
        match self {
            Num(n) => *n,
            Big(n) => n.to_f64(),
            Bool(b) => f64::from(*b),
            Pattern(_) => 0.,
            _ => self.bytes().map_or(0., prefix),
        }
    }
    /// The number this value compares as, unless it compares as a string.
    #[inline]
    pub(super) fn numeric(&self) -> Option<f64> {
        match self {
            Num(n) => Some(*n),
            Unset | Blank | Pending(_) | Pattern(_) => Some(0.),
            Bool(b) => Some(f64::from(*b)),
            // It compares as empty text.
            Absent => None,
            Big(n) => Some(n.to_f64()),
            _ if self.is_input() => looks_numeric(self.bytes()?),
            _ => None,
        }
    }
    #[inline]
    pub(super) fn truth(&self, context: Option<Context>) -> bool {
        match self {
            Num(n) => *n != 0.,
            Big(n) => !n.is_zero(),
            Pattern(s) => !s.is_empty(),
            _ => match (self.numeric(), context) {
                // PREC decides which numbers are too small.
                (Some(_), Some(context)) => !self.exact(context).is_zero(),
                (Some(n), None) => n != 0.,
                (None, _) => self.bytes().is_some_and(|s| !s.is_empty()),
            },
        }
    }
    /// The number of this value under -M.
    pub(super) fn exact(&self, context: Context) -> Cow<'_, Exact> {
        Cow::Owned(match self {
            Big(n) => return Cow::Borrowed(n),
            Num(n) => match whole(*n) {
                Some(i) => i.into(),
                None => Exact::Float((*n).into()),
            },
            Bool(b) => i64::from(*b).into(),
            Pattern(_) => 0.into(),
            _ => match self.bytes() {
                Some(s) => exact::read(s, context),
                None => 0.into(),
            },
        })
    }
    /// The text without regard to CONVFMT: a fraction has all its digits.
    pub(super) fn plain(&self) -> Text<'_> {
        match self {
            Num(n) => number(*n),
            Big(n) => n.plain(),
            Bool(b) => integer((*b).into()),
            _ => Text::Ref(self.bytes().unwrap_or_default()),
        }
    }
    /// The order of two values in a sorted array, for the setting of -M if it is given.
    pub(super) fn cmp_value(&self, b: &Self, context: Option<Context>) -> Ordering {
        if let (Some(x), Some(y)) = (self.numeric(), b.numeric()) {
            match context {
                Some(context) => self.exact(context).order(&b.exact(context)),
                None => number_order(x, y),
            }
        } else {
            self.plain().cmp(&b.plain())
        }
    }
}

/// The order of two numbers in a sorted array, where NaN is the last.
pub(super) fn number_order(x: f64, y: f64) -> Ordering {
    x.partial_cmp(&y)
        .unwrap_or_else(|| x.is_nan().cmp(&y.is_nan()))
}

/// Text borrowed from a value, or written for a number.
pub(super) enum Text<'a> {
    Ref(&'a [u8]),
    Digits([u8; 20], u8),
    Own(Vec<u8>),
}
impl Deref for Text<'_> {
    type Target = [u8];
    #[inline]
    fn deref(&self) -> &[u8] {
        match self {
            Self::Ref(s) => s,
            Self::Digits(s, start) => &s[usize::from(*start)..],
            Self::Own(s) => s,
        }
    }
}
impl Text<'_> {
    pub(super) fn into_value(self) -> Value {
        match self {
            Self::Own(s) => Value::text(&s),
            _ => Value::text(&self),
        }
    }
}

/// Integers below 2^53 are exact, and so is every digit written for them.
pub(super) const EXACT: f64 = (1u64 << 53) as f64;

#[inline]
pub(super) fn integer(n: i64) -> Text<'static> {
    let mut data = [0; 20];
    let mut i = data.len();
    let mut rest = n.unsigned_abs();
    loop {
        i -= 1;
        data[i] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    if n < 0 {
        i -= 1;
        data[i] = b'-';
    }
    Text::Digits(data, i as u8)
}

/// A whole number that an i64 and a double both hold exactly.
#[inline]
pub(super) fn whole(n: f64) -> Option<i64> {
    let i = n as i64;
    (i as f64 == n && n.abs() < EXACT).then_some(i)
}

pub(super) fn number(n: f64) -> Text<'static> {
    if let Some(i) = whole(n) {
        return integer(i);
    }
    Text::Own(if n.is_nan() {
        if n.is_sign_negative() {
            b"-nan"
        } else {
            b"+nan"
        }
        .to_vec()
    } else if n.is_infinite() {
        format!("{n:+}").into_bytes()
    } else if n.abs() >= EXACT {
        // Shortest round-trip decimal can change the low integer digits.
        format!("{n:.0}").into_bytes()
    } else {
        n.to_string().into_bytes()
    })
}

/// Append %e, %f, or %g of a finite number to OUT.
#[inline]
pub(super) fn float(out: &mut Vec<u8>, n: f64, kind: u8, precision: usize) {
    let start = out.len();
    let _ = match kind {
        b'f' => write!(out, "{n:.precision$}"),
        b'e' => write!(out, "{n:.precision$e}"),
        _ => write!(out, "{n:.*e}", precision.max(1) - 1),
    };
    if kind != b'f' {
        layout(out, start, kind, precision, false);
    }
}

/// Turn the d.ddde+x at START into what %e or %g gives. ALTERNATE is the
/// flag #, which keeps the point and the zeros.
pub(super) fn layout(out: &mut Vec<u8>, start: usize, kind: u8, precision: usize, alternate: bool) {
    let Some(e) = out[start..].iter().rposition(|&b| b == b'e') else {
        return;
    };
    let e = start + e;
    let mut exponent = 0i32;
    for &b in &out[e + 1..] {
        if b != b'-' {
            exponent = exponent * 10 + i32::from(b - b'0');
        }
    }
    if out.get(e + 1) == Some(&b'-') {
        exponent = -exponent;
    }
    out.truncate(e);
    let precision = precision.max(1) as i32;
    if kind == b'g' {
        let digits = start + usize::from(out[start] == b'-');
        if (-4..precision).contains(&exponent) {
            // Move the point of d.ddd to its place.
            if out.len() > digits + 1 {
                out.remove(digits + 1);
            }
            if exponent < 0 {
                let zeros = [b"0.", &b"000"[..(-exponent - 1) as usize]].concat();
                out.splice(digits..digits, zeros);
            } else {
                let point = digits + exponent as usize + 1;
                if point < out.len() {
                    out.insert(point, b'.');
                }
            }
        }
        if !alternate && out[digits..].contains(&b'.') {
            while out.last() == Some(&b'0') {
                out.pop();
            }
            if out.last() == Some(&b'.') {
                out.pop();
            }
        }
    }
    if alternate && !out[start..].contains(&b'.') {
        out.push(b'.');
    }
    if kind == b'g' && (-4..precision).contains(&exponent) {
        return;
    }
    let _ = write!(out, "e{exponent:+03}");
}

fn signed_special(s: &[u8]) -> Option<f64> {
    let [sign @ (b'+' | b'-'), name @ ..] = s else {
        return None;
    };
    let n = if name.eq_ignore_ascii_case(b"inf") {
        f64::INFINITY
    } else if name.eq_ignore_ascii_case(b"nan") {
        f64::NAN
    } else {
        return None;
    };
    Some(if *sign == b'-' { -n } else { n })
}

const TENS: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

/// Which numbers a string can spell.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Numbers {
    Decimal,
    /// Octal and hexadecimal ones too, with --non-decimal-data.
    NonDecimal,
    /// Those of strtod, with --posix.
    Posix,
}
/// The choice for every string there is.
static NUMBERS: AtomicU8 = AtomicU8::new(Numbers::Decimal as u8);
/// Whether they are read for -M, which changes the ones that an option allows.
static EXACT_DATA: AtomicBool = AtomicBool::new(false);

pub(super) fn read_numbers_as(numbers: Numbers, exact: bool) {
    NUMBERS.store(numbers as u8, Relaxed);
    EXACT_DATA.store(exact, Relaxed);
}
pub(super) fn is_exact() -> bool {
    EXACT_DATA.load(Relaxed)
}
pub(super) fn is_posix() -> bool {
    NUMBERS.load(Relaxed) == Numbers::Posix as u8
}

/// The decimal point in the text that a program reads and writes. It is that
/// of the locale only with an option.
static POINT: AtomicU8 = AtomicU8::new(b'.');

pub(super) fn point() -> u8 {
    POINT.load(Relaxed)
}
pub(super) fn set_point(point: u8) {
    POINT.store(point, Relaxed);
}
/// Give the numbers in TEXT, which have a point, that of the locale.
pub(super) fn localize(text: &mut [u8]) {
    let point = point();
    if point != b'.' {
        text.iter_mut()
            .filter(|b| **b == b'.')
            .for_each(|b| *b = point);
    }
}

/// The hexadecimal number, infinity, or NaN that strtod finds at the start of
/// S, and its length.
pub(crate) fn strtod_only(s: &[u8], mark: u8) -> Option<(f64, usize)> {
    let sign = usize::from(matches!(s.first(), Some(b'+' | b'-')));
    let signed = |n: f64| if s[0] == b'-' { -n } else { n };
    let rest = &s[sign..];
    let starts = |word: &[u8]| {
        rest.get(..word.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(word))
    };
    if starts(b"inf") {
        let len = if starts(b"infinity") { 8 } else { 3 };
        return Some((signed(f64::INFINITY), sign + len));
    }
    if starts(b"nan") {
        let word = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
        let tail = rest[3..].strip_prefix(b"(").and_then(|tail| {
            let n = tail.iter().take_while(|b| word(b)).count();
            (tail.get(n) == Some(&b')')).then_some(n + 2)
        });
        return Some((signed(f64::NAN), sign + 3 + tail.unwrap_or(0)));
    }
    // With -M, --posix takes a hexadecimal number for text.
    if !starts(b"0x") || is_posix() && EXACT_DATA.load(Relaxed) {
        return None;
    }
    let digit = |i: usize| rest.get(i).and_then(|&b| char::from(b).to_digit(16));
    // The first digits, the power of two they are to be multiplied by, and
    // whether a digit after them is not zero.
    let (mut n, mut power, mut more) = (0u64, 0i64, false);
    let (mut i, mut digits) = (2, 0);
    let mut point = false;
    loop {
        if let Some(d) = digit(i) {
            if n >> 60 == 0 {
                n = n << 4 | u64::from(d);
            } else {
                more |= d != 0;
                power += 4;
            }
            digits += 1;
            power -= 4 * i64::from(point);
        } else if !point && rest.get(i) == Some(&mark) {
            point = true;
        } else {
            break;
        }
        i += 1;
    }
    if digits == 0 {
        return None;
    }
    if matches!(rest.get(i), Some(b'p' | b'P')) {
        let down = rest.get(i + 1) == Some(&b'-');
        let from = i + 1 + usize::from(matches!(rest.get(i + 1), Some(b'+' | b'-')));
        let len = rest[from.min(rest.len())..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if len > 0 {
            i = from + len;
            let n = rest[from..i].iter().fold(0i64, |n, d| {
                n.saturating_mul(10).saturating_add(i64::from(d - b'0'))
            });
            power = power.saturating_add(if down { -n } else { n });
        }
    }
    Some((signed(scaled(n | u64::from(more), power)), sign + i))
}

/// N times two to POWER, rounded once, half to even. The last bit of a number of
/// more than 60 bits may stand for smaller ones.
fn scaled(n: u64, power: i64) -> f64 {
    let bits = i64::from(u64::BITS - n.leading_zeros());
    // Where the highest bit ends up.
    let top = power.saturating_add(bits - 1);
    if n == 0 || top < -1075 {
        return 0.;
    }
    if top > 1023 {
        return f64::INFINITY;
    }
    // A double has 53 bits, and fewer below 2^-1022.
    let drop = (bits - 53).max(-1074 - power).max(0);
    let whole = 1u128 << drop;
    let (kept, rest) = (u128::from(n) / whole, u128::from(n) % whole);
    let up = 2 * rest > whole || 2 * rest == whole && kept & 1 == 1;
    let (n, power) = ((kept + u128::from(up)) as f64, (power + drop) as i32);
    // powi divides by a power of two for a negative one, which 2^1074 is too
    // large for. Each step is exact.
    if power < -1000 {
        n * 2f64.powi(power + 100) * 2f64.powi(-100)
    } else {
        n * 2f64.powi(power)
    }
}

/// The number at the start of S and its length, when it is one that the
/// language reads only by an option.
pub(super) fn non_decimal(s: &[u8]) -> Option<(f64, usize)> {
    non_decimal_with(s, point())
}
fn non_decimal_with(s: &[u8], point: u8) -> Option<(f64, usize)> {
    match NUMBERS.load(Relaxed) {
        n if n == Numbers::Decimal as u8 => return None,
        n if n == Numbers::Posix as u8 => return strtod_only(s, point),
        _ => {}
    }
    let exact = EXACT_DATA.load(Relaxed);
    let sign = usize::from(matches!(s.first(), Some(b'+' | b'-')));
    let (base, from) = match &s[sign..] {
        // Without -M, one with a sign can have a fraction.
        [b'0', b'x' | b'X', ..] if sign == 1 && !exact => return strtod_only(s, point),
        [b'0', b'x' | b'X', d, ..] if d.is_ascii_hexdigit() => (16, sign + 2),
        // With -M, the prefix alone is zero.
        [b'0', b'x' | b'X', ..] if exact => (16, sign + 2),
        // With a sign, a number that begins with 0 is decimal, but not with -M.
        [b'0', b'0'..=b'7', ..] if sign == 0 || exact => (8, sign + 1),
        _ => return None,
    };
    let (mut n, mut i) = (0., from);
    while let Some(d) = s.get(i).and_then(|&b| char::from(b).to_digit(base)) {
        n = n * f64::from(base) + f64::from(d);
        i += 1;
    }
    let is_decimal = |&b: &u8| matches!(b, b'8' | b'9' | b'e' | b'E') || b == point;
    if base == 8 && s.get(i).is_some_and(is_decimal) {
        return None;
    }
    Some((if s[0] == b'-' { -n } else { n }, i))
}

/// Whether S, which has a sign, is a hexadecimal number that no option allows. The original
/// makes it a zero without the sign.
#[cold]
fn is_plain_hexadecimal(s: &[u8]) -> bool {
    matches!(s, [_, b'0', b'x' | b'X', ..]) && NUMBERS.load(Relaxed) == Numbers::Decimal as u8
}

/// The same for a number like most: few digits, perhaps with a sign and a point.
#[inline]
fn short_decimal(s: &[u8], point: u8) -> Option<(f64, usize)> {
    let (negative, sign) = match s.first() {
        Some(b'-') => (true, 1),
        Some(b'+') => (false, 1),
        _ => (false, 0),
    };
    let digits = &s[sign..];
    // Fewer than 19 bytes hold no number that is too large for 64 bits.
    if digits.len() > 18 || NUMBERS.load(Relaxed) != Numbers::Decimal as u8 {
        return None;
    }
    let (mut n, mut end, mut whole) = (0u64, digits.len(), None);
    for (i, &b) in digits.iter().enumerate() {
        let d = b.wrapping_sub(b'0');
        if d < 10 {
            n = n.wrapping_mul(10).wrapping_add(d.into());
        } else if b == point && whole.is_none() {
            whole = Some(i);
        } else if matches!(b, b'e' | b'E' | b'x' | b'X') {
            return None;
        } else {
            end = i;
            break;
        }
    }
    let places = whole.map_or(0, |i| end - i - 1);
    if end <= usize::from(whole.is_some()) || n > 1 << 53 {
        return None;
    }
    // Both are exact, so the quotient is rounded once.
    let n = n as f64 / TENS[places];
    Some((if negative { -n } else { n }, sign + end))
}

/// The number at the start of S and its length, zero when no digit begins
/// it. No blanks are skipped.
fn decimal(s: &[u8], point: u8) -> (f64, usize) {
    if let Some(found) = short_decimal(s, point).or_else(|| non_decimal_with(s, point)) {
        return found;
    }
    let negative = s.first() == Some(&b'-') && !is_plain_hexadecimal(s);
    let mut i = usize::from(matches!(s.first(), Some(b'+' | b'-')));
    let (mut mantissa, mut digits, mut places) = (0u64, 0usize, 0i32);
    let mut significant = 0usize;
    let mut eat = |i: &mut usize| {
        let from = *i;
        while let Some(d) = s.get(*i).map(|b| b.wrapping_sub(b'0')).filter(|&d| d < 10) {
            if significant < 19 {
                mantissa = mantissa * 10 + u64::from(d);
            }
            significant += usize::from(significant > 0 || d != 0);
            *i += 1;
        }
        *i - from
    };
    digits += eat(&mut i);
    if s.get(i) == Some(&point) {
        i += 1;
        let n = eat(&mut i);
        digits += n;
        places = i32::try_from(n).unwrap_or(i32::MAX);
    }
    if digits == 0 {
        return (0., 0);
    }
    let mut exponent = 0i32;
    if matches!(s.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        let down = s.get(j) == Some(&b'-');
        j += usize::from(matches!(s.get(j), Some(b'+' | b'-')));
        if s.get(j).is_some_and(u8::is_ascii_digit) {
            while let Some(d) = s.get(j).filter(|b| b.is_ascii_digit()) {
                exponent = exponent
                    .saturating_mul(10)
                    .saturating_add(i32::from(d - b'0'));
                j += 1;
            }
            i = j;
            if down {
                exponent = -exponent;
            }
        }
    }
    // Both the digits and the power of ten are exact, so one operation
    // rounds correctly. Everything else takes the general conversion.
    let scale = exponent.saturating_sub(places);
    if significant <= 19 && mantissa <= 1 << 53 && scale.unsigned_abs() <= 22 {
        let m = mantissa as f64;
        let ten = TENS[scale.unsigned_abs() as usize];
        let n = if scale < 0 { m / ten } else { m * ten };
        return (if negative { -n } else { n }, i);
    }
    let text = String::from_utf8_lossy(&s[..i]);
    let n = if point == b'.' {
        text.parse()
    } else {
        text.replace(char::from(point), ".").parse()
    };
    (n.unwrap_or(0.), i)
}

/// The number at the start of S, or 0.
pub(super) fn prefix(s: &[u8]) -> f64 {
    let s = s.trim_ascii_start();
    let (n, len) = decimal(s, point());
    if len == 0 && matches!(s.first(), Some(b'+' | b'-')) {
        return signed_special(s.trim_ascii_end()).unwrap_or(0.);
    }
    n
}

/// The number S spells, when it spells one and nothing else.
pub(super) fn looks_numeric(s: &[u8]) -> Option<f64> {
    let first = *s.first()?;
    if first > b'9' && !is_posix() {
        return None;
    }
    let s = if first <= b' ' || *s.last()? <= b' ' {
        s.trim_ascii()
    } else {
        s
    };
    let (n, len) = decimal(s, point());
    if len == 0 {
        return signed_special(s);
    }
    (len == s.len()).then_some(n)
}

#[test]
fn numbers_read_and_write_as_the_library_does() {
    for s in [
        "0",
        "1",
        "-1",
        "12.50",
        ".5",
        "5.",
        "1e3",
        "1e-3",
        "1.5e+10",
        "123456789012345678",
        "1234567890123456789012",
        "0.1",
        "0.000001234",
        "1e22",
        "1e23",
        "9007199254740993",
        "1e308",
        "1e400",
        "-0",
        "00012",
        "4.35",
        "2.675",
        "1e-400",
        "0.30000000000000004",
    ] {
        let expected: f64 = s.parse().unwrap();
        assert_eq!(looks_numeric(s.as_bytes()), Some(expected), "{s}");
        assert_eq!(prefix(format!(" {s}x").as_bytes()), expected, "{s}");
    }
    for s in [
        "", " ", ".", "+", "-", "e5", "1x", "x1", "1 2", "+x", "inf", "nan", "1e", "0x1",
    ] {
        assert_eq!(looks_numeric(s.as_bytes()), None, "{s}");
    }
    assert_eq!(looks_numeric(b" +5 \n"), Some(5.));
    assert_eq!(prefix(b"1e+x"), 1.);
    assert_eq!(looks_numeric(b"-inf"), Some(f64::NEG_INFINITY));
    let text = |n: f64| String::from_utf8(number(n).to_vec()).unwrap();
    assert_eq!(text(-0.), "0");
    assert_eq!(text(-9007199254740991.), "-9007199254740991");
    assert_eq!(text(1e18), "1000000000000000000");
}

#[test]
fn floats_match_the_general_formatter() {
    for n in [
        0.0,
        1.0,
        1.5,
        0.1,
        1.0 / 3.0,
        123456.0,
        1234567.0,
        999999.5,
        0.0001,
        0.00001234,
        1e100,
        1e-100,
        99999.95,
        1e6,
        0.5,
        2.5,
        12345.678,
    ] {
        for kind in ['e', 'f', 'g'] {
            for precision in [0, 1, 2, 6, 10, 17] {
                let expected =
                    bu_fmt::number(&format!("%.{precision}{kind}"), &n.to_string()).unwrap();
                let mut out = b"x".to_vec();
                float(&mut out, n, kind as u8, precision);
                assert_eq!(String::from_utf8(out).unwrap(), format!("x{expected}"));
            }
        }
    }
}
