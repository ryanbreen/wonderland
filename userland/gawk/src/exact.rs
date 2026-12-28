//! The numbers of -M: whole ones with all their digits, and binary fractions of as many bits
//! as PREC asks for. A small whole number is kept as a double like any other, and so is a
//! fraction of 53 bits.
use super::{
    code::Math,
    value::{integer, layout, non_decimal, number, point, whole, Text, Value, EXACT},
    Res,
};
use bu_num::{Context, Float, Natural, Round};
use std::{borrow::Cow, cmp::Ordering, rc::Rc};

/// The bits of the largest whole number. A longer result is infinite.
const LONGEST: usize = 1 << 30;
/// The most bits that PREC can ask for.
pub(super) const MOST: f64 = 10_000_000.;

#[derive(Clone, Debug)]
pub(super) enum Exact {
    /// Zero is not negative.
    Whole {
        negative: bool,
        size: Natural,
    },
    Float(Float),
}
use Exact::*;

/// The setting for TEXT, the value of PREC, which is the number N, or None if it is not one.
fn precision(text: &[u8], n: f64, round: Round) -> Option<Res<Context>> {
    // The formats of IEEE 754, with the power of two that their numbers are below.
    const NAMES: [(&str, usize, i64); 5] = [
        ("half", 11, 16),
        ("single", 24, 128),
        ("double", 53, 1024),
        ("quad", 113, 16384),
        ("oct", 237, 262_144),
    ];
    let name = |(name, ..): &&(&str, usize, i64)| text.eq_ignore_ascii_case(name.as_bytes());
    if let Some(&(_, bits, highest)) = NAMES.iter().find(name) {
        return Some(Ok(Context::format(bits, highest, round)));
    }
    let n = match round {
        Round::Nearest => n.round_ties_even(),
        Round::Zero | Round::Down => n.floor(),
        Round::Up | Round::Away => n.ceil(),
    };
    if !(1. ..i64::MAX as f64).contains(&n) {
        return None;
    }
    Some(if n < MOST + 1. {
        Ok(Context::new(n as usize, round))
    } else {
        Err(format!("PREC value {n:.0} is larger than {MOST}").into())
    })
}
/// The setting for TEXT, the value of ROUNDMODE.
fn rounding(text: &[u8]) -> Option<Round> {
    Some(match text {
        b"N" | b"n" => Round::Nearest,
        b"Z" | b"z" => Round::Zero,
        b"U" | b"u" => Round::Up,
        b"D" | b"d" => Round::Down,
        b"A" | b"a" => Round::Away,
        _ => return None,
    })
}

/// What the variable NAME makes of the settings when it gets the value TEXT, which is the
/// number N. None if it is not a value for it.
pub(super) fn setting(name: &str, text: &[u8], n: f64, context: Context) -> Option<Res<Context>> {
    if name == "PREC" {
        return precision(text, n, context.round);
    }
    rounding(text).map(|round| Ok(context.with_round(round)))
}

