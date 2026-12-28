//! Whole numbers from zero in base 2^64, the lowest limb first, without zeros at the end.
//! Their size is bounded by whoever makes them, not here.
use super::transform;
use bu_sys::products::add_four_products;
use std::cmp::Ordering;

/// Limbs from which three products of half the size take less time than four, and for a square,
/// of which the rows take half as many products.
const KARATSUBA: usize = 96;
const KARATSUBA_SQUARE: usize = 128;
/// Limbs of the shorter factor from which transforms take less time.
const TRANSFORM: usize = if cfg!(target_arch = "x86_64") {
    1400
} else {
    700
};
/// Limbs of a divisor and of a quotient from which halves of them take less time.
const HALVES: usize = 80;
/// Limbs of a divisor from which its inverse takes less time.
const INVERSE: usize = 800;
/// Limbs up to which digits come from one division after another.
const DIGITS: usize = 40;
/// The digits that one limb holds, and their number.
const TEN: u64 = 10_000_000_000_000_000_000;
const PLACES: usize = 19;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Natural(Vec<u64>);

impl From<u64> for Natural {
    fn from(n: u64) -> Self {
        Self(if n == 0 { Vec::new() } else { vec![n] })
    }
}
impl From<u128> for Natural {
    fn from(n: u128) -> Self {
        Self::new(vec![n as u64, (n >> 64) as u64])
    }
}
impl Ord for Natural {
    fn cmp(&self, b: &Self) -> Ordering {
        let size = self.0.len().cmp(&b.0.len());
        size.then_with(|| self.0.iter().rev().cmp(b.0.iter().rev()))
    }
}
impl PartialOrd for Natural {
    fn partial_cmp(&self, b: &Self) -> Option<Ordering> {
        Some(self.cmp(b))
    }
}

/// Add B and a carry to A, and give the carry.
fn add_to(a: &mut [u64], b: &[u64]) -> bool {
    let mut carry = false;
    let (low, high) = a.split_at_mut(b.len());
    for (x, &y) in low.iter_mut().zip(b) {
        let (sum, first) = x.overflowing_add(y);
        let (sum, second) = sum.overflowing_add(carry.into());
        *x = sum;
        carry = first | second;
    }
    for x in high {
        if !carry {
            break;
        }
        (*x, carry) = x.overflowing_add(1);
    }
    carry
}
/// Take B from A, and give the borrow.
fn sub_from(a: &mut [u64], b: &[u64]) -> bool {
    let mut borrow = false;
    let (low, high) = a.split_at_mut(b.len());
    for (x, &y) in low.iter_mut().zip(b) {
        let (rest, first) = x.overflowing_sub(y);
        let (rest, second) = rest.overflowing_sub(borrow.into());
        *x = rest;
        borrow = first | second;
    }
    for x in high {
        if !borrow {
            break;
        }
        (*x, borrow) = x.overflowing_sub(1);
    }
    borrow
}
/// Add B * M to A, which is as long, and give the limb that is over.
fn add_product(a: &mut [u64], b: &[u64], m: u64) -> u64 {
    let mut carry = 0;
    for (x, &y) in a.iter_mut().zip(b) {
        // (2^64 - 1)^2 + 2 (2^64 - 1) is the largest number of 128 bits.
        let sum = (u128::from(y) * u128::from(m))
            .wrapping_add(u128::from(*x))
            .wrapping_add(carry);
        *x = sum as u64;
        carry = sum >> 64;
    }
    carry as u64
}
/// Take B * M from A, which is as long, and give the limb that is missing.
fn sub_product(a: &mut [u64], b: &[u64], m: u64) -> u64 {
    let mut carry = 0u64;
    for (x, &y) in a.iter_mut().zip(b) {
        let product = (u128::from(y) * u128::from(m)).wrapping_add(carry.into());
        let (rest, borrow) = x.overflowing_sub(product as u64);
        *x = rest;
        carry = ((product >> 64) as u64).wrapping_add(borrow.into());
    }
    carry
}

