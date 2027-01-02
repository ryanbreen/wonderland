//! Factors of a number of one word, by the methods of `factor`: trial division, the strong
//! probable prime test, and Pollard's rho with Brent's cycle finding. Modular products are
//! Montgomery's, as in `modulus`.

/// How many odd primes are below 2^12.
const COUNT: usize = 563;
/// An odd prime with its inverse modulo 2^64, and the largest quotient that it can have. A number
/// is a multiple of it if the product with the inverse is no larger than that, and the product is
/// then the quotient: T. Granlund and P. Montgomery, "Division by Invariant Integers using
/// Multiplication" (PLDI 1994), section 9.
#[derive(Clone, Copy)]
struct Prime {
    prime: u64,
    inverse: u64,
    most: u64,
}
static PRIMES: [Prime; COUNT] = primes();

const fn inverse(odd: u64) -> u64 {
    // An odd number is its own inverse modulo 8, and each round doubles the correct bits.
    let mut inverse = odd;
    let mut round = 0;
    while round < 5 {
        inverse = inverse.wrapping_mul(2u64.wrapping_sub(odd.wrapping_mul(inverse)));
        round += 1;
    }
    inverse
}

const fn primes() -> [Prime; COUNT] {
    let empty = Prime {
        prime: 0,
        inverse: 0,
        most: 0,
    };
    let mut all = [empty; COUNT];
    let (mut count, mut next) = (0, 3u64);
    while count < COUNT {
        let mut at = 0;
        let mut whole = true;
        while at < count && all[at].prime * all[at].prime <= next {
            if next % all[at].prime == 0 {
                whole = false;
                break;
            }
            at += 1;
        }
        if whole {
            all[count] = Prime {
                prime: next,
                inverse: inverse(next),
                most: u64::MAX / next,
            };
            count += 1;
        }
        next += 2;
    }
    all
}

/// Add the prime factors of `n` in ascending order, with multiplicity. 0 and 1 have none.
pub fn word_factors(mut n: u64, factors: &mut Vec<u64>) {
    if n < 2 {
        return;
    }
    let twos = n.trailing_zeros();
    factors.extend(std::iter::repeat_n(2, twos as usize));
    n >>= twos;
    for p in &PRIMES {
        if p.prime * p.prime > n {
            if n > 1 {
                factors.push(n);
            }
            return;
        }
        loop {
            let quotient = n.wrapping_mul(p.inverse);
            if quotient > p.most {
                break;
            }
            factors.push(p.prime);
            n = quotient;
        }
    }
    if n == 1 {
        return;
    }
    let first = factors.len();
    let mut pending = vec![n];
    while let Some(n) = pending.pop() {
        match divisor(n) {
            Some(divisor) => pending.extend([divisor, n / divisor]),
            None => factors.push(n),
        }
    }
    factors[first..].sort_unstable();
}

/// A proper divisor, if the number is composite. It has no factor below 2^12.
fn divisor(n: u64) -> Option<u64> {
    if n < 1 << 24 {
        return None;
    }
    let modulus = Modulus::new(n);
    (!modulus.prime()).then(|| modulus.rho())
}

/// Arithmetic for an odd number, on residues that are scaled by 2^64.
struct Modulus {
    n: u64,
    inverse: u64,
    one: u64,
}

impl Modulus {
    fn new(n: u64) -> Self {
        Self {
            n,
            inverse: inverse(n),
            one: n.wrapping_neg() % n,
        }
    }
    #[inline(always)]
    fn mul(&self, a: u64, b: u64) -> u64 {
        let product = u128::from(a) * u128::from(b);
        let factor = (product as u64).wrapping_mul(self.inverse);
        let low = (u128::from(factor) * u128::from(self.n)) >> 64;
        self.sub((product >> 64) as u64, low as u64)
    }
    #[inline(always)]
    fn sub(&self, a: u64, b: u64) -> u64 {
        let (rest, below) = a.overflowing_sub(b);
        rest.wrapping_add(if below { self.n } else { 0 })
    }
    #[inline(always)]
    fn add(&self, a: u64, b: u64) -> u64 {
        self.sub(a, self.n - b)
    }
    fn small(&self, value: u64) -> u64 {
        (0..64 - value.leading_zeros()).rev().fold(0, |sum, bit| {
            let twice = self.add(sum, sum);
            match (value >> bit) & 1 {
                0 => twice,
                _ => self.add(twice, self.one),
            }
        })
    }