/// The number at the start of S.
pub(super) fn read(s: &[u8], context: Context) -> Exact {
    let s = s.trim_ascii_start();
    let Some((n, len)) = non_decimal(s) else {
        return decimal(s, point(), context);
    };
    // Without its sign and what names the base.
    let digits = &s[usize::from(matches!(s.first(), Some(b'+' | b'-')))..len];
    let negative = s[0] == b'-';
    match digits.strip_prefix(b"0x").or(digits.strip_prefix(b"0X")) {
        Some(digits) => new(negative, Natural::from_based(digits, 4)),
        None if digits[0] == b'0' => new(negative, Natural::from_based(digits, 3)),
        // The name of an infinity or of NaN.
        None => Float(n.into()),
    }
}
/// The number that the program writes as S. No option or locale changes how.
pub(super) fn constant(s: &str, context: Context) -> Exact {
    decimal(s.as_bytes(), b'.', context)
}
/// The number that a command of the debugger has as S, which can be hexadecimal. One without a
/// fraction is a whole number however it is written. With a point or an exponent, it is rounded
/// first, as in the program and in the original, and its sign counts after that.
pub(super) fn typed(s: &str, context: Context) -> Exact {
    let size = s.strip_prefix('-').unwrap_or(s);
    let n = if s.contains(['x', 'X']) {
        from_any_base(size.as_bytes(), context)
    } else {
        constant(size, context)
    };
    let n = if n.has_fraction() { n } else { n.int() };
    if size.len() < s.len() {
        n.minus()
    } else {
        n
    }
}
fn decimal(s: &[u8], point: u8, context: Context) -> Exact {
    let negative = s.first() == Some(&b'-');
    let sign = usize::from(matches!(s.first(), Some(b'+' | b'-')));
    let run = |from: usize| {
        let rest = s.get(from..).unwrap_or_default();
        rest.iter().take_while(|b| b.is_ascii_digit()).count()
    };
    let front = run(sign);
    let mut end = sign + front;
    let has_point = s.get(end) == Some(&point);
    let places = if has_point { run(end + 1) } else { 0 };
    if front + places == 0 {
        // Only an infinity and NaN can still be numbers, and they need a sign.
        return match super::value::prefix(s) {
            0. => Exact::from(0),
            n => Float(n.into()),
        };
    }
    let mut digits = Cow::Borrowed(&s[sign..end]);
    if has_point {
        digits.to_mut().extend_from_slice(&s[end + 1..][..places]);
        end += 1 + places;
    }
    let mut exponent = None;
    if matches!(s.get(end), Some(b'e' | b'E')) {
        let down = s.get(end + 1) == Some(&b'-');
        let from = end + 1 + usize::from(matches!(s.get(end + 1), Some(b'+' | b'-')));
        let len = run(from);
        if len > 0 {
            let n = s[from..from + len].iter().fold(0i64, |n, d| {
                n.saturating_mul(10).saturating_add(i64::from(d - b'0'))
            });
            exponent = Some(if down { -n } else { n });
        }
    }
    // The original takes a point or an exponent anywhere behind the digits for a fraction's.
    let mut rest = s[end..].iter().take_while(|b| **b != 0);
    if !has_point && !rest.any(|b| matches!(b, b'e' | b'E') || *b == point) {
        return new(negative, Natural::from_decimal(&digits));
    }
    let places = exponent.unwrap_or(0).saturating_sub(places as i64);
    Float(context.decimal(negative, &digits, places))
}

/// The whole number SIZE, or an infinity if it is too long.
fn new(negative: bool, size: Natural) -> Exact {
    if size.bits() > LONGEST {
        return Float(Float::infinity(negative));
    }
    Whole {
        negative: negative && !size.is_zero(),
        size,
    }
}

impl From<i64> for Exact {
    fn from(n: i64) -> Self {
        Whole {
            negative: n < 0,
            size: n.unsigned_abs().into(),
        }
    }
}
impl From<Exact> for Value {
    fn from(n: Exact) -> Self {
        if let Whole { negative, size } = &n {
            if let Some(n) = size.to_u64().filter(|n| n >> 53 == 0) {
                return Value::Num(if *negative { -(n as f64) } else { n as f64 });
            }
        }
        if let Float(n) = &n {
            if let Some(n) = (n.precision() == 53)
                .then(|| fraction(n.to_f64()))
                .flatten()
            {
                return Value::Num(n);
            }
        }
        Value::Big(Rc::new(n))
    }
}

/// N if it has a fraction, and doubles are far from their limits there.
#[inline]
fn fraction(n: f64) -> Option<f64> {
    in_range(n).filter(|n| n.trunc() != *n)
}
#[inline]
fn in_range(n: f64) -> Option<f64> {
    const LEAST: f64 = f64::from_bits(1 << 52) * (1u64 << 60) as f64;
    (n.abs() < EXACT && n.abs() > LEAST).then_some(n)
}