/// A divisor of one limb with its highest bit set, and floor((2^128 - 1) / D) - 2^64, as in
/// Möller and Granlund, "Improved division by invariant integers" (2011).
#[derive(Clone, Copy)]
struct Divisor {
    d: u64,
    inverse: u64,
}
impl Divisor {
    fn new(d: u64) -> Self {
        let inverse = (u128::MAX / u128::from(d)) as u64;
        Self { d, inverse }
    }
    /// The quotient and the rest of HIGH * 2^64 + LOW, if HIGH is less than the divisor.
    #[inline(always)]
    fn divide(self, high: u64, low: u64) -> (u64, u64) {
        let guess = (u128::from(self.inverse) * u128::from(high))
            .wrapping_add(u128::from(high) << 64 | u128::from(low));
        let mut q = ((guess >> 64) as u64).wrapping_add(1);
        let mut r = low.wrapping_sub(q.wrapping_mul(self.d));
        if r > guess as u64 {
            q = q.wrapping_sub(1);
            r = r.wrapping_add(self.d);
        }
        if r >= self.d {
            q = q.wrapping_add(1);
            r = r.wrapping_sub(self.d);
        }
        (q, r)
    }
}

/// The products of all pairs of limbs. OUT has their sum of lengths, and is zero.
fn multiply_rows(out: &mut [u64], a: &[u64], b: &[u64]) {
    let (fours, rest) = a.as_chunks::<4>();
    for (i, m) in fours.iter().enumerate() {
        let (row, rest) = out[4 * i..].split_at_mut(b.len());
        rest[..4].copy_from_slice(&add_four_products(row, b, m));
    }
    for (i, &m) in (4 * fours.len()..).zip(rest) {
        let (row, rest) = out[i..].split_at_mut(b.len());
        rest[0] = add_product(row, b, m);
    }
}
/// The square takes half as many products.
fn square_rows(out: &mut [u64], a: &[u64]) {
    let (fours, _) = a.as_chunks::<4>();
    for (i, m) in fours.iter().enumerate() {
        let b = &a[4 * i + 4..];
        let (row, rest) = out[8 * i + 4..].split_at_mut(b.len());
        rest[..4].copy_from_slice(&add_four_products(row, b, m));
        // The products of the four with each other.
        let mut inner = [0; 6];
        for k in 0..3 {
            let (row, rest) = inner[2 * k..].split_at_mut(3 - k);
            let carry = add_product(row, &m[k + 1..], m[k]);
            if let Some(x) = rest.first_mut() {
                *x = carry;
            }
        }
        add_to(&mut out[8 * i + 1..], &inner);
    }
    for i in 4 * fours.len()..a.len() {
        let b = &a[i + 1..];
        let (row, rest) = out[2 * i + 1..].split_at_mut(b.len());
        rest[0] = add_product(row, b, a[i]);
    }
    let (mut carry, mut top) = (0u64, 0);
    for (pair, &m) in out.chunks_exact_mut(2).zip(a) {
        let square = u128::from(m) * u128::from(m);
        let double = u128::from(pair[1]) << 64 | u128::from(pair[0]);
        let (sum, over) = (double << 1 | top).overflowing_add(square);
        let (sum, more) = sum.overflowing_add(carry.into());
        top = double >> 127;
        carry = u64::from(over) + u64::from(more);
        (pair[0], pair[1]) = (sum as u64, (sum >> 64) as u64);
    }
}
/// Set OUT, which has the sum of the lengths of A and B, to their product, or to the square
/// of A if they are the same.
fn multiply(out: &mut [u64], a: &[u64], b: &[u64]) {
    let same = std::ptr::eq(a, b);
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    let least = if same { KARATSUBA_SQUARE } else { KARATSUBA };
    if short.len() < least {
        out.fill(0);
        if same {
            square_rows(out, a);
        } else if !short.is_empty() {
            multiply_rows(out, short, long);
        }
        return;
    }
    if short.len() >= TRANSFORM {
        // The transform of a long factor must not be mostly for the zeros of the short one.
        if long.len() <= 4 * short.len() {
            let mut limbs = out.iter_mut();
            let mut carry = 0u128;
            transform::convolve(a, (!same).then_some(b), |[low, middle, high]| {
                let sum = u128::from(low) + u128::from(carry as u64);
                if let Some(limb) = limbs.next() {
                    *limb = sum as u64;
                }
                carry = (carry >> 64) + (sum >> 64) + (u128::from(high) << 64 | u128::from(middle));
            });
            if let Some(limb) = limbs.next() {
                *limb = carry as u64;
            }
            return;
        }
    }
    let half = long.len().div_ceil(2);
    if short.len() <= half {
        // Pieces of the long factor that are as long as the short one.
        out.fill(0);
        let mut product = vec![0; 2 * short.len()];
        for (i, piece) in long.chunks(short.len()).enumerate() {
            let product = &mut product[..piece.len() + short.len()];
            multiply(product, piece, short);
            add_to(&mut out[i * short.len()..], product);
        }
        return;
    }
    // Karatsuba and Ofman, 1962: the difference of the halves gives the middle.
    let (a0, a1) = a.split_at(half);
    let (b0, b1) = b.split_at(half);
    let difference = |low: &[u64], high: &[u64]| {
        let mut rest = low.to_vec();
        let negative = sub_from(&mut rest, high);
        if negative {
            let mut one = true;
            for x in &mut rest {
                (*x, one) = (!*x).overflowing_add(one.into());
            }
        }
        (rest, negative)
    };
    let mut middle = vec![0; 2 * half + 1];
    let (x, negative) = difference(a0, a1);
    let opposite = if same {
        multiply(&mut middle[..2 * half], &x, &x);
        false
    } else {
        let (y, other) = difference(b0, b1);
        multiply(&mut middle[..2 * half], &x, &y);
        negative != other
    };
    let (low, high) = out.split_at_mut(2 * half);
    multiply(low, a0, b0);
    multiply(high, a1, b1);
    // a0 b1 + a1 b0 = a0 b0 + a1 b1 - (a0 - a1) (b0 - b1)
    let mut sum = low.to_vec();
    sum.push(0);
    add_to(&mut sum, high);
    if opposite {
        add_to(&mut sum, &middle);
    } else {
        sub_from(&mut sum, &middle);
    }
    let used = sum.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
    add_to(&mut out[half..], &sum[..used]);
}

