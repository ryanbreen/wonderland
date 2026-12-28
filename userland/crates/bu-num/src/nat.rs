//! Unsigned integers in base 10^9, least significant limb first.
//! An empty vector represents 0. Otherwise the last limb is nonzero.
//! A decimal base keeps the shifts by powers of ten, which a scale needs, cheap and exact.
use std::cmp::Ordering;

/// Decimal digits in one limb, and the base.
const DIGITS: usize = 9;
pub(super) const BASE: u32 = 1_000_000_000;
const WIDE: u64 = BASE as u64;
/// Products of two limbs that fit in a u64 beside a normalized limb.
const ROWS: usize = 16;
/// Limbs from which three half products take less time than four.
const KARATSUBA: usize = 48;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Nat(Vec<u32>);

impl Ord for Nat {
    fn cmp(&self, b: &Self) -> Ordering {
        self.0
            .len()
            .cmp(&b.0.len())
            .then_with(|| self.0.iter().rev().cmp(b.0.iter().rev()))
    }
}
impl PartialOrd for Nat {
    fn partial_cmp(&self, b: &Self) -> Option<Ordering> {
        Some(self.cmp(b))
    }
}

fn ten(places: usize) -> u32 {
    10u32.pow(places as u32)
}
fn trim(limbs: &mut Vec<u32>) {
    while limbs.last() == Some(&0) {
        limbs.pop();
    }
}
/// Add into the low end of a sum that has room for the carry.
fn add_to(sum: &mut [u32], b: &[u32]) {
    let mut carry = 0;
    let (low, high) = sum.split_at_mut(b.len());
    for (s, &d) in low.iter_mut().zip(b) {
        let t = *s + d + carry;
        carry = u32::from(t >= BASE);
        *s = t - carry * BASE;
    }
    for s in high {
        if carry == 0 {
            break;
        }
        *s += 1;
        carry = u32::from(*s == BASE);
        *s -= carry * BASE;
    }
}
/// Subtract a number that is not larger.
fn sub_from(rest: &mut [u32], b: &[u32]) {
    let mut borrow = 0;
    let (low, high) = rest.split_at_mut(b.len());
    for (r, &d) in low.iter_mut().zip(b) {
        let t = BASE + *r - d - borrow;
        borrow = u32::from(t < BASE);
        *r = t - (1 - borrow) * BASE;
    }
    for r in high {
        if borrow == 0 {
            break;
        }
        borrow = u32::from(*r == 0);
        *r = if borrow == 1 { BASE - 1 } else { *r - 1 };
    }
}

impl Nat {
    pub fn from_limbs(mut limbs: Vec<u32>) -> Self {
        trim(&mut limbs);
        Self(limbs)
    }
    pub fn as_limbs(&self) -> &[u32] {
        &self.0
    }
    /// From decimal digits, least significant first.
    pub fn new(digits: &[u8]) -> Self {
        let limb = |d: &[u8]| d.iter().rev().fold(0, |v, &x| v * 10 + u32::from(x));
        Self::from_limbs(digits.chunks(DIGITS).map(limb).collect())
    }
    /// From decimal digits, among which can be a point. Other bytes make it none.
    pub fn read(text: &[u8]) -> Option<Self> {
        let mut limbs = Vec::with_capacity(text.len() / DIGITS + 1);
        let (mut limb, mut unit) = (0, 1);
        for &b in text.iter().rev() {
            let digit = b.wrapping_sub(b'0');
            if digit > 9 {
                if b == b'.' {
                    continue;
                }
                return None;
            }
            limb += u32::from(digit) * unit;
            unit *= 10;
            if unit == BASE {
                limbs.push(limb);
                (limb, unit) = (0, 1);
            }
        }
        limbs.push(limb);
        Some(Self::from_limbs(limbs))
    }
    /// Append the decimal digits, and none for zero.
    pub fn write(&self, out: &mut String) {
        for (i, &limb) in self.0.iter().rev().enumerate() {
            let mut digits = [b'0'; DIGITS];
            let (mut rest, mut start) = (limb, DIGITS);
            while rest != 0 {
                start -= 1;
                digits[start] += (rest % 10) as u8;
                rest /= 10;
            }
            let start = if i == 0 { start } else { 0 };
            out.push_str(std::str::from_utf8(&digits[start..]).unwrap());
        }
    }
    pub fn small(mut value: u64) -> Self {
        let mut limbs = Vec::new();
        while value != 0 {
            limbs.push((value % WIDE) as u32);
            value /= WIDE;
        }
        Self(limbs)
    }
    pub fn to_u64(&self) -> Option<u64> {
        let add = |v: u64, &d: &u32| v.checked_mul(WIDE)?.checked_add(d.into());
        self.0.iter().rev().try_fold(0, add)
    }
    pub fn zero(&self) -> bool {
        self.0.is_empty()
    }
    /// The number of decimal digits, and none for zero.
    pub fn len(&self) -> usize {
        self.0.last().map_or(0, |&top| {
            (self.0.len() - 1) * DIGITS + top.ilog10() as usize + 1
        })
    }
    /// The decimal digit at a place, counted from the units.
    pub fn digit(&self, place: usize) -> u8 {
        let limb = self.0.get(place / DIGITS).copied().unwrap_or(0);
        (limb / ten(place % DIGITS) % 10) as u8
    }