/// A M B where doubles hold both, one of them is a fraction in the sense of -M, and the
/// result is a double too.
pub(super) fn with_doubles(m: Math, a: &Value, b: &Value, context: Context) -> Option<Value> {
    if !is_double(context) || !matches!((a, b), (Value::Big(_), _) | (_, Value::Big(_))) {
        return None;
    }
    let double = |v: &Value| match v {
        Value::Num(n) => Some(*n),
        Value::Big(n) => match &**n {
            Float(n) if n.precision() == 53 => in_range(n.to_f64()),
            _ => None,
        },
        _ => None,
    };
    let (x, y) = (double(a)?, double(b)?);
    let n = in_range(match m {
        Math::Add => x + y,
        Math::Sub => x - y,
        Math::Mul => x * y,
        Math::Div if y != 0. => x / y,
        Math::Rem if y != 0. => x % y,
        _ => return None,
    })?;
    Some(match fraction(n) {
        Some(n) => Value::Num(n),
        None => Value::Big(Rc::new(Float(n.into()))),
    })
}

/// What a processor does with doubles is what PREC and ROUNDMODE ask for at first.
pub(super) fn is_double(context: Context) -> bool {
    context.precision == 53 && context.round == Round::Nearest
}

/// The square root of X, if it is a fraction that doubles hold.
pub(super) fn root(x: &Value, context: Context) -> Option<Value> {
    match x {
        // The root of a whole number has more bits.
        Value::Num(n) if is_double(context) && whole(*n).is_none() => {
            fraction(n.sqrt()).map(Value::Num)
        }
        _ => None,
    }
}

/// X op Y for doubles whose result is one too. DOUBLES says that fractions can be computed
/// with them.
#[inline(never)]
pub(super) fn small(m: Math, x: f64, y: f64, doubles: bool) -> Option<f64> {
    let (Some(a), Some(b)) = (whole(x), whole(y)) else {
        // A processor rounds each of these once, as -M does.
        return match m {
            _ if !doubles => None,
            Math::Add => fraction(x + y),
            Math::Sub => fraction(x - y),
            Math::Mul => fraction(x * y),
            Math::Div if y != 0. => fraction(x / y),
            Math::Rem if y != 0. => fraction(x % y),
            _ => None,
        };
    };
    let n = match m {
        Math::Add => x + y,
        Math::Sub => x - y,
        Math::Mul => x * y,
        Math::Div if b != 0 && a % b == 0 => (a / b) as f64,
        Math::Div if b != 0 && doubles => return fraction(x / y),
        Math::Rem if b != 0 => (a % b) as f64,
        Math::Pow => a.checked_pow(u32::try_from(b).ok()?)? as f64,
        _ => return None,
    };
    // No whole number is a negative zero.
    whole(n).map(|_| n + 0.)
}