/// A divisor of many limbs and its inverse.
struct Reciprocal {
    /// The divisor, multiplied by a power of two that sets its highest bit.
    d: Natural,
    shift: usize,
    inverse: Natural,
}
impl Reciprocal {
    fn new(d: &Natural) -> Self {
        let shift = d.0.last().map_or(0, |x| x.leading_zeros()) as usize;
        let d = d.shl(shift);
        let inverse = d.invert();
        Self { d, shift, inverse }
    }
    /// The quotient and the rest of A, which has less than twice the limbs of the divisor or
    /// is less than the divisor followed by as many limbs of zeros.
    fn divide(&self, a: &Natural) -> (Natural, Natural) {
        let above = |a: &Natural, n: usize| Natural(a.0.get(n..).unwrap_or_default().to_vec());
        let n = self.d.0.len();
        let a = a.shl(self.shift);
        let q = above(&above(&a, n - 1).mul(&self.inverse), n + 1);
        let rest = a.sub(&q.mul(&self.d));
        let (q, rest) = self.d.corrected(q, rest);
        (q, rest.shr(self.shift))
    }
}

impl Natural {
    pub fn new(mut limbs: Vec<u64>) -> Self {
        while limbs.last() == Some(&0) {
            limbs.pop();
        }
        Self(limbs)
    }
    pub fn limbs(&self) -> &[u64] {
        &self.0
    }
    pub fn is_zero(&self) -> bool {
        self.0.is_empty()
    }
    pub fn is_odd(&self) -> bool {
        self.0.first().is_some_and(|x| x % 2 == 1)
    }
    pub fn to_u64(&self) -> Option<u64> {
        match self.0[..] {
            [] => Some(0),
            [n] => Some(n),
            _ => None,
        }
    }
    /// The bits up to the highest that is set.
    pub fn bits(&self) -> usize {
        self.0
            .last()
            .map_or(0, |x| 64 * self.0.len() - x.leading_zeros() as usize)
    }
    /// The zeros below the lowest bit that is set.
    pub fn trailing_zeros(&self) -> usize {
        let i = self.0.iter().position(|&x| x != 0).unwrap_or(0);
        64 * i + self.0.get(i).map_or(0, |x| x.trailing_zeros() as usize)
    }
    pub fn bit(&self, at: usize) -> bool {
        self.0.get(at / 64).is_some_and(|x| x >> (at % 64) & 1 == 1)
    }
    /// Two to the power of N.
    pub fn power_of_two(n: usize) -> Self {
        let mut limbs = vec![0; n / 64 + 1];
        limbs[n / 64] = 1 << (n % 64);
        Self(limbs)
    }
    /// The bits below N.
    pub fn low_bits(&self, n: usize) -> Self {
        let mut limbs = self.0[..self.0.len().min(n.div_ceil(64))].to_vec();
        if let (part @ 1.., Some(top)) = (n % 64, limbs.get_mut(n / 64)) {
            *top &= (1 << part) - 1;
        }
        Self::new(limbs)
    }
    pub fn shl(&self, n: usize) -> Self {
        if self.is_zero() || n == 0 {
            return self.clone();
        }
        let part = n % 64;
        let mut limbs = Vec::with_capacity(n / 64 + self.0.len() + 1);
        limbs.resize(n / 64, 0);
        if part == 0 {
            limbs.extend_from_slice(&self.0);
            return Self(limbs);
        }
        let mut carry = 0;
        for &x in &self.0 {
            limbs.push(x << part | carry);
            carry = x >> (64 - part);
        }
        limbs.push(carry);
        Self::new(limbs)
    }
    pub fn shr(&self, n: usize) -> Self {
        let from = self.0.get(n / 64..).unwrap_or_default();
        let part = n % 64;
        if part == 0 {
            return Self(from.to_vec());
        }
        let above = from.iter().skip(1).chain(&[0]);
        let limb = |(x, y): (&u64, &u64)| x >> part | y << (64 - part);
        Self::new(from.iter().zip(above).map(limb).collect())
    }
    /// This shifted right by N, in the same memory.
    pub fn moved_down(mut self, n: usize) -> Self {
        let from = n / 64;
        if from >= self.0.len() {
            return Self::default();
        }
        let part = n % 64;
        let left = self.0.len() - from;
        if part == 0 {
            if from != 0 {
                self.0.copy_within(from.., 0);
                self.0.truncate(left);
            }
            return self;
        }
        for i in 0..left - 1 {
            self.0[i] = self.0[from + i] >> part | self.0[from + i + 1] << (64 - part);
        }
        self.0[left - 1] = self.0[from + left - 1] >> part;
        self.0.truncate(left);
        Self::new(self.0)
    }
    /// The sum with one.
    pub fn incremented(mut self) -> Self {
        for x in &mut self.0 {
            *x = x.wrapping_add(1);
            if *x != 0 {
                return self;
            }
        }
        self.0.push(1);
        self
    }
    /// The sum with B, in the same memory if it has room.
    pub fn plus(mut self, b: &Self) -> Self {
        if self.0.len() < b.0.len() {
            self.0.resize(b.0.len(), 0);
        }
        if add_to(&mut self.0, &b.0) {
            self.0.push(1);
        }
        self
    }
    pub fn add(&self, b: &Self) -> Self {
        let (long, short) = if self.0.len() < b.0.len() {
            (b, self)
        } else {
            (self, b)
        };
        let mut sum = Vec::with_capacity(long.0.len() + 1);
        sum.extend_from_slice(&long.0);
        if add_to(&mut sum, &short.0) {
            sum.push(1);
        }
        Self(sum)
    }
    /// The difference to a number that is not larger.
    pub fn sub(&self, b: &Self) -> Self {
        let mut rest = self.0.clone();
        let borrow = sub_from(&mut rest, &b.0);
        debug_assert!(!borrow);
        Self::new(rest)
    }
    pub fn mul(&self, b: &Self) -> Self {
        if let ([x], [y]) = (&self.0[..], &b.0[..]) {
            return (u128::from(*x) * u128::from(*y)).into();
        }
        let mut product = vec![0; self.0.len() + b.0.len()];
        multiply(&mut product, &self.0, &b.0);
        Self::new(product)
    }
    pub fn square(&self) -> Self {
        self.mul(self)
    }
    pub fn mul_small(&self, m: u64) -> Self {
        let mut product = Vec::with_capacity(self.0.len() + 1);
        let mut carry = 0;
        product.extend(self.0.iter().map(|&x| {
            let sum = (u128::from(x) * u128::from(m)).wrapping_add(carry);
            carry = sum >> 64;
            sum as u64
        }));
        product.push(carry as u64);
        Self::new(product)
    }
    pub fn pow(&self, exponent: usize) -> Self {
        let zeros = self.trailing_zeros();
        let odd = self.shr(zeros);
        let mut power = Self::from(1u64);
        for i in (0..usize::BITS - exponent.leading_zeros()).rev() {
            power = power.square();
            if exponent >> i & 1 == 1 {
                power = match odd.to_u64() {
                    Some(m) => power.mul_small(m),
                    None => power.mul(&odd),
                };
            }
        }
        power.shl(zeros * exponent)
    }
    /// The number that DIGITS of BITS each spell in ASCII.
    pub fn from_based(digits: &[u8], bits: usize) -> Self {
        let mut limbs = vec![0; (digits.len() * bits).div_ceil(64)];
        for (i, &d) in digits.iter().rev().enumerate() {
            let d = u64::from(char::from(d).to_digit(16).unwrap_or(0));
            let at = i * bits;
            limbs[at / 64] |= d << (at % 64);
            if at % 64 + bits > 64 && d >> (64 - at % 64) != 0 {
                limbs[at / 64 + 1] |= d >> (64 - at % 64);
            }
        }
        Self::new(limbs)
    }
    /// The digits of BITS each, with lower case letters.
    pub fn to_based(&self, bits: usize) -> Vec<u8> {
        let digit = |i: usize| {
            let at = i * bits;
            let mut d = self.0.get(at / 64).map_or(0, |x| x >> (at % 64));
            if at % 64 + bits > 64 {
                d |= self.0.get(at / 64 + 1).map_or(0, |x| x << (64 - at % 64));
            }
            b"0123456789abcdef"[(d & ((1 << bits) - 1)) as usize]
        };
        let count = self.bits().div_ceil(bits).max(1);
        (0..count).rev().map(digit).collect()
    }
    /// Each pair of limbs combined, with zeros above the shorter number.
    pub fn combine(&self, b: &Self, f: impl Fn(u64, u64) -> u64) -> Self {
        let limb = |n: &Self, i: usize| n.0.get(i).copied().unwrap_or(0);
        let size = self.0.len().max(b.0.len());
        Self::new((0..size).map(|i| f(limb(self, i), limb(b, i))).collect())
    }

