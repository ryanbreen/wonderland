//! Binary floating-point numbers of any precision, whose results are rounded once, as IEEE 754
//! asks for: a sign, a whole number of at most as many bits as the precision has, and a
//! power of two. Zero, infinity, and NaN have a sign too.
use super::Natural;
use std::cmp::Ordering;

/// Where a result goes that lies between two numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Round {
    /// To the nearest, and from the middle to the one with an even last digit.
    Nearest,
    Zero,
    Up,
    Down,
    Away,
}

/// What results are rounded to.
#[derive(Clone, Copy, Debug)]
pub struct Context {
    pub precision: usize,
    pub round: Round,
    /// All finite numbers are below two to this power.
    highest: i64,
    /// Half of two to this power is the least number that is not zero.
    lowest: i64,
    /// Whether numbers near the least one have fewer bits.
    gradual: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Class {
    Zero,
    Finite,
    Infinite,
    Nan,
}

#[derive(Clone, Debug)]
pub struct Float {
    pub(super) negative: bool,
    pub(super) class: Class,
    /// The value of a finite number is DIGITS * 2^EXPONENT.
    pub(super) digits: Natural,
    pub(super) exponent: i64,
    pub(super) precision: usize,
}

/// The largest power of two that fits without a format.
const RANGE: i64 = (1 << 30) - 1;

impl Context {
    /// Exponents of 31 bits.
    pub fn new(precision: usize, round: Round) -> Self {
        Self {
            precision,
            round,
            highest: RANGE,
            lowest: -RANGE,
            gradual: false,
        }
    }
    /// An interchange format of IEEE 754, whose finite numbers are below 2^HIGHEST.
    pub fn format(precision: usize, highest: i64, round: Round) -> Self {
        Self {
            precision,
            round,
            highest,
            lowest: 4 - highest - precision as i64,
            gradual: true,
        }
    }
    /// This with another precision.
    pub fn with_precision(self, precision: usize) -> Self {
        Self { precision, ..self }
    }
    /// Whether this is an interchange format.
    pub fn is_format(self) -> bool {
        self.gradual
    }
    pub fn with_round(self, round: Round) -> Self {
        Self { round, ..self }
    }
    pub(super) fn double() -> Self {
        Self::format(53, 1024, Round::Nearest)
    }
    /// This for the size of a negative number.
    pub(super) fn mirrored(self) -> Self {
        let round = match self.round {
            Round::Up => Round::Down,
            Round::Down => Round::Up,
            round => round,
        };
        Self { round, ..self }
    }
    /// Whether a number goes up to the next one in size, for what is left of it beside HALF
    /// of the distance.
    fn grows(self, negative: bool, odd: bool, left: bool, half: Ordering) -> bool {
        match self.round {
            Round::Nearest => half.is_gt() || half.is_eq() && odd,
            Round::Zero => false,
            Round::Up => left && !negative,
            Round::Down => left && negative,
            Round::Away => left,
        }
    }
    /// The number DIGITS * 2^EXPONENT, or a little more than that if MORE, rounded.
    pub(super) fn rounded(
        self,
        negative: bool,
        digits: Natural,
        exponent: i64,
        more: bool,
    ) -> Float {
        if digits.is_zero() {
            if !more {
                return Float::zero(negative);
            }
            // Below the least number.
            return self.rounded(negative, 1u64.into(), self.lowest.min(exponent) - 3, true);
        }
        let bits = digits.bits() as i64;
        let top = exponent.saturating_add(bits);
        // The place of the last bit that is kept.
        let mut last = top.saturating_sub(self.precision as i64);
        if self.gradual || top < self.lowest {
            last = last.max(self.lowest - 1);
        }
        let dropped = last.saturating_sub(exponent);
        let (mut kept, half, left) = if dropped <= 0 {
            // The bits below the last one are zeros, and MORE is less than half.
            (digits, Ordering::Less, more)
        } else if dropped > bits {
            (Natural::default(), Ordering::Less, true)
        } else {
            let dropped = dropped as usize;
            let rest = digits.trailing_zeros() < dropped - 1 || more;
            let half = match (digits.bit(dropped - 1), rest) {
                (true, true) => Ordering::Greater,
                (true, false) => Ordering::Equal,
                (false, _) => Ordering::Less,
            };
            let left = half.is_ge() || rest;
            (digits.moved_down(dropped), half, left)
        };
        let mut place = if dropped <= 0 { exponent } else { last };
        if left && self.grows(negative, kept.is_odd(), left, half) {
            if dropped < 0 {
                kept = kept.shl(dropped.unsigned_abs() as usize);
                place = last;
            }
            kept = kept.incremented();
            if kept.bits() > self.precision {
                // It is a power of two now.
                kept = kept.shr(1);
                place += 1;
            }
        }
        if kept.is_zero() {
            return Float::zero(negative);
        }
        if place + kept.bits() as i64 > self.highest {
            let away = match self.round {
                Round::Nearest | Round::Away => true,
                Round::Zero => false,
                Round::Up => !negative,
                Round::Down => negative,
            };
            if away {
                return Float::infinity(negative);
            }
            place = self.highest - self.precision as i64;
            if self.gradual {
                place = place.max(self.lowest - 1);
            }
            let bits = (self.highest - place) as usize;
            kept = Natural::power_of_two(bits).sub(&1u64.into());
        }
        Float::finite(negative, kept, place, self.precision)
    }
    /// The number between LOW and LOW + WIDTH times 2^EXPONENT, not at either end, if all the
    /// numbers there are rounded to the same one.
    pub(super) fn settled(
        self,
        negative: bool,
        low: &Natural,
        width: u128,
        exponent: i64,
    ) -> Option<Float> {
        let first = self.rounded(negative, low.clone(), exponent, true);
        let last = low.add(&(width - 1).into());
        let last = self.rounded(negative, last, exponent, true);
        (first.compare(&last) == Some(Ordering::Equal)).then_some(first)
    }

