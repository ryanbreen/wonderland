//! Decimal text to and from binary floating-point numbers, exactly or rounded once. A power
//! of five with more digits than the result can show is cut off, and gets more of them until
//! the bounds of the result agree (Steele and White, 1990; Clinger, 1990).
use super::{
    float::{Class, Context, Float, Round},
    Natural,
};

/// Bounds of a number: LOW * 2^EXPONENT, and WIDTH units more. A width of 0 makes it exact.
struct Bounds {
    low: Natural,
    exponent: i64,
    width: u128,
}

/// 5^N, to at least BITS bits if it has more.
fn power_of_five(n: u64, bits: usize) -> Bounds {
    let mut low = Natural::from(1u64);
    let (mut exponent, mut width) = (0i64, 0u128);
    for i in (0..u64::BITS - n.leading_zeros()).rev() {
        low = low.square();
        exponent *= 2;
        if n >> i & 1 == 1 {
            low = low.mul_small(5);
        }
        let extra = low.bits().saturating_sub(bits);
        if extra != 0 {
            // LOW has all its bits when WIDTH is not 0. The square doubles the width over the
            // number, and the cut leaves at least half of the largest number of BITS.
            width = 4 * width + 2;
            low = low.shr(extra);
            exponent += extra as i64;
        }
    }
    Bounds {
        low,
        exponent,
        width,
    }
}

impl Bounds {
    /// D times this.
    fn times(&self, d: &Natural) -> Self {
        if self.width == 0 {
            return Self {
                low: self.low.mul(d),
                exponent: self.exponent,
                width: 0,
            };
        }
        // Digits of D far below those of this change nothing but the width, which stays in
        // 128 bits.
        let least = d.bits().saturating_sub(self.low.bits() + 2);
        let d = d.shr(least);
        let below = d.bits().saturating_sub(32);
        let part = d.shr(below).to_u64().unwrap_or(0) + 1;
        Self {
            low: self.low.mul(&d).shr(below),
            exponent: self.exponent + (least + below) as i64,
            // What the first cut leaves out is below 2^30 units, and PART is above that.
            width: (self.width + u128::from(least != 0)) * u128::from(part) + 4,
        }
    }
    /// D over this, with at least BITS bits, and whether that leaves a rest. None if this has
    /// far fewer bits than the quotient.
    fn over(&self, d: &Natural, bits: usize) -> Option<(Self, bool)> {
        // Digits of D far below those of the quotient are only a rest.
        let size = bits + self.low.bits() + 1;
        let least = d.bits().saturating_sub(size);
        let shift = size.saturating_sub(d.bits());
        let left = d.trailing_zeros() < least;
        let (q, rest) = d.shr(least).shl(shift).div_rem(&self.low);
        let exponent = least as i64 - self.exponent - shift as i64;
        if self.width == 0 {
            let exact = Self {
                low: q,
                exponent,
                width: 0,
            };
            return Some((exact, left || !rest.is_zero()));
        }
        // It is above q (1 - w/v) and below q + 2, for w units more than v.
        let more = (q.bits() + 1).saturating_sub(self.low.bits());
        if more > 32 {
            return None;
        }
        let width = Natural::from((self.width << more) + 2);
        let low = if q > width {
            q.sub(&width)
        } else {
            Natural::default()
        };
        let bounds = Self {
            low,
            exponent,
            width: (self.width << more) + 5,
        };
        Some((bounds, false))
    }
}

impl Context {
    /// The number DIGITS * 10^PLACES, where DIGITS are ASCII.
    pub fn decimal(self, negative: bool, digits: &[u8], places: i64) -> Float {
        let zeros = digits.iter().take_while(|&&d| d == b'0').count();
        let digits = &digits[zeros..];
        if digits.is_empty() {
            return Float::zero(negative).with_precision(self.precision);
        }
        let size = places.saturating_add(digits.len() as i64);
        // 10^323,300,000 is above 2^2^30.
        if size.abs() > 323_300_000 {
            let far = if size > 0 { 1 << 32 } else { -(1 << 32) };
            return self.rounded(negative, 1u64.into(), far, true);
        }
        let digits = Natural::from_decimal(digits);
        let count = places.unsigned_abs();
        let mut bits = self.precision + 64 + 4 * (u64::BITS - count.leading_zeros()) as usize;
        loop {
            let power = power_of_five(count, bits);
            let found = if places >= 0 {
                Some((power.times(&digits), false))
            } else {
                power.over(&digits, bits)
            };
            bits *= 2;
            let Some((found, rest)) = found else {
                continue;
            };
            let exponent = found.exponent + places;
            if found.width == 0 {
                return self.rounded(negative, found.low, exponent, rest);
            }
            if let Some(n) = self.settled(negative, &found.low, found.width, exponent) {
                return n;
            }
        }
    }
}

impl Float {
    /// The size of a finite number times 10^PLACES, rounded to a whole number.
    pub fn scaled(&self, places: i64, round: Round) -> Natural {
        if self.class != Class::Finite {
            return Natural::default();
        }
        let count = places.unsigned_abs();
        // What the result has at most, and what makes up for the cut.
        let size = self.top() + (places as f64 * 3.33) as i64;
        let mut bits = size.max(0) as usize + 64 + 4 * (u64::BITS - count.leading_zeros()) as usize;
        let whole = |found: &Natural, exponent: i64, rest: bool| {
            let mut n = Self {
                exponent,
                digits: found.clone(),
                ..self.clone()
            };
            if rest {
                // Less than any digit that decides.
                n.digits = n.digits.shl(2).add(&1u64.into());
                n.exponent -= 2;
            }
            n.round(round)
        };
        loop {
            let power = power_of_five(count, bits);
            let found = if places >= 0 {
                Some((power.times(&self.digits), false))
            } else {
                power.over(&self.digits, bits)
            };
            bits *= 2;
            let Some((found, rest)) = found else {
                continue;
            };
            let exponent = found.exponent + self.exponent + places;
            let low = whole(&found.low, exponent, rest || found.width != 0);
            if found.width == 0 {
                return low;
            }
            let last = found.low.add(&(found.width - 1).into());
            if whole(&last, exponent, true) == low {
                return low;
            }
        }
    }

    /// The first COUNT decimal digits of a finite number, the last one rounded, and the power
    /// of ten that the first one counts.
    pub fn digits(&self, count: usize, round: Round) -> (Vec<u8>, i64) {
        if self.class != Class::Finite {
            return (vec![b'0'; count], 0);
        }
        let bits = self.digits.bits();
        let below = bits.saturating_sub(64);
        let lead = self.digits.shr(below).to_u64().unwrap_or(1) as f64;
        let size = lead.log10() + (self.exponent + below as i64) as f64 * std::f64::consts::LOG10_2;
        // This is never too large, or the last digit would be rounded at another place, and at
        // most one too small.
        let mut power = (size - 1e-6).floor() as i64;
        loop {
            let digits = self.scaled(count as i64 - 1 - power, round).to_decimal();
            if digits.len() <= count {
                return (digits, power);
            }
            power += 1;
        }
    }
}