impl Exact {
    /// This number as a fraction with all its bits.
    pub(super) fn float(&self) -> Cow<'_, Float> {
        match self {
            Whole { negative, size } => Cow::Owned(Float::whole(*negative, size.clone())),
            Float(n) => Cow::Borrowed(n),
        }
    }
    pub(super) fn is_zero(&self) -> bool {
        match self {
            Whole { size, .. } => size.is_zero(),
            Float(n) => n.is_zero(),
        }
    }
    pub(super) fn is_finite(&self) -> bool {
        match self {
            Whole { .. } => true,
            Float(n) => n.is_finite(),
        }
    }
    fn is_nan(&self) -> bool {
        matches!(self, Float(n) if n.is_nan())
    }
    pub(super) fn is_negative(&self) -> bool {
        match self {
            Whole { negative, .. } => *negative,
            Float(n) => n.is_negative() && !n.is_nan() && !n.is_zero(),
        }
    }
    /// This number for a conversion of printf to a fraction. A format of IEEE 754 that PREC
    /// names limits the size of a whole number, though not its digits.
    pub(super) fn in_format(&self, context: Context) -> Self {
        let Whole { size, .. } = self else {
            return self.clone();
        };
        let n = self.float();
        let digits = size.bits() - size.trailing_zeros();
        let context = context.with_precision(digits.max(1));
        // What is too large may become the largest number, whose last digits are too small.
        Float(context.plus(&context.plus(&n)))
    }
    /// Whether CONVFMT and OFMT are for this number.
    pub(super) fn has_fraction(&self) -> bool {
        matches!(self, Float(n) if n.is_finite() && !n.is_whole())
    }
    /// All of the number in one word: a whole number in hexadecimal digits, and a fraction as
    /// its bits, a whole number, and the power of two that this is to be multiplied by.
    pub(super) fn spelled(&self) -> String {
        let sign = |negative| if negative { "-" } else { "" };
        let digits = |n: &Natural| String::from_utf8_lossy(&n.to_based(4)).into_owned();
        match self {
            Whole { negative, size } => format!("{}{}", sign(*negative), digits(size)),
            Float(n) if n.is_nan() => format!("{},nan", n.precision()),
            Float(n) => {
                let (bits, minus) = (n.precision(), sign(n.is_negative()));
                if !n.is_finite() {
                    return format!("{bits},{minus}inf");
                }
                if n.is_zero() {
                    return format!("{bits},{minus}0,0");
                }
                let power = n.top() - bits as i64;
                let size = n.clone().shifted(-power).trunc();
                format!("{bits},{minus}{},{power}", digits(&size))
            }
        }
    }
    /// The number that `spelled` made S of.
    pub(super) fn from_spelled(s: &str) -> Option<Self> {
        let signed = |s: &str| {
            let digits = s.strip_prefix('-').unwrap_or(s);
            let fine = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit());
            let size = || Natural::from_based(digits.as_bytes(), 4);
            (digits.len() < s.len(), fine.then(size))
        };
        let Some((bits, rest)) = s.split_once(',') else {
            let (negative, size) = signed(s);
            return Some(new(negative, size?));
        };
        let bits = bits.parse().ok().filter(|n| *n <= MOST as usize)?;
        let n = match rest.split_once(',') {
            Some((size, power)) => {
                let (negative, size) = signed(size);
                let (size, power) = (size?, power.parse::<i64>().ok()?);
                if size.bits() > bits || power.unsigned_abs() > 1 << 62 {
                    return None;
                }
                if size.is_zero() {
                    bu_num::Float::zero(negative)
                } else {
                    bu_num::Float::whole(negative, size).shifted(power)
                }
            }
            None => match rest {
                "nan" => bu_num::Float::nan(),
                "inf" | "-inf" => bu_num::Float::infinity(rest.len() > 3),
                _ => return None,
            },
        };
        Some(Float(n.with_precision(bits)))
    }
    /// The nearest double.
    pub(super) fn to_f64(&self) -> f64 {
        match self {
            Whole { negative, size } => {
                // The last of the 64 highest bits stands for all below it.
                let below = size.bits().saturating_sub(64);
                let top = size.shr(below).to_u64().unwrap_or(0);
                let top = top | u64::from(below > 0 && size.trailing_zeros() < below);
                let n = top as f64 * 2f64.powi(below.min(2000) as i32);
                if *negative {
                    -n
                } else {
                    n
                }
            }
            Float(n) => n.to_f64(),
        }
    }
    /// The size without the fraction, and none for what has no size.
    pub(super) fn trunc(&self) -> Natural {
        match self {
            Whole { size, .. } => size.clone(),
            Float(n) if n.is_finite() => n.trunc(),
            Float(_) => Natural::default(),
        }
    }
    /// A result as precise as PRECISION, if it is a number.
    pub(super) fn found(n: Float, precision: usize) -> Self {
        Float(if n.is_nan() { nan(false) } else { n }.with_precision(precision))
    }
    /// The whole number that int() gives.
    pub(super) fn int(&self) -> Self {
        match self {
            Float(n) if n.is_finite() => new(n.is_negative(), n.trunc()),
            _ => self.clone(),
        }
    }
    /// All digits before the point of a number without a fraction.
    pub(super) fn digits(&self) -> Text<'static> {
        if !self.is_finite() {
            return number(self.to_f64());
        }
        let mut text = Vec::new();
        if self.is_negative() {
            text.push(b'-');
        }
        text.extend(self.trunc().to_decimal());
        Text::Own(text)
    }
    /// The number with as many digits as tell it from its neighbors.
    pub(super) fn plain(&self) -> Text<'static> {
        let Float(n) = self else {
            return self.digits();
        };
        if !self.has_fraction() {
            return self.digits();
        }
        Text::Own(rounded(n, n.precision() * 3 / 10 + 2, Round::Nearest))
    }
    /// The number as a variable list shows it: a fraction has only the digits of a double.
    pub(super) fn listed(&self, round: Round) -> Text<'static> {
        match self {
            Whole { .. } => self.digits(),
            Float(n) if n.is_finite() => Text::Own(rounded(n, 17, round)),
            Float(n) => {
                let sign = if n.is_negative() { "-" } else { "" };
                let name = if n.is_nan() { "nan" } else { "inf" };
                Text::Own([sign, name].concat().into_bytes())
            }
        }
    }

    /// The order of two numbers. NaN has none.
    pub(super) fn compare(&self, b: &Self) -> Option<Ordering> {
        match (self, b) {
            (
                Whole { negative, size },
                Whole {
                    negative: below,
                    size: b,
                },
            ) => Some(match (negative, below) {
                (false, false) => size.cmp(b),
                (true, true) => b.cmp(size),
                (false, true) => Ordering::Greater,
                (true, false) => Ordering::Less,
            }),
            _ => self.float().compare(&b.float()),
        }
    }

    /// The order of two numbers in a sorted array, where NaN is the last.
    pub(super) fn order(&self, b: &Self) -> Ordering {
        self.compare(b)
            .unwrap_or_else(|| self.is_nan().cmp(&b.is_nan()))
    }

    /// Minus this number. The whole number 0 gives -0.
    pub(super) fn minus(&self) -> Self {
        match self {
            Whole { size, .. } if size.is_zero() => Float(Float::zero(true)),
            Whole { negative, size } => new(!negative, size.clone()),
            Float(n) => Float(n.clone().negated()),
        }
    }
    /// This number, rounded.
    pub(super) fn plus(&self, context: Context) -> Self {
        match self {
            Whole { .. } => self.clone(),
            Float(n) => Float(context.plus(n)),
        }
    }
    /// The whole quotient of two whole numbers, cut toward zero. B is finite and not zero.
    pub(super) fn quotient(&self, b: &Self) -> Self {
        let sign = self.is_negative() != b.is_negative();
        new(sign, self.trunc().div_rem(&b.trunc()).0)
    }
    /// What that leaves, with the sign of this number.
    pub(super) fn remainder(&self, b: &Self) -> Self {
        new(self.is_negative(), self.trunc().div_rem(&b.trunc()).1)
    }
    /// This number M B, or none for a division by zero.
    pub(super) fn math(&self, m: Math, b: &Self, context: Context) -> Option<Self> {
        if matches!(m, Math::Div | Math::Rem) && b.is_zero() {
            return None;
        }
        if let (
            Whole { negative, size },
            Whole {
                negative: below,
                size: other,
            },
        ) = (self, b)
        {
            let found = whole_math(m, (*negative, size), (*below, other));
            if found.is_some() {
                return found;
            }
        }
        // The whole number 0 leaves a zero its sign.
        let is_nothing = |n: &Self| matches!(n, Whole { size, .. } if size.is_zero());
        match m {
            Math::Add | Math::Sub if is_nothing(b) => return Some(self.plus(context)),
            Math::Add if is_nothing(self) => return Some(b.plus(context)),
            Math::Sub if is_nothing(self) => return Some(b.minus().plus(context)),
            _ => {}
        }
        let (x, y) = (self.float(), b.float());
        let n = match m {
            Math::Add => context.add(&x, &y),
            Math::Sub => context.sub(&x, &y),
            Math::Mul => context.mul(&x, &y),
            Math::Div => context.div(&x, &y),
            Math::Rem => context.rem(&x, &y),
            Math::Pow => context.pow(&x, &y),
        };
        let n = if n.is_nan() {
            let turned = |n: &Self| matches!(n, Whole { negative: true, .. });
            nan(m == Math::Mul && (turned(self) || turned(b)))
        } else {
            n
        };
        // A negative whole number less itself is minus the sum of its size and the fraction.
        let machine = |n: &Self| matches!(n, Whole { negative: true, size } if size.bits() < 64);
        let n = if m == Math::Sub && n.is_zero() && machine(self) {
            Float::zero(context.round != Round::Up)
        } else {
            n
        };
        Some(Float(n.with_precision(context.precision)))
    }
    /// The code of the character that %c takes this number for.
    pub(super) fn code(&self, round: Round) -> u64 {
        let size = match self {
            _ if self.is_negative() => return 0,
            Float(n) if n.is_nan() => return 0,
            _ if !self.is_finite() => return u64::MAX,
            Float(n) => n.round(round),
            // The original has the bits of a double, without the rest.
            Whole { size, .. } => {
                let rest = size.bits().saturating_sub(53);
                size.shr(rest).shl(rest)
            }
        };
        size.to_u64().unwrap_or(u64::MAX)
    }
}

