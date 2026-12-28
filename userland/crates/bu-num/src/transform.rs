//! Products of long numbers by number-theoretic transforms.
//!
//! The digits are the coefficients of a polynomial, which is multiplied modulo three
//! primes, and the Chinese remainder theorem gives the exact coefficients of the product.
//! The transforms split x^n - 1 into factors down to degree one, two levels at a time, as
//! Schönhage and Strassen's paper of 1971 and Harvey's "Faster arithmetic for
//! number-theoretic transforms" (2014) describe; the products are Montgomery's (1985).

use std::cell::RefCell;

/// The three largest primes c * 3 * 2^34 + 1 below 2^62, and a generator of each. The test
/// below checks them.
const PRIMES: [(u64, u64); 3] = [
    (4_611_685_692_009_873_409, 19),
    (4_611_685_125_074_190_337, 5),
    (4_611_685_021_994_975_233, 5),
];
/// The numbers that a transform keeps in the first cache of a processor.
const NEAR: usize = 1 << 12;

thread_local! {
    /// The memory of transforms that are done, which costs time to give back and get again.
    static SPARE: RefCell<Vec<Vec<u64>>> = const { RefCell::new(Vec::new()) };
}
/// SIZE numbers, all zero.
fn zeros(size: usize) -> Vec<u64> {
    let mut values = SPARE.with_borrow_mut(Vec::pop).unwrap_or_default();
    values.clear();
    if values.capacity() < size {
        // Nothing of a short one has to be moved.
        values = Vec::with_capacity(size);
    }
    values.resize(size, 0);
    values
}
fn done(values: Vec<u64>) {
    SPARE.with_borrow_mut(|spare| spare.push(values));
}

const fn high(a: u64, b: u64) -> u64 {
    ((a as u128 * b as u128) >> 64) as u64
}

/// Arithmetic modulo a prime P below 2^62, on numbers below 2P or 4P.
#[derive(Clone, Copy)]
struct Field {
    p: u64,
    /// 1/P modulo 2^64.
    inverse: u64,
    /// 2^64 and 2^128 modulo P.
    one: u64,
    square: u64,
}

/// A factor that many numbers are multiplied by: 2^64 times it, and that times 1/P.
#[derive(Clone, Copy, Default)]
struct Factor(u64, u64);

impl Field {
    const fn new(p: u64) -> Self {
        let mut inverse = p;
        let mut i = 0;
        while i < 5 {
            // Newton's iteration doubles the bits that are right, of which P gives three.
            inverse = inverse.wrapping_mul(2u64.wrapping_sub(p.wrapping_mul(inverse)));
            i += 1;
        }
        let one = ((1u128 << 64) % p as u128) as u64;
        Self {
            p,
            inverse,
            one,
            square: ((one as u128 * one as u128) % p as u128) as u64,
        }
    }
    /// A * B / 2^64, below 2P if A * B is below 2^64 * P.
    #[inline(always)]
    fn product(self, a: u64, b: u64) -> u64 {
        let wide = u128::from(a) * u128::from(b);
        let m = (wide as u64).wrapping_mul(self.inverse);
        ((wide >> 64) as u64)
            .wrapping_sub(high(m, self.p))
            .wrapping_add(self.p)
    }
    fn factor(self, a: u64) -> Factor {
        let a = self.reduced(self.product(a, self.square));
        Factor(a, a.wrapping_mul(self.inverse))
    }
    /// A * F, below 2P for every A.
    #[inline(always)]
    fn times(self, a: u64, f: Factor) -> u64 {
        high(a, f.0)
            .wrapping_sub(high(a.wrapping_mul(f.1), self.p))
            .wrapping_add(self.p)
    }
    /// A number below 4P, below 2P.
    #[inline(always)]
    fn halved(self, a: u64) -> u64 {
        a.min(a.wrapping_sub(2 * self.p))
    }
    /// A number below 2P, below P.
    #[inline(always)]
    fn reduced(self, a: u64) -> u64 {
        a.min(a.wrapping_sub(self.p))
    }
    fn power(self, base: u64, mut exponent: u64) -> u64 {
        let mut square = self.factor(base).0;
        let mut power = self.one;
        while exponent != 0 {
            if exponent % 2 == 1 {
                power = self.product(power, square);
            }
            square = self.reduced(self.product(square, square));
            exponent /= 2;
        }
        self.reduced(self.product(power, 1))
    }
    fn invert(self, a: u64) -> u64 {
        self.power(a, self.p - 2)
    }