    /// The strong test to so many of the first primes that no composite below a bound passes:
    /// C. Pomerance, J. Selfridge, and S. Wagstaff (Math. Comp. 35, 1980), G. Jaeschke (Math.
    /// Comp. 61, 1993), and J. Sorenson and J. Webster (Math. Comp. 86, 2017).
    fn prime(&self) -> bool {
        let count = match self.n {
            0..3_215_031_751 => 4,
            0..2_152_302_898_747 => 5,
            0..3_474_749_660_383 => 6,
            0..341_550_071_728_321 => 7,
            0..3_825_123_056_546_413_051 => 9,
            _ => 12,
        };
        let bases = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37];
        bases[..count].iter().all(|&base| self.strong(base))
    }
    fn strong(&self, base: u64) -> bool {
        let twos = (self.n - 1).trailing_zeros();
        let odd = (self.n - 1) >> twos;
        let base = self.small(base);
        let mut x = base;
        for bit in (0..63 - odd.leading_zeros()).rev() {
            x = self.mul(x, x);
            if (odd >> bit) & 1 != 0 {
                x = self.mul(x, base);
            }
        }
        let last = self.n - self.one;
        if x == self.one || x == last {
            return true;
        }
        (1..twos).any(|_| {
            x = self.mul(x, x);
            x == last
        })
    }

    /// The greatest common divisor of a residue and the number.
    fn gcd(&self, mut a: u64) -> u64 {
        let mut b = self.n;
        while a != 0 {
            a >>= a.trailing_zeros();
            (a, b) = (a.abs_diff(b), a.min(b));
        }
        b
    }

    /// A proper divisor of a composite. Iterate x^2 + c and compare each value with the one saved
    /// at the last power of two.
    fn rho(&self) -> u64 {
        // Differences multiplied together before each gcd.
        const BATCH: usize = 64;
        let mut c = self.one;
        'constant: loop {
            let step = |x| self.add(self.mul(x, x), c);
            let mut y = self.small(2);
            let mut length = 1;
            loop {
                let saved = y;
                // A cycle of this length was already ruled out up to here.
                for _ in 0..length {
                    y = step(y);
                }
                let mut done = 0;
                while done < length {
                    let start = y;
                    let count = BATCH.min(length - done);
                    let mut product = self.one;
                    for _ in 0..count {
                        y = step(y);
                        product = self.mul(product, self.sub(saved, y));
                    }
                    let mut d = self.gcd(product);
                    if d == self.n {
                        // Several factors met in one batch. Take them singly.
                        y = start;
                        loop {
                            y = step(y);
                            d = self.gcd(self.sub(saved, y));
                            if d != 1 {
                                break;
                            }
                        }
                    }
                    if d == self.n {
                        c = self.add(c, self.one);
                        continue 'constant;
                    }
                    if d != 1 {
                        return d;
                    }
                    done += count;
                }
                length *= 2;
            }
        }
    }
}

#[test]
fn the_factors_multiply_to_the_number_and_are_prime() {
    let prime = |n: u64| n > 1 && (2..).take_while(|d| d * d <= n).all(|d| n % d != 0);
    let check = |n: u64| {
        let mut factors = Vec::new();
        word_factors(n, &mut factors);
        assert_eq!(factors.iter().product::<u64>(), n);
        assert!(factors.is_sorted(), "{n}");
        factors
    };
    for n in (1..30_000).chain((1 << 32) - 300..(1 << 32) + 300) {
        assert!(check(n).into_iter().all(prime), "{n}");
    }
    // Squares and products of primes around the trial limit and the largest word.
    for (a, b) in [
        (4093, 4093),
        (4093, 4099),
        (4099, 4099),
        (4099, 4111),
        (4099, 4_294_967_291),
        (4_294_967_291, 4_294_967_291),
        (4_294_967_279, 4_294_967_291),
    ] {
        assert_eq!(check(a * b), [a, b]);
    }
    // The composites at the bounds of the strong test, the largest prime, and the largest word.
    assert_eq!(check(3_215_031_751), [151, 751, 28_351]);
    assert_eq!(check(2_152_302_898_747), [6_763, 10_627, 29_947]);
    assert_eq!(check(3_474_749_660_383), [1_303, 16_927, 157_543]);
    assert_eq!(check(341_550_071_728_321), [10_670_053, 32_010_157]);
    let strong = 3_825_123_056_546_413_051;
    assert_eq!(check(strong), [149_491, 747_451, 34_233_211]);
    assert_eq!(check(18_446_744_073_709_551_557), [18_446_744_073_709_551_557]);
    assert_eq!(check(u64::MAX), [3, 5, 17, 257, 641, 65_537, 6_700_417]);
}