/// A long number times one of 64 bits, as in a factorial.
fn by_limb(long: &[u64], m: u64) -> Natural {
    let mut product = Vec::with_capacity(long.len() + 1);
    let mut carry = 0;
    product.extend(long.iter().map(|&x| {
        // The largest product leaves room for a carry of 64 bits.
        let limb = (u128::from(x) * u128::from(m)).wrapping_add(carry);
        carry = limb >> 64;
        limb as u64
    }));
    product.push(carry as u64);
    Natural::new(product)
}

/// X M Y if it is a whole number. Y is not zero for a division.
fn whole_math(m: Math, x: (bool, &Natural), y: (bool, &Natural)) -> Option<Exact> {
    let ((negative, a), (below, b)) = (x, y);
    let sign = negative != below;
    Some(match m {
        Math::Add | Math::Sub => {
            if negative == (below != (m == Math::Sub)) {
                new(negative, a.add(b))
            } else if a >= b {
                new(negative, a.sub(b))
            } else {
                new(!negative, b.sub(a))
            }
        }
        Math::Mul if a.is_zero() || b.is_zero() => 0.into(),
        Math::Mul if a.bits() + b.bits() > LONGEST + 1 => Float(Float::infinity(sign)),
        Math::Mul => match (a.limbs(), b.limbs()) {
            (long, &[m]) | (&[m], long) => new(sign, by_limb(long, m)),
            _ => new(sign, a.mul(b)),
        },
        Math::Div => {
            let (q, rest) = a.div_rem(b);
            if !rest.is_zero() {
                return None;
            }
            new(sign, q)
        }
        Math::Rem => new(negative, a.div_rem(b).1),
        Math::Pow => {
            let sign = negative && b.is_odd();
            if b.is_zero() {
                return Some(1.into());
            }
            if below {
                return None;
            }
            if a.bits() < 2 {
                return Some(new(sign, a.clone()));
            }
            // The power is at least two to this one.
            let least = |n: usize| (a.bits() - 1).checked_mul(n);
            let count = b.to_u64().and_then(|n| usize::try_from(n).ok());
            match count.filter(|&n| least(n).is_some_and(|bits| bits < LONGEST)) {
                Some(count) => new(sign, a.pow(count)),
                // ROUNDMODE says whether that is infinite.
                None => return None,
            }
        }
    })
}

