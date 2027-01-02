//! Signed fixed-point arithmetic. Scale counts decimal places, including
//! trailing zeroes. Operations follow POSIX bc (Expressions) and the GNU
//! bc manual (Expressions, Basic Elements). Truncation discards low digits before applying the sign.
#![forbid(unsafe_code)]
mod burst;
mod decimal;
mod elementary;
mod factor;
mod float;
mod modulus;
mod nat;
mod natural;
mod quad;
mod radix;
pub mod special;
#[cfg(test)]
mod tests;
mod transform;
mod word;

pub use float::{Context, Float, Round};
use nat::Nat;
pub use natural::Natural;
pub use quad::Quad;
pub use word::word_factors;
use std::borrow::Cow;
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidNumber,
    InvalidBase,
    DivisionByZero,
    NegativeRoot,
    NotNatural,
    ScaleOverflow,
}

#[derive(Debug, Clone, Default)]
pub struct Number {
    negative: bool,
    mag: Nat,
    scale: usize,
}

impl Number {
    fn new(negative: bool, mag: Nat, scale: usize) -> Self {
        Self {
            negative: negative && !mag.zero(),
            mag,
            scale,
        }
    }
    /// The integer part, if it fits.
    pub fn to_i64(&self) -> Option<i64> {
        let n = i128::from(self.mag.drop_digits(self.scale).to_u64()?);
        i64::try_from(if self.negative { -n } else { n }).ok()
    }
    pub fn scale(&self) -> usize {
        self.scale
    }
    pub fn is_zero(&self) -> bool {
        self.mag.zero()
    }
    pub fn is_negative(&self) -> bool {
        self.negative
    }

    /// Pad or truncate to exactly this many places.
    pub fn rescale(&self, scale: usize) -> Self {
        let mag = if scale >= self.scale {
            self.mag.shift(scale - self.scale)
        } else {
            self.mag.drop_digits(self.scale - scale)
        };
        Self::new(self.negative, mag, scale)
    }
    /// Both coefficients at the larger scale. Only the one that changes is copied.
    fn aligned<'a>(&'a self, b: &'a Self) -> (Cow<'a, Nat>, Cow<'a, Nat>, usize) {
        let scale = self.scale.max(b.scale);
        let at = |n: &'a Self| match scale - n.scale {
            0 => Cow::Borrowed(&n.mag),
            places => Cow::Owned(n.mag.shift(places)),
        };
        (at(self), at(b), scale)
    }
    fn combine(&self, b: &Self, subtract: bool) -> Self {
        let (x, y, scale) = self.aligned(b);
        let sign = b.negative ^ subtract;
        if self.negative == sign {
            Self::new(sign, x.add(&y), scale)
        } else if x >= y {
            Self::new(self.negative, x.sub(&y), scale)
        } else {
            Self::new(sign, y.sub(&x), scale)
        }
    }
    pub fn add(&self, b: &Self) -> Self {
        self.combine(b, false)
    }
    pub fn sub(&self, b: &Self) -> Self {
        self.combine(b, true)
    }

    /// bc multiplication retains at least the larger operand scale.
    pub fn mul(&self, b: &Self, scale: usize) -> Self {
        let full = self.scale + b.scale;
        let keep = full.min(scale.max(self.scale).max(b.scale));
        Self::new(
            self.negative ^ b.negative,
            self.mag.mul(&b.mag).drop_digits(full - keep),
            keep,
        )
    }

    /// Compute both outputs before discarding any remainder digits.
    /// The identity a = q*b + r holds with an exact product.
    pub fn div_rem(&self, b: &Self, scale: usize) -> Result<(Self, Self), Error> {
        if b.is_zero() {
            return Err(Error::DivisionByZero);
        }
        let product = scale.checked_add(b.scale).ok_or(Error::ScaleOverflow)?;
        let common = product.max(self.scale);
        let (q, r) = self
            .mag
            .shift(common - self.scale)
            .div_rem(&b.mag.shift(common - product));
        Ok((
            Self::new(self.negative ^ b.negative, q, scale),
            Self::new(self.negative, r, common),
        ))
    }
    pub fn div(&self, b: &Self, scale: usize) -> Result<Self, Error> {
        Ok(self.div_rem(b, scale)?.0)
    }
    pub fn rem(&self, b: &Self, scale: usize) -> Result<Self, Error> {
        Ok(self.div_rem(b, scale)?.1)
    }

    /// Carry intermediate places through squaring, including when
    /// computing the denominator of a reciprocal.
    pub fn pow(&self, exponent: i64, scale: usize) -> Result<Self, Error> {
        let count = usize::try_from(exponent.unsigned_abs()).map_err(|_| Error::ScaleOverflow)?;
        let full = self.scale.checked_mul(count).ok_or(Error::ScaleOverflow)?;
        let exact = Self::new(self.negative && count % 2 != 0, self.mag.pow(count), full);
        if exponent < 0 {
            Self::new(false, Nat::small(1), 0).div(&exact, scale)
        } else {
            // A power cut to zero keeps its sign, unlike a product or a quotient, and
            // compares below zero. The bc manual leaves this out; bc 1.07.1 prints -0.
            let cut = exact.rescale(full.min(scale.max(self.scale)));
            Ok(Self {
                negative: exact.negative,
                ..cut
            })
        }
    }
    pub fn sqrt(&self, scale: usize) -> Result<Self, Error> {
        if self.negative {
            return Err(Error::NegativeRoot);
        }
        // GNU bc returns integer roots for zero and one at any scale.
        if self.is_zero() {
            return Ok(Self::default());
        }
        let one = Self::new(false, Nat::small(1), 0);
        if self == &one {
            return Ok(one);
        }
        let keep = scale.max(self.scale);
        let places = keep
            .checked_add(keep - self.scale)
            .ok_or(Error::ScaleOverflow)?;
        Ok(Self::new(false, self.mag.shift(places).sqrt(), keep))
    }
}

impl From<u64> for Number {
    fn from(n: u64) -> Self {
        Self::new(false, Nat::small(n), 0)
    }
}

impl Ord for Number {
    fn cmp(&self, b: &Self) -> Ordering {
        if self.negative != b.negative {
            return b.negative.cmp(&self.negative);
        }
        let (x, y, _) = self.aligned(b);
        if self.negative {
            y.cmp(&x)
        } else {
            x.cmp(&y)
        }
    }
}
impl PartialOrd for Number {
    fn partial_cmp(&self, b: &Self) -> Option<Ordering> {
        Some(self.cmp(b))
    }
}
impl PartialEq for Number {
    fn eq(&self, b: &Self) -> bool {
        self.cmp(b) == Ordering::Equal
    }
}
impl Eq for Number {}