    /// X with this precision.
    pub fn plus(self, x: &Float) -> Float {
        match x.class {
            Class::Finite => self.rounded(x.negative, x.digits.clone(), x.exponent, false),
            _ => x.clone(),
        }
    }
    pub fn add(self, x: &Float, y: &Float) -> Float {
        self.sum(x, y, y.negative)
    }
    pub fn sub(self, x: &Float, y: &Float) -> Float {
        self.sum(x, y, !y.negative)
    }
    /// X plus the size of Y with the sign NEGATIVE.
    fn sum(self, x: &Float, y: &Float, negative: bool) -> Float {
        use Class::*;
        let cancelled = self.round == Round::Down;
        match (x.class, y.class) {
            (Nan, _) => return x.clone(),
            (_, Nan) => return y.clone(),
            (Infinite, Infinite) if x.negative != negative => return Float::nan(),
            (Infinite, _) => return x.clone(),
            (_, Infinite) => return Float::infinity(negative),
            (Zero, Zero) if x.negative != negative => return Float::zero(cancelled),
            (Zero, Zero) => return Float::zero(negative),
            (_, Zero) => return self.plus(x),
            (Zero, _) => return self.rounded(negative, y.digits.clone(), y.exponent, false),
            _ => {}
        }
        let (large, small, sign) = if x.top() >= y.top() {
            (x, y, x.negative)
        } else {
            (y, x, negative)
        };
        let opposite = x.negative != negative;
        // Bits below the last digit and the half of it, where a small number only counts as
        // more or less.
        let room = (self.precision + 3).saturating_sub(large.digits.bits());
        if small.top() <= large.exponent - room as i64 {
            let digits = large.digits.shl(room);
            let digits = if opposite {
                digits.sub(&1u64.into())
            } else {
                digits
            };
            return self.rounded(sign, digits, large.exponent - room as i64, true);
        }
        let exponent = large.exponent.min(small.exponent);
        let a = large.digits.shl((large.exponent - exponent) as usize);
        let shift = (small.exponent - exponent) as usize;
        if !opposite && shift == 0 {
            return self.rounded(sign, a.plus(&small.digits), exponent, false);
        }
        let b = small.digits.shl(shift);
        if !opposite {
            return self.rounded(sign, a.plus(&b), exponent, false);
        }
        match a.cmp(&b) {
            Ordering::Equal => Float::zero(cancelled),
            Ordering::Greater => self.rounded(sign, a.sub(&b), exponent, false),
            Ordering::Less => self.rounded(!sign, b.sub(&a), exponent, false),
        }
    }
    pub fn mul(self, x: &Float, y: &Float) -> Float {
        use Class::*;
        let negative = x.negative != y.negative;
        match (x.class, y.class) {
            (Nan, _) => x.clone(),
            (_, Nan) => y.clone(),
            (Infinite, Zero) | (Zero, Infinite) => Float::nan(),
            (Infinite, _) | (_, Infinite) => Float::infinity(negative),
            (Zero, _) | (_, Zero) => Float::zero(negative),
            _ => self.rounded(
                negative,
                x.digits.mul(&y.digits),
                x.exponent + y.exponent,
                false,
            ),
        }
    }
    pub fn div(self, x: &Float, y: &Float) -> Float {
        use Class::*;
        let negative = x.negative != y.negative;
        match (x.class, y.class) {
            (Nan, _) => return x.clone(),
            (_, Nan) => return y.clone(),
            (Infinite, Infinite) | (Zero, Zero) => return Float::nan(),
            (Infinite, _) | (_, Zero) => return Float::infinity(negative),
            (Zero, _) | (_, Infinite) => return Float::zero(negative),
            _ => {}
        }
        // Long operands are mostly settled by their highest bits.
        let near = self.precision + 64;
        let (a, b) = (&x.digits, &y.digits);
        let (m, n) = (a.bits().saturating_sub(near), b.bits().saturating_sub(near));
        if n > near {
            let up = a.bits().saturating_sub(m);
            let shift = (2 * near).saturating_sub(up);
            let top = a.shr(m).shl(shift);
            let below = b.shr(n);
            // The bits left out are worth less than eight units of the quotient.
            let (q, _) = top.div_rem(&below);
            let exponent = x.exponent - y.exponent + m as i64 - n as i64 - shift as i64;
            let found = self.settled(negative, &q.sub(&8u64.into()), 16, exponent);
            if let Some(found) = found {
                return found;
            }
        }
        let shift = (self.precision + 2 + b.bits()).saturating_sub(a.bits());
        let exponent = x.exponent - y.exponent - shift as i64;
        let a = a.shl(shift);
        if let Some(b) = b.to_u64() {
            let (q, rest) = a.divided(b);
            return self.rounded(negative, q, exponent, rest != 0);
        }
        let (q, rest) = a.div_rem(b);
        self.rounded(negative, q, exponent, !rest.is_zero())
    }
    /// What is left of X after a whole number of times Y, with the sign of X.
    pub fn rem(self, x: &Float, y: &Float) -> Float {
        use Class::*;
        match (x.class, y.class) {
            (Nan, _) => return x.clone(),
            (_, Nan) => return y.clone(),
            (Infinite, _) | (_, Zero) => return Float::nan(),
            (Zero, _) | (_, Infinite) => return self.plus(x),
            _ => {}
        }
        if x.top() < y.top() {
            return self.plus(x);
        }
        let apart = x.exponent - y.exponent;
        let (rest, exponent) = if apart < 0 {
            let y = y.digits.shl(apart.unsigned_abs() as usize);
            (x.digits.div_rem(&y).1, x.exponent)
        } else {
            // x * 2^apart, without the digits that go.
            let rest = |n: &Natural| n.div_rem(&y.digits).1;
            let mut power = rest(&1u64.into());
            let from = 64 - apart.leading_zeros();
            // As many bits at once as the divisor has.
            let near = (y.digits.bits() as i64).min(1 << 20);
            let mut i = 0;
            while i < from && apart >> i > near {
                i += 1;
            }
            power = rest(&power.shl((apart >> i) as usize));
            for i in (0..i).rev() {
                power = rest(&power.square());
                if apart >> i & 1 == 1 {
                    power = rest(&power.shl(1));
                }
            }
            (rest(&rest(&x.digits).mul(&power)), y.exponent)
        };
        self.rounded(x.negative, rest, exponent, false)
    }
    pub fn sqrt(self, x: &Float) -> Float {
        match x.class {
            Class::Zero | Class::Nan => return x.clone(),
            _ if x.negative => return Float::nan(),
            Class::Infinite => return x.clone(),
            Class::Finite => {}
        }
        // An even exponent, and two more bits than the root needs.
        let mut shift = (2 * self.precision + 4).saturating_sub(x.digits.bits());
        shift += usize::from((x.exponent - shift as i64) % 2 != 0);
        let (root, rest) = x.digits.shl(shift).sqrt();
        let exponent = (x.exponent - shift as i64) / 2;
        self.rounded(false, root, exponent, !rest.is_zero())
    }
}

impl Float {
    pub fn zero(negative: bool) -> Self {
        Self {
            negative,
            class: Class::Zero,
            digits: Natural::default(),
            exponent: 0,
            precision: 0,
        }
    }
    pub fn infinity(negative: bool) -> Self {
        Self {
            class: Class::Infinite,
            ..Self::zero(negative)
        }
    }
    pub fn nan() -> Self {
        Self {
            class: Class::Nan,
            ..Self::zero(false)
        }
    }
    /// Limbs of zeros at the end would only take time.
    fn finite(negative: bool, digits: Natural, exponent: i64, precision: usize) -> Self {
        let zeros = digits.trailing_zeros() / 64 * 64;
        let digits = if zeros == 0 {
            digits
        } else {
            digits.moved_down(zeros)
        };
        Self {
            negative,
            class: Class::Finite,
            digits,
            exponent: exponent + zeros as i64,
            precision,
        }
    }
    /// A whole number with all its digits. It counts as one of 64 bits, or as many as it has
    /// before the zeros at its end.
    pub fn whole(negative: bool, digits: Natural) -> Self {
        if digits.is_zero() {
            return Self {
                precision: 64,
                ..Self::zero(negative)
            };
        }
        let precision = (digits.bits() - digits.trailing_zeros()).max(64);
        Self::finite(negative, digits, 0, precision)
    }
    /// The bits that its context asked for.
    pub fn precision(&self) -> usize {
        self.precision
    }
    /// This number, as if a context had asked for BITS.
    pub fn with_precision(self, precision: usize) -> Self {
        Self { precision, ..self }
    }
    pub fn is_negative(&self) -> bool {
        self.negative
    }
    pub fn is_zero(&self) -> bool {
        self.class == Class::Zero
    }
    pub fn is_nan(&self) -> bool {
        self.class == Class::Nan
    }
    pub fn is_finite(&self) -> bool {
        matches!(self.class, Class::Zero | Class::Finite)
    }
    pub fn is_whole(&self) -> bool {
        self.is_finite()
            && (self.exponent >= 0
                || self.digits.trailing_zeros() as u64 >= self.exponent.unsigned_abs())
    }
    /// This number times two to the power of BY.
    pub fn shifted(self, by: i64) -> Self {
        Self {
            exponent: self.exponent + by,
            ..self
        }
    }
    /// The least power of two above a finite number.
    pub fn top(&self) -> i64 {
        self.exponent + self.digits.bits() as i64
    }
    pub fn negated(self) -> Self {
        Self {
            negative: !self.negative,
            ..self
        }
    }
    /// The size of a finite number without its fraction.
    pub fn trunc(&self) -> Natural {
        if self.exponent >= 0 {
            return self.digits.shl(self.exponent as usize);
        }
        let below = self.exponent.unsigned_abs();
        if below >= self.digits.bits() as u64 {
            return Natural::default();
        }
        self.digits.shr(below as usize)
    }
    /// The size as a whole number, in the mode of ROUND.
    pub fn round(&self, round: Round) -> Natural {
        let bits = self.top().max(1) as usize;
        // Rounding may not leave the last place, whatever the number has before the point.
        let mut context = Context::new(bits, round);
        context.lowest = 1;
        context.gradual = true;
        context.highest = i64::MAX;
        context.plus(self).trunc()
    }