    /// The factors r of the splits of x^2m - r^2 into x^m - r and x^m + r. Split J of a
    /// level has the same factor on every level.
    fn factors(self, generator: u64, count: usize) -> Vec<Factor> {
        let mut factors = vec![self.factor(1)];
        factors.reserve(count);
        while factors.len() < count {
            let size = factors.len();
            // Of order 4 * SIZE.
            let root = self.factor(self.power(generator, (self.p - 1) / (4 * size as u64)));
            for i in 0..size {
                let f = self.reduced(self.times(factors[i].0, root));
                factors.push(Factor(f, f.wrapping_mul(self.inverse)));
            }
        }
        factors
    }

    /// Two levels of splits of the polynomial A, the parts of which are number AT.
    #[inline(always)]
    fn split_twice(self, a: &mut [u64], at: usize, factors: &[Factor]) {
        let (r, s, t) = (factors[at], factors[2 * at], factors[2 * at + 1]);
        let two = 2 * self.p;
        let quarter = a.len() / 4;
        let (low, high) = a.split_at_mut(2 * quarter);
        let (a, b) = low.split_at_mut(quarter);
        let (c, d) = high.split_at_mut(quarter);
        for (((a, b), c), d) in a.iter_mut().zip(b).zip(c).zip(d) {
            let (x, z) = (self.halved(*a), self.times(*c, r));
            let (y, w) = (self.halved(*b), self.times(*d, r));
            let (p, q) = (self.halved(x.wrapping_add(z)), y.wrapping_add(w));
            let (m, n) = (
                self.halved(x.wrapping_sub(z).wrapping_add(two)),
                y.wrapping_sub(w).wrapping_add(two),
            );
            let (q, n) = (self.times(q, s), self.times(n, t));
            *a = p.wrapping_add(q);
            *b = p.wrapping_sub(q).wrapping_add(two);
            *c = m.wrapping_add(n);
            *d = m.wrapping_sub(n).wrapping_add(two);
        }
    }
    /// The values of the polynomial A at the roots of one, below 4P, in the order of the
    /// splits. A is part AT of a longer one.
    fn forward(self, a: &mut [u64], at: usize, factors: &[Factor]) {
        match a.len() {
            0 | 1 => return,
            2 => {
                let (x, y) = (self.halved(a[0]), self.times(a[1], factors[at]));
                a[0] = x.wrapping_add(y);
                a[1] = x.wrapping_sub(y).wrapping_add(2 * self.p);
                return;
            }
            _ => {}
        }
        let mut size = a.len();
        let mut first = at;
        while size >= 4 {
            for (i, part) in a.chunks_exact_mut(size).enumerate() {
                self.split_twice(part, first + i, factors);
            }
            size /= 4;
            first *= 4;
            if size > NEAR {
                for (i, part) in a.chunks_exact_mut(size).enumerate() {
                    self.forward(part, first + i, factors);
                }
                return;
            }
        }
        if size == 2 {
            for (i, part) in a.chunks_exact_mut(2).enumerate() {
                self.forward(part, first + i, factors);
            }
        }
    }

