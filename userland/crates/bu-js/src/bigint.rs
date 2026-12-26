//! Big integers: a sign and a natural number. The bits of a negative one are those of its
//! two's complement, without end (section 6.1.6.2).
use crate::natural::Natural;
use std::cmp::Ordering;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BigInt {
    /// Never set for zero.
    neg: bool,
    mag: Natural,
}
/// The most bits that a result may have.
pub const MOST_BITS: usize = 1 << 30;

fn one() -> Natural {
    1u64.into()
}

impl BigInt {
    pub fn new(neg: bool, mag: Natural) -> Self {
        Self {
            neg: neg && !mag.is_zero(),
            mag,
        }
    }
    pub fn from_i64(n: i64) -> Self {
        Self::new(n < 0, n.unsigned_abs().into())
    }
    pub fn from_u64(n: u64) -> Self {
        Self::new(false, n.into())
    }
    /// The number that a double without a fraction stands for.
    pub fn from_f64(n: f64) -> Self {
        let bits = n.abs().to_bits();
        let exponent = (bits >> 52) as usize;
        if exponent == 0 {
            return Self::default();
        }
        let part = Natural::from(bits & ((1 << 52) - 1) | 1 << 52);
        let mag = if exponent >= 1075 {
            part.shl(exponent - 1075)
        } else {
            part.shr(1075 - exponent)
        };
        Self::new(n < 0., mag)
    }
    /// The nearest double, and of two the even one.
    pub fn to_f64(&self) -> f64 {
        let bits = self.mag.bits();
        let n = if bits <= 64 {
            self.mag.to_u64().unwrap_or(0) as f64
        } else if bits > 1024 {
            f64::INFINITY
        } else {
            // Keep 64 bits, and let the lowest say whether anything is below them.
            let shift = bits - 64;
            let mut top = self.mag.shr(shift).to_u64().unwrap_or(0);
            top |= u64::from(self.mag.trailing_zeros() < shift);
            top as f64 * 2f64.powi(shift as i32)
        };
        if self.neg {
            -n
        } else {
            n
        }
    }
    pub fn size(&self) -> usize {
        self.mag.limbs().len() * 8
    }
    pub fn bits(&self) -> usize {
        self.mag.bits()
    }
    pub fn is_zero(&self) -> bool {
        self.mag.is_zero()
    }
    pub fn is_negative(&self) -> bool {
        self.neg
    }
    pub fn magnitude(&self) -> &Natural {
        &self.mag
    }
    pub fn negated(&self) -> Self {
        Self::new(!self.neg, self.mag.clone())
    }
    pub fn add(&self, b: &Self) -> Self {
        if self.neg == b.neg {
            return Self::new(self.neg, self.mag.add(&b.mag));
        }
        match self.mag.cmp(&b.mag) {
            Ordering::Less => Self::new(b.neg, b.mag.sub(&self.mag)),
            _ => Self::new(self.neg, self.mag.sub(&b.mag)),
        }
    }
    pub fn sub(&self, b: &Self) -> Self {
        self.add(&b.negated())
    }
    pub fn mul(&self, b: &Self) -> Self {
        Self::new(self.neg != b.neg, self.mag.mul(&b.mag))
    }
    /// The quotient toward zero, and the rest. The divisor is not zero.
    pub fn div_rem(&self, b: &Self) -> (Self, Self) {
        let (q, r) = self.mag.div_rem(&b.mag);
        (Self::new(self.neg != b.neg, q), Self::new(self.neg, r))
    }
    pub fn pow(&self, exponent: usize) -> Self {
        Self::new(self.neg && exponent % 2 == 1, self.mag.pow(exponent))
    }
    pub fn shl(&self, n: usize) -> Self {
        Self::new(self.neg, self.mag.shl(n))
    }
    /// Toward minus infinity.
    pub fn shr(&self, n: usize) -> Self {
        let q = self.mag.shr(n);
        if self.neg && self.mag.trailing_zeros() < n {
            return Self::new(true, q.add(&one()));
        }
        Self::new(self.neg, q)
    }
    /// The number with these limbs of the two's complement, `count` of them.
    fn limbs(&self, count: usize) -> Natural {
        if !self.neg {
            return self.mag.clone();
        }
        Natural::power_of_two(count * 64).sub(&self.mag)
    }
    pub fn bitwise(&self, b: &Self, f: impl Fn(u64, u64) -> u64) -> Self {
        let count = self.mag.limbs().len().max(b.mag.limbs().len()) + 1;
        let out = self.limbs(count).combine(&b.limbs(count), f);
        if out.bit(count * 64 - 1) {
            return Self::new(true, Natural::power_of_two(count * 64).sub(&out));
        }
        Self::new(false, out)
    }
    pub fn not(&self) -> Self {
        self.negated().sub(&Self::from_u64(1))
    }
    /// The lowest bits, as a number without a sign.
    pub fn as_uint(&self, bits: usize) -> Self {
        if !self.neg {
            return Self::new(false, self.mag.low_bits(bits));
        }
        let low = self.mag.low_bits(bits);
        if low.is_zero() {
            return Self::default();
        }
        Self::new(false, Natural::power_of_two(bits).sub(&low))
    }
    pub fn as_int(&self, bits: usize) -> Self {
        if bits == 0 {
            return Self::default();
        }
        // A number that has room keeps its value, and needs no power of two.
        if self.mag.bits() < bits {
            return self.clone();
        }
        let low = self.as_uint(bits);
        if low.mag.bit(bits - 1) {
            return Self::new(true, Natural::power_of_two(bits).sub(&low.mag));
        }
        low
    }
    pub fn to_u64(&self) -> u64 {
        self.as_uint(64).mag.to_u64().unwrap_or(0)
    }
    /// Digits of a base from 2 to 36, or None when there is another character. No digits
    /// are zero.
    pub fn parse(digits: &[u8], base: u32) -> Option<Self> {
        if !digits.iter().all(|d| char::from(*d).is_digit(base)) {
            return None;
        }
        let mag = match base {
            10 => Natural::from_decimal(digits),
            2 | 8 | 16 => Natural::from_based(digits, base.ilog2() as usize),
            _ => {
                let mut n = Natural::default();
                for d in digits {
                    let d = char::from(*d).to_digit(base)?;
                    n = n.mul_small(base.into()).add(&u64::from(d).into());
                }
                n
            }
        };
        Some(Self::new(false, mag))
    }
    pub fn to_text(&self, base: u32) -> String {
        let digits = match base {
            10 => self.mag.to_decimal(),
            2 | 4 | 8 | 16 => self.mag.to_based(base.ilog2() as usize),
            _ => {
                // As many digits at once as fit a limb.
                let mut unit = u64::from(base);
                let mut places = 1;
                while let Some(more) = unit.checked_mul(base.into()) {
                    unit = more;
                    places += 1;
                }
                let mut out = vec![];
                let mut rest = self.mag.clone();
                while !rest.is_zero() {
                    let (q, mut r) = rest.div_small(unit);
                    rest = q;
                    for _ in 0..places {
                        let d = char::from_digit((r % u64::from(base)) as u32, base);
                        out.push(d.unwrap_or('0') as u8);
                        r /= u64::from(base);
                    }
                }
                while out.last() == Some(&b'0') {
                    out.pop();
                }
                if out.is_empty() {
                    out.push(b'0');
                }
                out.reverse();
                out
            }
        };
        let digits = String::from_utf8_lossy(&digits);
        format!("{}{digits}", if self.neg { "-" } else { "" })
    }
    /// How it stands to a double that is not NaN.
    pub fn compare_f64(&self, n: f64) -> Ordering {
        if n.is_infinite() {
            return if n > 0. {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let floor = n.floor();
        let order = self.cmp(&Self::from_f64(floor));
        if order == Ordering::Equal && n > floor {
            return Ordering::Less;
        }
        order
    }
}
impl Ord for BigInt {
    fn cmp(&self, b: &Self) -> Ordering {
        match (self.neg, b.neg) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => self.mag.cmp(&b.mag),
            (true, true) => b.mag.cmp(&self.mag),
        }
    }
}
impl PartialOrd for BigInt {
    fn partial_cmp(&self, b: &Self) -> Option<Ordering> {
        Some(self.cmp(b))
    }
}