    /// The quotient and the rest of a division by one limb.
    pub fn div_small(&self, d: u64) -> (Self, u64) {
        self.clone().divided(d)
    }
    /// The same, in the same memory.
    pub fn divided(mut self, d: u64) -> (Self, u64) {
        let shift = d.leading_zeros();
        let divisor = Divisor::new(d << shift);
        let mut r = 0;
        let mut above = 0;
        for i in (0..self.0.len()).rev() {
            // The limbs of this shifted by as much as the divisor.
            let x = self.0[i];
            let limb = if shift == 0 {
                above
            } else {
                above << shift | x >> (64 - shift)
            };
            if i + 1 < self.0.len() {
                (self.0[i + 1], r) = divisor.divide(r, limb);
            } else {
                r = limb;
            }
            above = x;
        }
        if let Some(lowest) = self.0.first_mut() {
            (*lowest, r) = divisor.divide(r, above << shift);
        }
        (Self::new(self.0), r >> shift)
    }
    /// The quotient and the rest. Panics if D is zero.
    pub fn div_rem(&self, d: &Self) -> (Self, Self) {
        assert!(!d.is_zero());
        if self < d {
            return (Self::default(), self.clone());
        }
        if let Some(d) = d.to_u64() {
            let (q, r) = self.div_small(d);
            return (q, r.into());
        }
        let size = self.0.len() - d.0.len() + 1;
        if d.0.len() < HALVES || size < HALVES {
            return self.divide_rows(d);
        }
        if size + 2 < d.0.len() {
            // The highest limbs of both give the quotient, or a little less.
            let below = 64 * (d.0.len() - size - 1);
            let top = d.shr(below).add(&1u64.into());
            let q = self.shr(below).div_rem(&top).0;
            let r = self.sub(&q.mul(d));
            return d.corrected(q, r);
        }
        // One digit after another, each of as many limbs as D has with zeros below it, so that
        // it can be halved until it is short.
        let mut limbs = d.0.len();
        let mut halves = 0;
        while limbs >= HALVES {
            limbs = limbs.div_ceil(2);
            halves += 1;
        }
        let limbs = limbs << halves;
        let shift = 64 * (limbs - d.0.len()) + d.0[d.0.len() - 1].leading_zeros() as usize;
        let d = d.shl(shift);
        let a = self.shl(shift);
        let mut q = vec![0; a.0.len().next_multiple_of(limbs)];
        let mut r = Self::default();
        for (piece, digit) in a.0.chunks(limbs).zip(q.chunks_mut(limbs)).rev() {
            let (found, rest) = r.divide_halves(piece, &d.0);
            digit[..found.0.len()].copy_from_slice(&found.0);
            r = rest;
        }
        (Self::new(q), r.shr(shift))
    }
    /// The quotient and the rest of this followed by the limbs LOW, for a divisor D of as many
    /// that is larger than this, with its highest bit set (Burnikel and Ziegler, "Fast
    /// recursive division", 1998).
    fn divide_halves(&self, low: &[u64], d: &[u64]) -> (Self, Self) {
        let after = |high: &Self, low: &[u64]| Self::new([low, &high.0].concat());
        if d.len() < HALVES || d.len() % 2 != 0 {
            return after(self, low).divide_rows(&Self(d.to_vec()));
        }
        let half = d.len() / 2;
        let (below, above) = d.split_at(half);
        let below = Self::new(below.to_vec());
        // Half of the quotient from the rest so far and as many limbs more.
        let digit = |rest: &Self, low: &[u64]| {
            let (next, top) = rest.0.split_at(rest.0.len().min(half));
            let top = Self(top.to_vec());
            let (mut q, mut r) = if top.0[..] == *above {
                // The quotient has no more limbs, and all of its bits are set.
                let q = Self(vec![u64::MAX; half]);
                let r = Self::new(next.to_vec()).add(&Self(above.to_vec()));
                (q, r)
            } else {
                let mut next = next.to_vec();
                next.resize(half, 0);
                top.divide_halves(&next, above)
            };
            r = after(&r, low);
            let product = q.mul(&below);
            while r < product {
                r = r.add(&Self(d.to_vec()));
                q = q.sub(&1u64.into());
            }
            (q, r.sub(&product))
        };
        let (first, last) = low.split_at(low.len().min(half));
        let (high, rest) = if last.is_empty() && self.is_zero() {
            Default::default()
        } else {
            let mut last = last.to_vec();
            last.resize(half, 0);
            digit(self, &last)
        };
        let mut first = first.to_vec();
        first.resize(half, 0);
        let (q, rest) = digit(&rest, &first);
        let mut limbs = q.0;
        limbs.resize(half, 0);
        limbs.extend(high.0);
        (Self::new(limbs), rest)
    }
    /// Make up for a quotient Q that is a little too small, which leaves the rest R.
    fn corrected(&self, mut q: Self, mut r: Self) -> (Self, Self) {
        let mut more = 0u64;
        while r >= *self {
            r = r.sub(self);
            more += 1;
        }
        if more != 0 {
            q = q.add(&more.into());
        }
        (q, r)
    }
    /// floor(2^128n / D) for D of N limbs with its highest bit set. Newton's iteration
    /// doubles the limbs that are right.
    fn invert(&self) -> Self {
        let n = self.0.len();
        let whole = Self::power_of_two(128 * n);
        if n < INVERSE / 4 {
            return whole.divide_rows(self).0;
        }
        let near = n / 2 + 1;
        let below = 64 * (n - near);
        // The inverse of the highest limbs and one more unit is too small.
        let guess = self.shr(below).add(&1u64.into());
        let guess = if guess.0.len() > near {
            Self::power_of_two(64 * near)
        } else {
            guess.invert()
        };
        let guess = guess.shl(below);
        let rest = whole.sub(&guess.mul(self));
        // The rest has few high limbs, and its low ones do not matter.
        let more = rest.shr(64 * (n - 1)).mul(&guess).shr(64 * (n + 1));
        let sum = guess.add(&more);
        let rest = whole.sub(&sum.mul(self));
        self.corrected(sum, rest).0
    }
    /// Long division, one limb of the quotient after another (Knuth, The Art of Computer
    /// Programming, volume 2, section 4.3.1, algorithm D). D has two limbs or more.
    fn divide_rows(&self, d: &Self) -> (Self, Self) {
        if self < d {
            return (Self::default(), self.clone());
        }
        let n = d.0.len();
        let shift = d.0[n - 1].leading_zeros() as usize;
        let d = d.shl(shift);
        let mut a = self.shl(shift).0;
        a.resize(self.0.len() + 1, 0);
        let (first, second) = (d.0[n - 1], d.0[n - 2]);
        let divisor = Divisor::new(first);
        let mut q = vec![0; a.len() - n];
        for (j, digit) in q.iter_mut().enumerate().rev() {
            let (part, top) = a[j..=j + n].split_at_mut(n);
            let top = &mut top[0];
            // The two highest limbs of D give a digit that is right or one too large.
            let (mut guess, mut rest) = if *top >= first {
                (u64::MAX, part[n - 1].checked_add(first))
            } else {
                let (guess, rest) = divisor.divide(*top, part[n - 1]);
                (guess, Some(rest))
            };
            while let Some(r) = rest {
                let wide = u128::from(r) << 64 | u128::from(part[n - 2]);
                if u128::from(guess) * u128::from(second) <= wide {
                    break;
                }
                guess -= 1;
                rest = r.checked_add(first);
            }
            let missing = sub_product(part, &d.0, guess);
            if *top < missing {
                guess -= 1;
                add_to(part, &d.0);
            }
            *top = 0;
            *digit = guess;
        }
        (Self::new(q), Self::new(a).shr(shift))
    }