fn nan(negative: bool) -> Float {
    if negative {
        Float::nan().negated()
    } else {
        Float::nan()
    }
}

/// The digits of a whole number of SIZE in the base of the format KIND. None if it takes %g.
pub(super) fn based(n: &Exact, kind: u8, round: Round) -> Option<(bool, Text<'static>)> {
    let decimal = |n: &Natural| match n.to_u64().map(i64::try_from) {
        Some(Ok(n)) => integer(n),
        _ => Text::Own(n.to_decimal()),
    };
    if matches!(kind, b'd' | b'i') {
        let size = n.trunc();
        return Some((n.is_negative() && !size.is_zero(), decimal(&size)));
    }
    let size = if n.is_negative() {
        // The nearest whole number by ROUNDMODE, in 64 bits.
        let size = n.float().round(round).to_u64()?;
        if size > 1 << 63 {
            return None;
        }
        size.wrapping_neg().into()
    } else {
        n.trunc()
    };
    Some((
        false,
        match kind {
            b'x' => Text::Own(size.to_based(4)),
            b'X' => Text::Own(size.to_based(4).to_ascii_uppercase()),
            b'o' => Text::Own(size.to_based(3)),
            _ => decimal(&size),
        },
    ))
}

/// Append %a, %e, %f, or %g of N to OUT, with a sign only for a negative number. ALTERNATE is
/// the flag #.
pub(super) fn float(
    out: &mut Vec<u8>,
    n: &Float,
    kind: u8,
    precision: usize,
    round: Round,
    alternate: bool,
) {
    if matches!(kind, b'e' | b'g') {
        return general(out, n, kind, precision, round, alternate);
    }
    if n.is_negative() {
        out.push(b'-');
    }
    let (digits, end) = if kind == b'a' {
        out.extend_from_slice(b"0x");
        let (digits, exponent) = hexadecimal(n, precision, round);
        (digits, format!("p{exponent:+}"))
    } else {
        let mut digits = n.scaled(precision as i64, round).to_decimal();
        let zeros = (precision + 1).saturating_sub(digits.len());
        digits.splice(0..0, std::iter::repeat_n(b'0', zeros));
        (digits, String::new())
    };
    let (front, places) = digits.split_at(digits.len() - precision);
    out.extend_from_slice(front);
    if precision > 0 || alternate {
        out.push(b'.');
    }
    out.extend_from_slice(places);
    out.extend_from_slice(end.as_bytes());
}
fn rounded(n: &Float, digits: usize, round: Round) -> Vec<u8> {
    let mut text = Vec::new();
    general(&mut text, n, b'g', digits, round, false);
    text
}
fn general(
    out: &mut Vec<u8>,
    n: &Float,
    kind: u8,
    precision: usize,
    round: Round,
    alternate: bool,
) {
    let start = out.len();
    let count = match kind {
        b'e' => precision + 1,
        _ => precision.max(1),
    };
    let (digits, power) = n.digits(count, round);
    if n.is_negative() {
        out.push(b'-');
    }
    out.push(digits[0]);
    if count > 1 {
        out.push(b'.');
        out.extend_from_slice(&digits[1..]);
    }
    out.extend_from_slice(format!("e{power}").as_bytes());
    layout(out, start, kind, precision, alternate);
}
/// The hexadecimal digits of N, PLACES of them behind the point, and the power of two. That is
/// a multiple of four, unless the only digit is to have all of its four bits.
fn hexadecimal(n: &Float, places: usize, round: Round) -> (Vec<u8>, i64) {
    if n.is_zero() {
        return (vec![b'0'; places + 1], 0);
    }
    let mut exponent = match places {
        0 => n.top() - 4,
        _ => (n.top() - 1).div_euclid(4) * 4,
    };
    let scaled = n.clone().shifted(4 * places as i64 - exponent);
    let mut digits = scaled.round(round).to_based(4);
    if digits.len() > places + 1 {
        digits.pop();
        exponent += 4;
    }
    (digits, exponent)
}