    /// The order of two numbers. NaN has none.
    pub fn compare(&self, b: &Self) -> Option<Ordering> {
        use Class::*;
        let side = |n: &Self| match (n.class, n.negative) {
            (Zero, _) => 0,
            (_, true) => -1,
            _ => 1,
        };
        let (x, y) = (side(self), side(b));
        let order = match (self.class, b.class) {
            (Nan, _) | (_, Nan) => return None,
            _ if x != y => return Some(x.cmp(&y)),
            (Zero, _) => Ordering::Equal,
            (Infinite, Infinite) => Ordering::Equal,
            (Infinite, _) => Ordering::Greater,
            (_, Infinite) => Ordering::Less,
            _ => self.compare_size(b),
        };
        Some(if x < 0 { order.reverse() } else { order })
    }

    /// The order of the sizes of two finite numbers that are not zero.
    pub(super) fn compare_size(&self, b: &Self) -> Ordering {
        self.top().cmp(&b.top()).then_with(|| {
            let least = self.exponent.min(b.exponent);
            let shifted = |n: &Self| n.digits.shl((n.exponent - least) as usize);
            shifted(self).cmp(&shifted(b))
        })
    }

    /// The nearest double.
    pub fn to_f64(&self) -> f64 {
        let n = match self.class {
            Class::Zero => 0.,
            Class::Nan => f64::NAN,
            Class::Infinite => f64::INFINITY,
            // Its digits fit, and it is far from the limits.
            Class::Finite if self.digits.bits() <= 53 && self.exponent.abs() < 900 => {
                self.digits.to_u64().unwrap_or(0) as f64 * 2f64.powi(self.exponent as i32)
            }
            Class::Finite => {
                let near = Context::double().plus(self);
                match near.class {
                    Class::Infinite => f64::INFINITY,
                    Class::Zero => 0.,
                    _ => {
                        let digits = near.digits.to_u64().unwrap_or(0);
                        let top = near.top();
                        f64::from_bits(if top < -1021 {
                            digits << (near.exponent + 1074)
                        } else {
                            // The first bit is not written.
                            let digits = digits << (53 - near.digits.bits());
                            (((top + 1022) as u64) << 52) + (digits & ((1 << 52) - 1))
                        })
                    }
                }
            }
        };
        if self.negative {
            -n
        } else {
            n
        }
    }
}

impl From<f64> for Float {
    fn from(n: f64) -> Self {
        let negative = n.is_sign_negative();
        if n.is_nan() {
            return Self {
                negative,
                ..Self::nan()
            };
        }
        if n.is_infinite() {
            return Self::infinity(negative);
        }
        let power = (n.to_bits() >> 52 & 0x7ff) as i64;
        let digits = n.to_bits() & ((1 << 52) - 1);
        let digits = digits | u64::from(power != 0) << 52;
        if digits == 0 {
            return Self {
                precision: 53,
                ..Self::zero(negative)
            };
        }
        Self::finite(negative, digits.into(), power.max(1) - 1075, 53)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const MODES: [Round; 5] = [
        Round::Nearest,
        Round::Zero,
        Round::Up,
        Round::Down,
        Round::Away,
    ];

    /// A generator of numbers whose steps are 2^64 / phi (Steele, Lea, and Flood, 2014).
    pub(crate) struct Random(pub u64);
    impl Random {
        pub fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let z = (self.0 ^ self.0 >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ z >> 31
        }
        /// Any double, and often one with few digits or at an edge.
        fn double(&mut self) -> f64 {
            let n = f64::from_bits(self.next());
            match self.next() % 8 {
                0 => n,
                1 => f64::from_bits(self.next() % 9),
                2 => (self.next() % 17) as f64 - 8.,
                3 => f64::MAX * (1. - (self.next() % 5) as f64 / 4e15),
                4 => f64::from_bits((1 << 52) + self.next() % 3),
                5 => (self.next() as i64) as f64,
                _ => (self.next() as i64) as f64 / 2f64.powi((self.next() % 130) as i32),
            }
        }
    }

    fn same(found: &Float, expected: f64, what: &str) {
        let found = found.to_f64();
        assert!(
            found.to_bits() == expected.to_bits() || found.is_nan() && expected.is_nan(),
            "{what}: {found:e} is not {expected:e}"
        );
    }

    #[test]
    fn doubles_are_those_of_the_processor() {
        let context = Context::double();
        let mut random = Random(1);
        for _ in 0..200_000 {
            let (a, b) = (random.double(), random.double());
            let (x, y) = (Float::from(a), Float::from(b));
            same(&x, a, "from");
            let what = format!("{a:e} {b:e}");
            same(&context.add(&x, &y), a + b, &what);
            same(&context.sub(&x, &y), a - b, &what);
            same(&context.mul(&x, &y), a * b, &what);
            same(&context.div(&x, &y), a / b, &what);
            same(&context.sqrt(&x), a.sqrt(), &what);
            same(&context.rem(&x, &y), a % b, &what);
            assert_eq!(x.compare(&y), a.partial_cmp(&b), "{what}");
        }
    }

    /// Every rounding of a value that is known to be between two numbers.
    #[test]
    fn modes_are_the_same_as_those_of_a_long_result() {
        let mut random = Random(2);
        for i in 0..40_000 {
            let mut number = |most: u64| {
                let mut digits = Natural::from(random.next() | 1);
                for _ in 0..random.next() % most {
                    digits = digits.shl(64).add(&random.next().into());
                }
                let negative = random.next() % 2 == 0;
                let exponent = (random.next() % 300) as i64 - 150;
                Float::finite(negative, digits, exponent, 1)
            };
            let (x, y) = (number(5), number(5));
            let precision = 1 + i % 200;
            for round in MODES {
                let context = Context::new(precision, round);
                let exact = Context::new(2000, Round::Zero);
                for (found, long) in [
                    (context.add(&x, &y), exact.add(&x, &y)),
                    (context.sub(&x, &y), exact.sub(&x, &y)),
                    (context.mul(&x, &y), exact.mul(&x, &y)),
                    (context.div(&x, &y), exact.div(&x, &y)),
                ] {
                    // A quotient of 2000 bits is exact or has a rest.
                    let rest = long.digits.bits() > 1500;
                    let digits = long.digits.clone();
                    let once = context.rounded(long.negative, digits, long.exponent, rest);
                    assert_eq!(found.compare(&once), Some(Ordering::Equal), "{round:?}");
                }
            }
        }
    }

    #[test]
    fn text_is_that_of_the_language() {
        let context = Context::double();
        let mut random = Random(3);
        for i in 0..60_000 {
            let n = random.double();
            if !n.is_finite() || n == 0. {
                continue;
            }
            let count = 1 + i % 40;
            let expected = format!("{:.*e}", count - 1, n.abs());
            let (digits, power) = Float::from(n).digits(count, Round::Nearest);
            let mut text = String::from_utf8(digits.clone()).unwrap();
            if count > 1 {
                text.insert(1, '.');
            }
            assert_eq!(format!("{text}e{power}"), expected);
            let read = context.decimal(n < 0., &digits, power + 1 - count as i64);
            let expected: f64 = expected.parse().unwrap();
            same(&read, expected.copysign(n), "text");
            // And a text that is not the nearest of anything.
            let digits = random.next().to_string();
            let places = (random.next() % 700) as i64 - 360;
            let read = context.decimal(false, digits.as_bytes(), places);
            same(&read, format!("{digits}e{places}").parse().unwrap(), "read");
        }
    }

    #[test]
    fn text_of_any_length_comes_back() {
        let mut random = Random(4);
        for precision in [1, 2, 24, 113, 700, 3000, 20_000] {
            for round in MODES {
                for places in [
                    0,
                    5,
                    -5,
                    300,
                    -300,
                    40_000,
                    -40_000,
                    200_000_000,
                    -200_000_000,
                ] {
                    let digits = random.next().to_string();
                    let context = Context::new(precision, round);
                    let n = context.decimal(false, digits.as_bytes(), places);
                    // Enough digits to tell all numbers of the precision apart.
                    let count = precision / 3 + 5;
                    let (text, power) = n.digits(count, Round::Nearest);
                    let context = Context::new(precision, Round::Nearest);
                    let back = context.decimal(false, &text, power + 1 - count as i64);
                    assert_eq!(n.compare(&back), Some(Ordering::Equal));
                }
            }
        }
    }
}