    /// The whole part of the square root, and what the square of it lacks (Zimmermann,
    /// "Karatsuba Square Root", 1999).
    pub fn sqrt(&self) -> (Self, Self) {
        if self.0.len() <= 1 {
            let n = self.to_u64().unwrap_or(0);
            let mut root = (n as f64).sqrt() as u64;
            while root.checked_mul(root).is_none_or(|square| square > n) {
                root -= 1;
            }
            while (root + 1).checked_mul(root + 1).is_some_and(|s| s <= n) {
                root += 1;
            }
            return (root.into(), (n - root * root).into());
        }
        // Digits of L bits. What is above the lowest two has its highest or next bit set.
        let l = (self.bits() + 1) / 4;
        let (root, rest) = self.shr(2 * l).sqrt();
        let next = rest.shl(l).add(&self.shr(l).low_bits(l));
        let (q, u) = next.div_rem(&root.shl(1));
        let mut root = root.shl(l).add(&q);
        let rest = u.shl(l).add(&self.low_bits(l));
        let square = q.square();
        if rest >= square {
            return (root, rest.sub(&square));
        }
        let rest = rest.add(&root.shl(1)).sub(&1u64.into());
        root = root.sub(&1u64.into());
        (root, rest.sub(&square))
    }

    /// The number that the DIGITS of ASCII spell.
    pub fn from_decimal(digits: &[u8]) -> Self {
        let limb = |s: &[u8]| s.iter().fold(0, |n, d| n * 10 + u64::from(d - b'0'));
        let mut parts: Vec<Self> = digits.rchunks(PLACES).map(|s| limb(s).into()).collect();
        // Join pairs, whose weights are squares of the ones before.
        let mut weight = Self::from(TEN);
        while parts.len() > 1 {
            let join = |pair: &[Self]| match pair {
                [low, high] => high.mul(&weight).add(low),
                _ => pair[0].clone(),
            };
            parts = parts.chunks(2).map(join).collect();
            if parts.len() > 1 {
                weight = weight.square();
            }
        }
        parts.pop().unwrap_or_default()
    }
    /// The decimal digits, and "0" for zero.
    pub fn to_decimal(&self) -> Vec<u8> {
        // The divisors 10^m, 10^2m, and so on.
        let mut powers = Vec::new();
        let limbs = (self.bits() as f64 / 63.) as usize + 1;
        let levels = limbs.div_ceil(DIGITS).next_power_of_two().ilog2();
        let mut places = limbs.div_ceil(1 << levels) * PLACES;
        let least = places;
        let mut power = Self::from(10u64).pow(places);
        for i in 0..levels {
            if i != 0 {
                power = power.square();
            }
            powers.push(Reciprocal::new(&power));
            places *= 2;
        }
        let mut out = Vec::with_capacity(places);
        self.write_decimal(&powers, least, &mut out);
        let zeros = out.iter().take_while(|&&d| d == b'0').count();
        out.drain(..zeros.min(out.len() - 1));
        out
    }
    /// Append twice as many digits as the last of POWERS has zeros, or LEAST ones.
    fn write_decimal(&self, powers: &[Reciprocal], least: usize, out: &mut Vec<u8>) {
        let Some((power, lower)) = powers.split_last() else {
            let end = out.len() + least;
            out.resize(end, b'0');
            let mut rest = self.clone();
            for digits in out[end - least..].rchunks_mut(PLACES) {
                let mut part;
                (rest, part) = rest.divided(TEN);
                for digit in digits.iter_mut().rev() {
                    *digit += (part % 10) as u8;
                    part /= 10;
                }
            }
            return;
        };
        let (high, low) = power.divide(self);
        high.write_decimal(lower, least, out);
        low.write_decimal(lower, least, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers with long runs of ones and zeros, where carries go far.
    fn numbers() -> impl FnMut(usize) -> Natural {
        let mut seed = 1u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        move |limbs| {
            let limb = |_| match next() % 4 {
                0 => 0,
                1 => u64::MAX,
                2 => 1 << (next() % 64),
                _ => next(),
            };
            Natural::new((0..limbs).map(limb).collect())
        }
    }

    #[test]
    fn products_and_quotients_of_all_sizes() {
        let mut number = numbers();
        let sizes = [
            1, 2, 3, 7, 31, 32, 33, 50, 65, 130, 199, 201, 450, 799, 801, 1700,
        ];
        for (i, &m) in sizes.iter().enumerate() {
            for &n in &sizes[..=i] {
                let (a, b, c) = (number(m), number(n), number(n));
                let mut expected = vec![0; a.0.len() + b.0.len()];
                if !a.is_zero() && !b.is_zero() {
                    multiply_rows(&mut expected, &a.0, &b.0);
                }
                let product = a.mul(&b);
                assert_eq!(product, Natural::new(expected), "{m} {n}");
                assert_eq!(a.square(), a.mul(&a.clone()), "{m}");
                if c < b {
                    let (q, r) = product.add(&c).div_rem(&b);
                    assert!(q == a && r == c, "{m} {n}");
                }
                if !b.is_zero() {
                    let (q, r) = a.div_rem(&b);
                    assert!(r < b && q.mul(&b).add(&r) == a, "{m} {n}");
                }
            }
        }
    }

    #[test]
    fn roots_and_digits() {
        let mut number = numbers();
        for size in (0..45).chain([80, 81, 160, 500, 1300]) {
            let a = number(size);
            let (root, rest) = a.sqrt();
            assert!(
                root.square().add(&rest) == a && rest <= root.shl(1),
                "{size}"
            );
            let square = a.square();
            assert_eq!(square.sqrt(), (a.clone(), Natural::default()));
            let digits = a.to_decimal();
            assert_eq!(Natural::from_decimal(&digits), a);
            // The same digits from the lowest one up.
            let mut rest = a;
            for &digit in digits.iter().rev().take(200) {
                let last;
                (rest, last) = rest.div_small(10);
                assert_eq!(digit, b'0' + last as u8);
            }
        }
        for places in [1, 19, 38, 800, 801, 5000] {
            let ten = Natural::from(10u64).pow(places);
            let zeros = [b"1".to_vec(), vec![b'0'; places]].concat();
            assert_eq!(ten.to_decimal(), zeros);
            assert_eq!(ten.sub(&1u64.into()).to_decimal(), vec![b'9'; places]);
        }
    }

    #[test]
    fn bits_and_shifts() {
        let mut number = numbers();
        for shift in [0, 1, 63, 64, 65, 200] {
            let a = number(5);
            let moved = a.shl(shift);
            assert_eq!(moved.shr(shift), a);
            assert_eq!(moved.bits(), a.bits() + shift);
            assert_eq!(moved.trailing_zeros(), a.trailing_zeros() + shift);
            let parts = a.shr(shift).shl(shift).add(&a.low_bits(shift));
            assert_eq!(parts, a);
            // The same in place.
            assert_eq!(a.clone().moved_down(shift), a.shr(shift));
            assert_eq!(a.clone().plus(&moved), moved.clone().plus(&a));
            assert_eq!(a.clone().plus(&moved), a.add(&moved));
            assert_eq!(a.clone().incremented(), a.add(&1u64.into()));
        }
        assert_eq!(
            Natural::from(3u64).pow(41).to_decimal(),
            b"36472996377170786403"
        );
        let ones = Natural::power_of_two(128).sub(&1u64.into());
        assert_eq!(ones.incremented(), Natural::power_of_two(128));
        assert_eq!(Natural::default().incremented(), 1u64.into());
        assert_eq!(Natural::default().to_decimal(), b"0");
        assert_eq!(Natural::default().bits(), 0);
    }
}