    /// Multiply and accumulate one input digit.
    pub fn step(&mut self, base: u32, digit: u32) {
        let mut carry = u64::from(digit);
        for d in &mut self.0 {
            carry += u64::from(*d) * u64::from(base);
            *d = (carry % WIDE) as u32;
            carry /= WIDE;
        }
        while carry != 0 {
            self.0.push((carry % WIDE) as u32);
            carry /= WIDE;
        }
    }
    pub fn shift(&self, places: usize) -> Self {
        if self.zero() || places == 0 {
            return self.clone();
        }
        let mut limbs = vec![0; places / DIGITS];
        limbs.reserve(self.0.len() + 1);
        limbs.extend_from_slice(&self.0);
        let part = places % DIGITS;
        if part != 0 {
            let (up, down) = (ten(part), ten(DIGITS - part));
            let mut carry = 0;
            for d in &mut limbs[places / DIGITS..] {
                let high = *d / down;
                *d = *d % down * up + carry;
                carry = high;
            }
            limbs.push(carry);
        }
        Self::from_limbs(limbs)
    }
    pub fn drop_digits(&self, places: usize) -> Self {
        let mut limbs = self.0.get(places / DIGITS..).unwrap_or_default().to_vec();
        let part = places % DIGITS;
        if part != 0 {
            let (down, up) = (ten(part), ten(DIGITS - part));
            let mut carry = 0;
            for d in limbs.iter_mut().rev() {
                let low = *d % down;
                *d = *d / down + carry * up;
                carry = low;
            }
        }
        Self::from_limbs(limbs)
    }
    /// The digits below a place.
    pub fn low_digits(&self, places: usize) -> Self {
        let mut limbs = self.0.clone();
        limbs.truncate(places.div_ceil(DIGITS));
        if let (part @ 1.., Some(top)) = (places % DIGITS, limbs.get_mut(places / DIGITS)) {
            *top %= ten(part);
        }
        Self::from_limbs(limbs)
    }
    pub fn add(&self, b: &Self) -> Self {
        let (long, short) = if self.0.len() < b.0.len() {
            (b, self)
        } else {
            (self, b)
        };
        let mut sum = Vec::with_capacity(long.0.len() + 1);
        sum.extend_from_slice(&long.0);
        sum.push(0);
        add_to(&mut sum, &short.0);
        Self::from_limbs(sum)
    }
    pub fn sub(&self, b: &Self) -> Self {
        debug_assert!(self >= b);
        let mut rest = self.0.clone();
        sub_from(&mut rest, &b.0);
        Self::from_limbs(rest)
    }
    /// The product of each limb pair, column by column. Carries wait until ROWS rows are in.
    fn rows(&self, b: &Self) -> Self {
        let mut sums = vec![0u64; self.0.len() + b.0.len()];
        for (block, rows) in self.0.chunks(ROWS).enumerate() {
            let start = block * ROWS;
            for (i, &a) in rows.iter().enumerate() {
                let a = u64::from(a);
                // At most ROWS products below 10^18, and what was here below 10^9: no overflow.
                for (sum, &d) in sums[start + i..].iter_mut().zip(&b.0) {
                    *sum = sum.wrapping_add(a.wrapping_mul(u64::from(d)));
                }
            }
            let mut carry = 0;
            for sum in &mut sums[start..start + rows.len() + b.0.len()] {
                // A column holds 16 (10^9 - 1)^2 and two small terms at most.
                let t = *sum + carry;
                *sum = t % WIDE;
                carry = t / WIDE;
            }
        }
        Self::from_limbs(sums.into_iter().map(|d| d as u32).collect())
    }
    pub fn mul(&self, b: &Self) -> Self {
        let (short, long) = if self.0.len() < b.0.len() {
            (self, b)
        } else {
            (b, self)
        };
        if short.0.len() < KARATSUBA {
            return short.rows(long);
        }
        let k = long.0.len().div_ceil(2);
        let split = |n: &Self| (Self::from_limbs(n.0[..k].to_vec()), Self(n.0[k..].to_vec()));
        let mut product = vec![0; short.0.len() + long.0.len() + 1];
        let (b0, b1) = split(long);
        // A zero high half on the shorter side leaves just two products.
        if short.0.len() <= k {
            add_to(&mut product, &b0.mul(short).0);
            add_to(&mut product[k..], &b1.mul(short).0);
            return Self::from_limbs(product);
        }
        // Karatsuba: recover both cross products with one multiplication.
        let (a0, a1) = split(short);
        let low = a0.mul(&b0);
        let high = a1.mul(&b1);
        let cross = a0.add(&a1).mul(&b0.add(&b1)).sub(&low).sub(&high);
        add_to(&mut product, &low.0);
        add_to(&mut product[k..], &cross.0);
        add_to(&mut product[2 * k..], &high.0);
        Self::from_limbs(product)
    }
    pub fn pow(&self, mut exponent: usize) -> Self {
        let mut power = self.clone();
        let mut product = Self::small(1);
        while exponent != 0 {
            if exponent % 2 == 1 {
                product = product.mul(&power);
            }
            exponent /= 2;
            if exponent != 0 {
                power = power.mul(&power);
            }
        }
        product
    }
    pub fn div_small(&mut self, d: u32) -> u32 {
        let d = u64::from(d);
        let mut r = 0;
        for x in self.0.iter_mut().rev() {
            r = r * WIDE + u64::from(*x);
            *x = (r / d) as u32;
            r %= d;
        }
        trim(&mut self.0);
        r as u32
    }
    /// Long division, one limb of the quotient at a time (Knuth, The Art of Computer
    /// Programming, volume 2, section 4.3.1, algorithm D).
    pub fn div_rem(&self, d: &Self) -> (Self, Self) {
        assert!(!d.zero());
        if self < d {
            return (Self::default(), self.clone());
        }
        if let [d] = d.0[..] {
            let mut q = self.clone();
            let r = q.div_small(d);
            return (q, Self::small(r.into()));
        }
        // With a first divisor limb of at least BASE / 2 an estimate is at most two too large.
        let n = d.0.len();
        let scale = BASE / (d.0[n - 1] + 1);
        let (mut r, mut v) = (self.clone(), d.clone());
        r.step(scale, 0);
        v.step(scale, 0);
        r.0.resize(self.0.len() + 1, 0);
        let (first, second) = (u64::from(v.0[n - 1]), u64::from(v.0[n - 2]));
        let mut q = vec![0; self.0.len() + 1 - n];
        for (j, digit) in q.iter_mut().enumerate().rev() {
            let part = &mut r.0[j..=j + n];
            let top = u64::from(part[n]) * WIDE + u64::from(part[n - 1]);
            let (mut guess, mut rest) = (top / first, top % first);
            while guess == WIDE || guess * second > rest * WIDE + u64::from(part[n - 2]) {
                guess -= 1;
                rest += first;
                if rest >= WIDE {
                    break;
                }
            }
            // Subtract guess * v. The borrow stays below BASE + 1.
            let mut borrow = 0;
            for (x, &d) in part.iter_mut().zip(&v.0) {
                let t = guess * u64::from(d) + borrow;
                let low = (t % WIDE) as u32;
                borrow = t / WIDE + u64::from(*x < low);
                *x = if *x < low { *x + BASE - low } else { *x - low };
            }
            if u64::from(part[n]) < borrow {
                guess -= 1;
                part[n] = 0;
                // The carry out of the sum cancels the borrow that is left.
                let mut carry = 0;
                for (x, &d) in part.iter_mut().zip(&v.0) {
                    let t = *x + d + carry;
                    carry = u32::from(t >= BASE);
                    *x = t - carry * BASE;
                }
            } else {
                part[n] -= borrow as u32;
            }
            *digit = guess as u32;
        }
        let mut r = Self::from_limbs(r.0);
        r.div_small(scale);
        (Self::from_limbs(q), r)
    }
    pub fn sqrt(&self) -> Self {
        if self.zero() {
            return Self::default();
        }
        // Integer Newton iteration from a strict upper bound, which the first digits
        // give. At the floor the next iterate can increase by one for a near-square.
        let places = self.len().saturating_sub(16).next_multiple_of(2);
        let top = self.drop_digits(places);
        let root = (top.to_u64().unwrap() as f64).sqrt() as u64 + 2;
        let mut x = Self::small(root).shift(places / 2);
        loop {
            let mut next = x.add(&self.div_rem(&x).0);
            next.div_small(2);
            if next >= x {
                return x;
            }
            x = next;
        }
    }
}