    /// 1/r is minus the factor of the split that mirrors this one on its level.
    #[inline(always)]
    fn mirrored(at: usize, factors: &[Factor]) -> Factor {
        match at {
            0 => factors[0],
            _ => factors[at ^ ((1 << at.ilog2()) - 1)],
        }
    }
    #[inline(always)]
    fn join_twice(self, a: &mut [u64], at: usize, factors: &[Factor]) {
        let mirrored = |at| Self::mirrored(at, factors);
        let (r, s, t) = (mirrored(at), mirrored(2 * at), mirrored(2 * at + 1));
        let two = 2 * self.p;
        // Split 0 has the factor 1, which is no mirrored one.
        let plain = at == 0;
        let quarter = a.len() / 4;
        let (low, high) = a.split_at_mut(2 * quarter);
        let (a, b) = low.split_at_mut(quarter);
        let (c, d) = high.split_at_mut(quarter);
        for (((a, b), c), d) in a.iter_mut().zip(b).zip(c).zip(d) {
            let (x, y, z, w) = (*a, *b, *c, *d);
            // X - Y or Y - X, below 4P.
            let difference = |x: u64, y: u64, plain: bool| {
                let (x, y) = if plain { (x, y) } else { (y, x) };
                x.wrapping_sub(y).wrapping_add(two)
            };
            let p = self.halved(x.wrapping_add(y));
            let q = self.times(difference(x, y, plain), s);
            let m = self.halved(z.wrapping_add(w));
            let n = self.times(difference(z, w, false), t);
            *a = self.halved(p.wrapping_add(m));
            *b = self.halved(q.wrapping_add(n));
            *c = self.times(difference(p, m, plain), r);
            *d = self.times(difference(q, n, plain), r);
        }
    }
    /// What `forward` undoes, times the length. The numbers are below 2P before and after.
    fn backward(self, a: &mut [u64], at: usize, factors: &[Factor]) {
        let levels = a.len().trailing_zeros() as usize;
        let mut size = 4;
        if levels % 2 == 1 {
            size = 8;
            for (i, part) in a.chunks_exact_mut(2).enumerate() {
                let at = at * (1 << (levels - 1)) + i;
                let (x, y) = (part[0], part[1]);
                let turned = if at == 0 {
                    x.wrapping_sub(y)
                } else {
                    y.wrapping_sub(x)
                };
                part[0] = self.halved(x.wrapping_add(y));
                part[1] = self.times(turned.wrapping_add(2 * self.p), Self::mirrored(at, factors));
            }
        }
        // Finish the parts that fit in a cache before the levels over all of them.
        let near = |len: usize| len <= 2 * NEAR;
        if near(a.len()) {
            self.join(a, at, size, factors);
            return;
        }
        let mut part = a.len();
        while !near(part) {
            part /= 4;
        }
        let parts = a.len() / part;
        for (i, piece) in a.chunks_exact_mut(part).enumerate() {
            self.join(piece, at * parts + i, size, factors);
        }
        self.join(a, at, 4 * part, factors);
    }
    fn join(self, a: &mut [u64], at: usize, mut size: usize, factors: &[Factor]) {
        while size <= a.len() {
            let first = at * (a.len() / size);
            for (i, part) in a.chunks_exact_mut(size).enumerate() {
                self.join_twice(part, first + i, factors);
            }
            size *= 4;
        }
    }