/// The numbers of the functions for bits: a whole number that is not negative each.
pub(super) fn bits(name: &str, values: &[Exact]) -> Res<Exact> {
    let shown = |n: &Exact| match n {
        n if n.has_fraction() => {
            let mut text = Vec::new();
            general(&mut text, &n.float(), b'g', 6, Round::Nearest, false);
            String::from_utf8_lossy(&text).into_owned()
        }
        n => String::from_utf8_lossy(&n.digits()).into_owned(),
    };
    // An infinity counts as 0.
    let refused = |n: &Exact| n.is_finite() && n.is_negative();
    // Two for a shift are looked at in their order, and others from the last.
    let found = match name {
        "lshift" | "rshift" => values.iter().position(refused),
        _ => values.iter().rposition(refused),
    };
    if let Some(i) = found {
        let n = shown(&values[i]);
        return Err(match name {
            "compl" if values[i].has_fraction() => {
                format!("compl({n}): negative value is not allowed")
            }
            "compl" => format!("compl({n}): negative values are not allowed"),
            _ => format!(
                "{name}: argument #{} negative value {n} is not allowed",
                i + 1
            ),
        }
        .into());
    }
    let first = values[0].trunc();
    let shift = values.get(1).map(|n| n.trunc().to_u64());
    let shift = shift.flatten().map_or(usize::MAX, |n| n as usize);
    let combined = |f: fn(u64, u64) -> u64| {
        let rest = values[1..].iter();
        rest.fold(first.clone(), |n, v| n.combine(&v.trunc(), f))
    };
    Ok(match name {
        "compl" => new(true, first.add(&1u64.into())),
        "lshift" if first.is_zero() => 0.into(),
        "lshift" if shift > LONGEST - first.bits() => {
            return Err("lshift: result too large".into());
        }
        "lshift" => new(false, first.shl(shift)),
        "rshift" => new(false, first.shr(shift)),
        "and" => new(false, combined(|x, y| x & y)),
        "or" => new(false, combined(|x, y| x | y)),
        _ => new(false, combined(|x, y| x ^ y)),
    })
}