    /// The product of A and B modulo x^SIZE - 1, or the square of A.
    fn multiply(self, a: &[u64], b: Option<&[u64]>, size: usize, generator: u64) -> Vec<u64> {
        // Three transforms on the way to a size that three divides.
        let parts = if size % 3 == 0 { 3 } else { 1 };
        let length = size / parts;
        let factors = self.factors(generator, length / 2);
        let load = |digits: &[u64]| {
            let mut values = zeros(size);
            for (v, &d) in values.iter_mut().zip(digits) {
                // 2^64 is a little more than 4P.
                *v = self.halved(self.halved(d));
            }
            if parts == 3 {
                self.split_in_three(&mut values, generator);
            }
            for part in values.chunks_exact_mut(length) {
                self.forward(part, 0, &factors);
            }
            values
        };
        let mut product = load(a);
        // One factor below 2P and one below P keep the product in bounds.
        let below = |v: u64| self.reduced(self.halved(v));
        match b.map(load) {
            Some(b) => {
                for (x, &y) in product.iter_mut().zip(&b) {
                    *x = self.product(self.halved(*x), below(y));
                }
                done(b);
            }
            None => {
                for x in &mut product {
                    *x = self.product(self.halved(*x), below(*x));
                }
            }
        }
        for part in product.chunks_exact_mut(length) {
            self.backward(part, 0, &factors);
        }
        if parts == 3 {
            self.join_three(&mut product, generator);
        }
        // The product of two values has lost a factor of 2^64.
        let scale = self.factor(self.invert(size as u64));
        let scale = self.factor(self.reduced(self.times(self.one, scale)));
        for x in &mut product {
            *x = self.reduced(self.times(*x, scale));
        }
        product
    }
    /// A root w of order 3M, w^2, and the third root of one.
    fn thirds(self, third: usize, generator: u64) -> (u64, u64, Factor) {
        let root = self.power(generator, (self.p - 1) / (3 * third as u64));
        let square = self.reduced(self.product(self.factor(root).0, root));
        let third = self.power(root, third as u64);
        (root, square, self.factor(third))
    }
    /// Turn A modulo x^3M - 1 into three polynomials modulo x^M - 1, whose variable stands
    /// for x, x/w, and x/w^2.
    fn split_in_three(self, a: &mut [u64], generator: u64) {
        let third = a.len() / 3;
        let (root, square, turn) = self.thirds(third, generator);
        let (low, rest) = a.split_at_mut(third);
        let (middle, high) = rest.split_at_mut(third);
        self.weighed(low, middle, high, (root, square), |[x, y, z], [f, g]| {
            // x + y + z, x + ty + t^2 z, and x + t^2 y + t z, where t^2 = -1 - t.
            let sum = self.halved(y.wrapping_add(z));
            let turned = self.times(y.wrapping_sub(z).wrapping_add(2 * self.p), turn);
            let down = self.halved(x.wrapping_sub(z).wrapping_add(2 * self.p));
            let up = self.halved(x.wrapping_sub(y).wrapping_add(2 * self.p));
            [
                self.halved(x.wrapping_add(sum)),
                self.times(down.wrapping_add(turned), f),
                self.times(up.wrapping_sub(turned).wrapping_add(2 * self.p), g),
            ]
        });
    }
    /// What `split_in_three` undoes, times three.
    fn join_three(self, a: &mut [u64], generator: u64) {
        let third = a.len() / 3;
        let (root, _, turn) = self.thirds(third, generator);
        let root = self.invert(root);
        let square = self.reduced(self.product(self.factor(root).0, root));
        let (low, rest) = a.split_at_mut(third);
        let (middle, high) = rest.split_at_mut(third);
        self.weighed(low, middle, high, (root, square), |[x, y, z], [f, g]| {
            let (y, z) = (self.times(y, f), self.times(z, g));
            let sum = self.halved(y.wrapping_add(z));
            let turned = self.times(z.wrapping_sub(y).wrapping_add(2 * self.p), turn);
            let down = self.halved(x.wrapping_sub(y).wrapping_add(2 * self.p));
            let up = self.halved(x.wrapping_sub(z).wrapping_add(2 * self.p));
            [
                self.halved(x.wrapping_add(sum)),
                self.halved(down.wrapping_add(turned)),
                self.halved(up.wrapping_sub(turned).wrapping_add(2 * self.p)),
            ]
        });
    }
    /// Change three numbers at a time by F, which also gets w^i and w^2i.
    #[inline(always)]
    fn weighed(
        self,
        low: &mut [u64],
        middle: &mut [u64],
        high: &mut [u64],
        (root, square): (u64, u64),
        f: impl Fn([u64; 3], [Factor; 2]) -> [u64; 3],
    ) {
        let (root, square) = (self.factor(root), self.factor(square));
        let mut weights = [self.factor(1); 2];
        for ((x, y), z) in low.iter_mut().zip(middle).zip(high) {
            [*x, *y, *z] = f([*x, *y, *z], weights);
            for (w, by) in weights.iter_mut().zip([root, square]) {
                let next = self.reduced(self.times(w.0, by));
                *w = Factor(next, next.wrapping_mul(self.inverse));
            }
        }
    }
}

const FIELDS: [Field; 3] = [
    Field::new(PRIMES[0].0),
    Field::new(PRIMES[1].0),
    Field::new(PRIMES[2].0),
];