/// What strtonum gives for the text S.
pub(super) fn from_any_base(s: &[u8], context: Context) -> Exact {
    let s = s.trim_ascii_start();
    let sign = usize::from(matches!(s.first(), Some(b'+' | b'-')));
    let digits = &s[sign..];
    let starts = |word: &[u8]| {
        let start = digits.get(..word.len());
        start.is_some_and(|s| s.eq_ignore_ascii_case(word))
    };
    // Here a word needs no sign, and can go on.
    for (word, n) in [(b"inf", f64::INFINITY), (b"nan", f64::NAN)] {
        if starts(word) {
            return Exact::Float(if s[0] == b'-' { -n } else { n }.into());
        }
    }
    let hexadecimal = digits.strip_prefix(b"0x").or(digits.strip_prefix(b"0X"));
    let (digits, bits) = match hexadecimal {
        Some(digits) => (digits, 4),
        None if digits.first() == Some(&b'0') => (digits, 3),
        None => return read(s, context),
    };
    let is_digit = |b: &&u8| char::from(**b).is_digit(1 << bits);
    let len = digits.iter().take_while(is_digit).count();
    let is_decimal = |&b: &u8| matches!(b, b'8' | b'9' | b'e' | b'E') || b == point();
    if bits == 3 && digits.get(len).is_some_and(is_decimal) {
        return read(s, context);
    }
    new(s[0] == b'-', Natural::from_based(&digits[..len], bits))
}