/// A size for a transform of at least LEN numbers.
fn size(len: usize) -> usize {
    let size = len.next_power_of_two().max(8);
    if size / 4 * 3 >= len {
        size / 4 * 3
    } else {
        size
    }
}

/// Give each coefficient of the product of A and B, or of the square of A, to F, the lowest
/// first, as three digits of 64 bits. No coefficient may reach 2^186.
pub(super) fn convolve(a: &[u64], b: Option<&[u64]>, mut f: impl FnMut([u64; 3])) {
    let count = a.len() + b.unwrap_or(a).len() - 1;
    let size = size(count);
    let [first, second, third] = [0, 1, 2].map(|i| FIELDS[i].multiply(a, b, size, PRIMES[i].1));
    let [_, f2, f3] = FIELDS;
    let (p1, p2) = (FIELDS[0].p, FIELDS[1].p);
    let by_first = f2.factor(f2.invert(p1 % p2));
    let first_in_third = f3.factor(p1 % f3.p);
    let both = f3.reduced(f3.times(p2 % f3.p, first_in_third));
    let by_both = f3.factor(f3.invert(both));
    let wide = u128::from(p1) * u128::from(p2);
    let (low, up) = (u128::from(wide as u64), wide >> 64);
    for ((&x, &y), &z) in first.iter().zip(&second).zip(&third).take(count) {
        // Garner's form x + p1 (u + p2 v).
        let u = f2.reduced(f2.times(y + 2 * p2 - x, by_first));
        let known = f3.times(u, first_in_third);
        let v = f3.halved(z + 2 * f3.p - known);
        let v = f3.reduced(f3.times(v + 2 * f3.p - x, by_both));
        let v = u128::from(v);
        let base = u128::from(x) + u128::from(p1) * u128::from(u);
        let (bottom, top) = (low * v, up * v);
        let sum = u128::from(base as u64) + u128::from(bottom as u64);
        let rest = (base >> 64) + (bottom >> 64) + top + (sum >> 64);
        f([sum as u64, rest as u64, (rest >> 64) as u64]);
    }
    for values in [first, second, third] {
        done(values);
    }
}

#[test]
fn the_primes_and_their_generators() {
    for ((p, generator), field) in PRIMES.into_iter().zip(FIELDS) {
        assert!(p < 1 << 62 && (p - 1) % (3 << 34) == 0);
        assert_eq!(super::Number::from(p).factors().unwrap(), [p.into()]);
        for factor in super::Number::from(p - 1).factors().unwrap() {
            let factor = factor.to_i64().unwrap() as u64;
            assert_ne!(field.power(generator, (p - 1) / factor), 1);
        }
        assert_eq!(p.wrapping_mul(field.inverse), 1);
        assert_eq!(
            field.product(field.invert(12_345), field.factor(12_345).0) % p,
            1
        );
    }
}

#[test]
fn products_of_every_size() {
    let mut seed = 1u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for count in (1..40).chain([100, 257, 700, 1025]) {
        let digits = |next: &mut dyn FnMut() -> u64, n| {
            // The largest digits make the largest sums.
            (0..n)
                .map(|i| if i % 5 == 4 { next() } else { u64::MAX })
                .collect::<Vec<_>>()
        };
        let (a, b) = (digits(&mut next, count), digits(&mut next, count / 3 + 1));
        for b in [Some(&b[..]), None] {
            let other = b.unwrap_or(&a);
            let mut expected = vec![[0u64; 3]; a.len() + other.len() - 1];
            for (i, &x) in a.iter().enumerate() {
                for (j, &y) in other.iter().enumerate() {
                    let mut carry = u128::from(x) * u128::from(y);
                    for digit in &mut expected[i + j] {
                        let sum = u128::from(*digit) + u128::from(carry as u64);
                        *digit = sum as u64;
                        carry = (carry >> 64) + (sum >> 64);
                    }
                }
            }
            let mut found = Vec::new();
            convolve(&a, b, |c| found.push(c));
            assert_eq!(found, expected, "{count}");
        }
    }
}
