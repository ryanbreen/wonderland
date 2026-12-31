//! The error function, the gamma function, and the functions of Bessel for doubles. As in
//! elementary.rs, each is worked out with bits to spare, and with more of them until the bounds of
//! the error are rounded to the same number. So a result is the same on every system.
//!
//! The formulas are those of the NIST Digital Library of Mathematical Functions (DLMF),
//! <https://dlmf.nist.gov>, which each function names. The tangent numbers are those of Brent and
//! Harvey, "Fast computation of Bernoulli, Tangent and Secant numbers", algorithm 2, and Euler's
//! constant is that of Brent and McMillan, "Some new algorithms for high-precision computation of
//! Euler's constant", algorithm B1.
use super::{Context, Float, Natural, Round};
use std::cell::RefCell;

/// A value and a power of two that is more than its error.
type Bounded = (Float, i64);

/// The nearest double to what FIND gives with enough bits.
fn settle(find: impl Fn(usize) -> Bounded) -> f64 {
    let mut bits = 128;
    loop {
        let (value, error) = find(bits);
        let (context, error) = (nearest(bits), power(error));
        let low = context.sub(&value, &error).to_f64();
        // An exact value in the middle of two doubles would go on without an end.
        if low == context.add(&value, &error).to_f64() || bits > 8000 {
            return if low == 0.0 { value.to_f64() } else { low };
        }
        bits = bits * 2 - 32;
    }
}
fn nearest(bits: usize) -> Context {
    Context::new(bits, Round::Nearest)
}
fn whole(n: u64) -> Float {
    Float::whole(false, n.into())
}
fn power(by: i64) -> Float {
    whole(1).shifted(by)
}
fn size(value: f64) -> Float {
    Float::from(value.abs())
}
/// The least power of two above a number, and far below all others for zero.
fn top(value: &Float) -> i64 {
    if value.is_zero() { i64::MIN / 4 } else { value.top() }
}
fn pi(c: Context) -> Float {
    c.atan2(&Float::zero(false), &whole(1).negated())
}

/// DLMF 7.6.2: 2 / sqrt(pi) * exp(-x^2) * the sum of 2^k x^(2k+1) / (1 * 3 * ... * (2k+1)).
fn erf_series(x: f64, bits: usize) -> Bounded {
    let c = nearest(bits);
    let x = size(x);
    let square = c.mul(&x, &x);
    let twice = square.clone().shifted(1);
    let (mut term, mut sum) = (x.clone(), x);
    for k in 1u64.. {
        term = c.div(&c.mul(&term, &twice), &whole(2 * k + 1));
        sum = c.add(&sum, &term);
        if top(&term) < top(&sum) - bits as i64 - 2 {
            break;
        }
    }
    let scale = c.div(&c.exp(&square.negated()), &c.sqrt(&pi(c)));
    let value = c.mul(&sum, &scale).shifted(1);
    let error = top(&value) - bits as i64 + 14;
    (value, error)
}
/// DLMF 7.9.1, from its far end: exp(-x^2) / sqrt(pi) / (x + 1/2 / (x + 1 / (x + 3/2 / ...))).
fn erfc_fraction(x: f64, bits: usize) -> Bounded {
    let c = nearest(bits);
    // What step K adds to the logarithm of the part that is still missing.
    let gain = |k: u64| 2.0 * (x / (2.0 * k as f64).sqrt()).asinh();
    let (mut steps, mut left) = (8, bits as f64 * std::f64::consts::LN_2 + 16.0);
    while left > 0.0 {
        steps += 1;
        left -= gain(steps);
    }
    let x = size(x);
    let mut below = x.clone();
    for k in (1..=steps).rev() {
        below = c.add(&x, &c.div(&whole(k).shifted(-1), &below));
    }
    let square = c.mul(&x, &x).negated();
    let value = c.div(&c.exp(&square), &c.mul(&c.sqrt(&pi(c)), &below));
    let error = top(&value) - bits as i64 + 14;
    (value, error)
}

pub fn erf(x: f64) -> f64 {
    let value = match x.abs() {
        _ if x.is_nan() || x == 0.0 => return x,
        // Less than half of the distance of two doubles is missing.
        size if size > 6.0 => 1.0,
        size => settle(|bits| erf_series(size, bits)),
    };
    value.copysign(x)
}
/// 1 - erf(x), also where that would leave no digits.
pub fn erfc(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    } else if x > 28.0 || x < -7.0 {
        return if x > 0.0 { 0.0 } else { 2.0 };
    } else if x >= 4.0 {
        return settle(|bits| erfc_fraction(x, bits));
    }
    settle(|bits| {
        let (part, error) = match x == 0.0 {
            true => (Float::zero(false), -(bits as i64)),
            false => erf_series(x, bits),
        };
        let part = if x < 0.0 { part.negated() } else { part };
        let c = nearest(bits);
        (c.sub(&whole(1), &part), error.max(1 - bits as i64) + 1)
    })
}

thread_local! {
    /// The tangent numbers, from the first one.
    static TANGENTS: RefCell<Vec<Natural>> = const { RefCell::new(Vec::new()) };
    static EULER: RefCell<Option<(usize, Float)>> = const { RefCell::new(None) };
}
fn tangents(count: usize) -> Vec<Natural> {
    let mut all: Vec<Natural> = vec![1u64.into()];
    for k in 1..count {
        all.push(all[k - 1].mul_small(k as u64));
    }
    for k in 1..count {
        for j in k..count {
            let (less, more) = ((j - k) as u64, (j - k + 2) as u64);
            all[j] = all[j - 1].mul_small(less).plus(&all[j].mul_small(more));
        }
    }
    all
}
/// B(2k) / (2k (2k - 1)) without its sign, for a k from 1.
fn stirling_factor(c: Context, k: usize) -> Float {
    TANGENTS.with(|known| {
        let mut known = known.borrow_mut();
        if known.len() < k {
            *known = tangents(k + 32);
        }
        // DLMF 24.15.4: B(2k) is 2k T(k) / (4^k (4^k - 1)).
        let four = Natural::power_of_two(2 * k);
        let below = four.mul(&four.sub(&1u64.into())).mul_small(2 * k as u64 - 1);
        let of = |n: Natural| Float::whole(false, n);
        c.div(&of(known[k - 1].clone()), &of(below))
    })
}
/// The logarithm of the gamma function above zero. DLMF 5.11.1, at a place far enough from
/// zero, and 5.5.1 for the way there.
fn log_gamma_above(x: f64, bits: usize) -> Bounded {
    let c = nearest(bits);
    let far = (bits / 5) as f64;
    let mut at = size(x);
    let mut passed = whole(1);
    if x < far {
        for _ in 0..(far - x).ceil() as u64 {
            passed = c.mul(&passed, &at);
            at = c.add(&at, &whole(1));
        }
    }
    let log = c.log(&at);
    let main = c.mul(&c.sub(&at, &power(-1)), &log);
    let error = top(&main).max(top(&at)).max(1) - bits as i64 + 6;
    let mut sum = c.sub(&main, &at);
    sum = c.add(&sum, &c.log(&pi(c).shifted(1)).shifted(-1));
    let square = c.mul(&at, &at);
    let mut below = at;
    for k in 1.. {
        let term = c.div(&stirling_factor(c, k), &below);
        if top(&term) < -(bits as i64) {
            break;
        }
        sum = if k % 2 == 1 { c.add(&sum, &term) } else { c.sub(&sum, &term) };
        below = c.mul(&below, &square);
    }
    let passed = c.log(&passed);
    let error = error.max(top(&passed) - bits as i64 + 6);
    (c.sub(&sum, &passed), error)
}
/// The sine of pi * x, for an x that is not whole, without its sign.
fn sine_of_turns(c: Context, x: f64) -> Float {
    let rest = size(x - x.round());
    let sine = c.sin(&c.mul(&rest, &pi(c)));
    sine.expect("a small angle")
}
/// Whether the gamma function is negative there.
fn below_zero(x: f64) -> bool {
    x < 0.0 && x.floor() % 2.0 != 0.0
}
/// The logarithm of the size of the gamma function, and its sign.
pub fn log_gamma(x: f64) -> (f64, i32) {
    if x.is_nan() {
        return (x, 1);
    } else if x == 1.0 || x == 2.0 {
        return (0.0, 1);
    } else if x == 0.0 || x.is_infinite() || x < 0.0 && x.fract() == 0.0 {
        let negative = x == 0.0 && x.is_sign_negative();
        return (f64::INFINITY, if negative { -1 } else { 1 });
    } else if x > 0.0 {
        return (settle(|bits| log_gamma_above(x, bits)), 1);
    }
    // DLMF 5.5.3 and 5.5.1.
    let value = settle(|bits| {
        let c = nearest(bits);
        let (other, error) = log_gamma_above(-x, bits);
        let part = c.div(&pi(c), &c.mul(&size(x), &sine_of_turns(c, x)));
        let part = c.log(&part);
        let error = error.max(top(&part) - bits as i64 + 4).max(8 - bits as i64) + 1;
        (c.sub(&part, &other), error)
    });
    (value, if below_zero(x) { -1 } else { 1 })
}
pub fn gamma(x: f64) -> f64 {
    let sign = if below_zero(x) { -1.0 } else { 1.0 };
    if x.is_nan() || x == f64::INFINITY {
        return x;
    } else if x == 0.0 {
        return f64::INFINITY.copysign(x);
    } else if x < 0.0 && (x.is_infinite() || x.fract() == 0.0) {
        return f64::NAN;
    } else if x > 172.0 {
        return f64::INFINITY;
    } else if x < -200.0 {
        return 0.0 * sign;
    } else if x.fract() == 0.0 {
        let product = (2..x as u64).fold(Natural::from(1u64), |all, n| all.mul_small(n));
        return Float::whole(false, product).to_f64();
    }
    sign * settle(|bits| {
        let c = nearest(bits);
        let (log, error) = log_gamma_above(x.abs(), bits);
        let value = c.exp(&log);
        let value = match x > 0.0 {
            true => value,
            false => {
                let sine = c.mul(&size(x), &sine_of_turns(c, x));
                c.div(&pi(c), &c.mul(&sine, &value))
            }
        };
        let error = top(&value) + error.max(-(bits as i64)) + 4;
        (value, error)
    })
}

fn euler(bits: usize) -> Float {
    EULER.with(|known| {
        let mut known = known.borrow_mut();
        if let Some((_, euler)) = known.as_ref().filter(|(known, _)| *known >= bits) {
            return euler.clone();
        }
        let c = nearest(bits + 16);
        let n = (bits / 5) as u64 + 4;
        let square = whole(n * n);
        let (mut term, mut harmonic) = (whole(1), Float::zero(false));
        let (mut upper, mut lower) = (Float::zero(false), whole(1));
        for k in 1u64.. {
            term = c.div(&c.mul(&term, &square), &whole(k * k));
            harmonic = c.add(&harmonic, &c.div(&whole(1), &whole(k)));
            upper = c.add(&upper, &c.mul(&term, &harmonic));
            lower = c.add(&lower, &term);
            if k > n && top(&term) < -(bits as i64) {
                break;
            }
        }
        let euler = c.sub(&c.div(&upper, &lower), &c.log(&whole(n)));
        *known = Some((bits, euler.clone()));
        euler
    })
}

/// Both functions of Bessel of the order N at once, by DLMF 10.17.3 and 10.17.4, if X is large
/// enough for these bits.
fn bessel_far(n: u64, x: f64, bits: usize) -> Option<(Bounded, Bounded)> {
    let most = n as f64 * n as f64 / x / 2.0;
    if most > 2000.0 || !(x > 8.0) {
        return None;
    }
    let c = nearest(bits);
    let at = size(x);
    let eight = at.clone().shifted(3);
    // P and Q.
    let mut sums = [whole(1), Float::zero(false)];
    let mut term = whole(1);
    let mut largest = 1;
    for k in 1u64.. {
        let odd = (2 * k - 1) as u128;
        let square = 4 * u128::from(n) * u128::from(n);
        let (factor, less) = match square.checked_sub(odd * odd) {
            Some(factor) => (factor, false),
            None => (odd * odd - square, true),
        };
        let factor = Float::whole(less, factor.into());
        let next = c.div(&c.mul(&term, &factor), &c.mul(&eight, &whole(k)));
        // From here on the terms grow.
        if less && !next.is_zero() && top(&next) >= top(&term) && k as f64 > x {
            return None;
        }
        term = next;
        largest = largest.max(top(&term));
        let sum = &mut sums[k as usize % 2];
        *sum = if k / 2 % 2 == 0 { c.add(sum, &term) } else { c.sub(sum, &term) };
        if top(&term) < -(bits as i64) {
            break;
        }
    }
    let (sine, cosine) = (c.sin(&at)?, c.cos(&at)?);
    // The cosine and the sine of x - pi/4, both times the root of two, and then of N quarters
    // of a turn less.
    let (first, second) = (c.add(&cosine, &sine), c.sub(&sine, &cosine));
    let (cosine, sine) = match n % 4 {
        0 => (first, second),
        1 => (second, first.negated()),
        2 => (first.negated(), second.negated()),
        _ => (second.negated(), first),
    };
    let size = c.div(&whole(1), &c.sqrt(&c.mul(&pi(c), &at)));
    let [p, q] = sums;
    let of = |a: &Float, b: &Float| c.mul(&size, &c.add(&c.mul(&p, a), &c.mul(&q, b)));
    let error = largest + top(&size) - bits as i64 + 12;
    Some(((of(&cosine, &sine.clone().negated()), error), (of(&sine, &cosine), error)))
}

/// DLMF 10.2.2. The terms can be far larger than their sum, which takes bits of its own.
fn bessel_series(n: u64, x: f64, bits: usize) -> Bounded {
    let bits = bits + (x * 1.5) as usize;
    let c = nearest(bits);
    let half = size(x).shifted(-1);
    let square = c.mul(&half, &half);
    let mut term = whole(1);
    for k in 1..=n {
        term = c.div(&c.mul(&term, &half), &whole(k));
    }
    let mut sum = term.clone();
    let mut largest = top(&term);
    for k in 1u64.. {
        let below = u128::from(k) * u128::from(n + k);

        term = c.div(&c.mul(&term, &square), &Float::whole(true, below.into()));
        sum = c.add(&sum, &term);
        largest = largest.max(top(&term));
        if top(&term) < largest - bits as i64 && k as f64 > x / 2.0 {
            break;
        }
    }
    let steps = 64 - (n + x as u64 + 1).leading_zeros() as i64;
    (sum, largest - bits as i64 + steps + 6)
}
/// Y of the orders 0 and 1: DLMF 10.8.2 and 10.8.1.
fn second_series(x: f64, bits: usize) -> [Bounded; 2] {
    let (first, _) = bessel_series(0, x, bits);
    let (second, _) = bessel_series(1, x, bits);
    let bits = bits + (x * 1.5) as usize;
    let c = nearest(bits);
    let at = size(x);
    let half = at.clone().shifted(-1);
    let square = c.mul(&half, &half);
    let log = c.add(&c.log(&half), &euler(bits));
    let (mut plain, mut harmonic) = (whole(1), Float::zero(false));
    let mut sums = [Float::zero(false), half.clone()];
    let mut largest = top(&log).max(top(&c.div(&whole(1), &at))).max(1);
    for k in 1u64.. {
        plain = c.div(&c.mul(&plain, &square), &whole(k * k)).negated();
        harmonic = c.add(&harmonic, &c.div(&whole(1), &whole(k)));
        let term = c.mul(&plain, &harmonic);
        sums[0] = c.sub(&sums[0], &term);
        let next = c.add(&harmonic.clone().shifted(1), &c.div(&whole(1), &whole(k + 1)));
        let next = c.div(&c.mul(&c.mul(&plain, &half), &next), &whole(k + 1));
        sums[1] = c.add(&sums[1], &next);
        largest = largest.max(top(&term)).max(top(&next));
        if top(&term).max(top(&next)) < largest - bits as i64 && k as f64 > x / 2.0 {
            break;
        }
    }
    let scale = c.div(&whole(2), &pi(c));
    let [zero, one] = sums;
    let zero = c.add(&c.mul(&log, &first), &zero);
    let one = c.sub(&c.mul(&log, &second), &one.shifted(-1));
    let one = c.sub(&one, &c.div(&whole(1), &at));
    let steps = 64 - (x as u64 + 1).leading_zeros() as i64;
    // The first two were summed with an error of their own, times the logarithm.
    let error = largest + top(&log).max(0) - bits as i64 + steps + 10;
    [(c.mul(&zero, &scale), error), (c.mul(&one, &scale), error)]
}
/// From two orders to N, by DLMF 10.6.1. What is above LIMIT ends it.
fn upward(c: Context, mut low: Float, mut high: Float, n: u64, x: f64, limit: i64) -> Float {
    let at = size(x);
    for k in 1..n {
        let next = c.sub(&c.div(&c.mul(&whole(2 * k), &high), &at), &low);
        low = std::mem::replace(&mut high, next);
        if top(&high) > limit {
            break;
        }
    }
    high
}
fn steps(n: u64) -> i64 {
    64 - n.leading_zeros() as i64
}
/// Above this the series would take too long.
const SERIES: f64 = 5000.0;

/// J of the order N at X.
pub fn bessel_j(n: i32, x: f64) -> f64 {
    let order = u64::from(n.unsigned_abs());
    // DLMF 10.4.1 and 10.11.1.
    let sign = if order % 2 == 1 && (n < 0) != x.is_sign_negative() { -1.0 } else { 1.0 };
    if x.is_nan() {
        return x;
    } else if x == 0.0 || x.is_infinite() {
        return if order == 0 && x == 0.0 { 1.0 } else { 0.0 * sign };
    }
    let (x, float) = (x.abs(), order as f64);
    // By DLMF 10.14.4, J is less than (x/2)^n / n!, and so than (e x / 2n)^n.
    if order > 0 && float * (std::f64::consts::E * x / 2.0 / float).log2() < -1100.0 {
        return 0.0 * sign;
    }
    sign * settle(|bits| {
        if let Some((value, _)) = bessel_far(order, x, bits) {
            return value;
        } else if x <= SERIES {
            return bessel_series(order, x, bits);
        }
        let c = nearest(bits);
        let both = |order| bessel_far(order, x, bits).expect("a place far enough").0;
        let ((zero, error), (one, _)) = (both(0), both(1));
        if float <= x {
            let error = error + 2 * steps(order) + 4;
            return (upward(c, zero, one, order, x, i64::MAX), error);
        }
        // Upward, J would drown in the error above X. So this comes down from where it is
        // nothing beside the result, and takes its size from the start.
        let at = size(x);
        // DLMF 10.19.8: from there on it falls as exp(-(2m)^(3/2) / (3 sqrt(N))) after m steps.
        let ahead = 2.0 * (bits as f64 * bits as f64 * float).cbrt();
        let mut k = order + ahead as u64 + bits as u64;
        let (mut high, mut low) = (Float::zero(false), whole(1));
        let mut found = None;
        while k > 0 {
            let next = c.sub(&c.div(&c.mul(&whole(2 * k), &low), &at), &high);
            high = std::mem::replace(&mut low, next);
            k -= 1;
            if k == order {
                found = Some(low.clone());
            }
        }
        let found = found.expect("an order on the way");
        let value = match top(&zero) >= top(&one) {
            true => c.div(&c.mul(&found, &zero), &low),
            false => c.div(&c.mul(&found, &one), &high),
        };
        let error = top(&value) - bits as i64 + 2 * steps(order) + 12;
        (value, error)
    })
}
/// Y of the order N at X.
pub fn bessel_y(n: i32, x: f64) -> f64 {
    let order = u64::from(n.unsigned_abs());
    let sign = if order % 2 == 1 && n < 0 { -1.0 } else { 1.0 };
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    } else if x == 0.0 {
        return f64::NEG_INFINITY * sign;
    } else if x.is_infinite() {
        return 0.0;
    }
    sign * settle(|bits| {
        if let Some((_, value)) = bessel_far(order, x, bits) {
            return value;
        }
        let far = |order| Some(bessel_far(order, x, bits)?.1);
        let [zero, one] = match (far(0), far(1)) {
            (Some(zero), Some(one)) => [zero, one],
            _ => second_series(x, bits),
        };
        if order == 0 {
            return zero;
        }
        let relative = zero.1.max(one.1) - top(&one.0).max(top(&zero.0));
        // The recurrence keeps the bits that the first two have.
        let value = upward(nearest(bits + 32), zero.0, one.0.clone(), order, x, 2000);
        let error = match order {
            1 => one.1,
            _ => top(&value).max(zero.1 - relative) + relative + 2 * steps(order) + 4,
        };
        (value, error)
    })
}

#[test]
fn values_of_the_published_tables() {
    // Abramowitz and Stegun, "Handbook of Mathematical Functions": tables 7.1, 7.3, 6.1, 6.4,
    // 9.1, 9.2, and 9.4, with the digits that they have.
    let near = |found: f64, table: f64, digits: i32| {
        let off = (found - table).abs() / 10f64.powi(found.abs().log10().floor() as i32);
        assert!(off < 0.6 * 10f64.powi(1 - digits), "{found} is not {table}");
    };
    near(erf(0.5), 0.5204998778, 10);
    near(erf(2.0), 0.9953222650, 10);
    near(erfc(2.0), 4.677734981e-3, 10);
    near(gamma(1.5), 0.8862269255, 10);
    near(gamma(1.25), 0.9064024771, 10);
    near(bessel_j(0, 1.0), 0.765197686557967, 15);
    near(bessel_j(1, 1.0), 0.4400505857, 10);
    near(bessel_y(0, 1.0), 0.0882569642, 9);
    near(bessel_y(1, 1.0), -0.7812128213, 10);
    near(bessel_j(0, 17.5), -0.103110398228686, 15);
    near(bessel_j(10, 10.0), 0.2074861066, 10);
    near(bessel_y(10, 10.0), -0.3598141522, 10);
    near(bessel_j(100, 100.0), 9.636667330e-2, 10);
    near(bessel_y(100, 100.0), -1.669214114e-1, 10);
    near(bessel_j(100, 1.0), 8.431828790e-189, 10);
    near(bessel_y(100, 1.0), -3.775287810e185, 10);
}
#[test]
fn the_ways_agree_where_they_meet() {
    let equal = |one: Bounded, other: Bounded| {
        let c = nearest(300);
        let off = c.sub(&one.0, &other.0);
        assert!(top(&off) <= one.1.max(other.1) + 1, "{} {} {} {}", one.0.to_f64(), top(&off), one.1, other.1);
    };
    let c = nearest(300);
    for x in [3.0, 4.0, 5.5, 8.0] {
        let (part, error) = erf_series(x, 300);
        equal((c.sub(&whole(1), &part), error + 1), erfc_fraction(x, 200));
    }
    for (n, x) in [(0, 60.0), (1, 71.5), (2, 90.0), (7, 100.25), (30, 200.0)] {
        let ((j, y), series) = (bessel_far(n, x, 128).unwrap(), bessel_series(n, x, 128));
        equal(j, series);
        if n < 2 {
            equal(y, second_series(x, 128)[n as usize].clone());
        }
    }
    // Down from above, and up from below, on both sides of the place where they change.
    let (low, high) = (bessel_j(5999, 6000.5), bessel_j(6001, 6000.5));
    let middle = bessel_j(6000, 6000.5) * 2.0 * 6000.0 / 6000.5;
    assert!(((low + high) / middle - 1.0).abs() < 1e-15);
    // DLMF 10.5.2: J(n+1) Y(n) - J(n) Y(n+1) is 2 / (pi x).
    for (n, x) in [(0, 0.001), (1, 2.5), (6, 12.0), (40, 33.0), (900, 1000.0), (3, 1e10)] {
        let cross = bessel_j(n + 1, x) * bessel_y(n, x) - bessel_j(n, x) * bessel_y(n + 1, x);
        assert!((cross * std::f64::consts::PI * x / 2.0 - 1.0).abs() < 1e-11, "{n} {x}");
    }
}
#[test]
fn the_ends_of_the_doubles() {
    let inf = f64::INFINITY;
    assert_eq!((erf(-inf), erf(5e-324), erfc(-inf), erfc(28.5)), (-1.0, 5e-324, 2.0, 0.0));
    assert_eq!((gamma(171.0), gamma(172.0)), (7.257415615307999e306, inf));
    assert!(gamma(-3.0).is_nan() && gamma(-inf).is_nan() && gamma(-200.5).is_sign_negative());
    assert_eq!((log_gamma(-inf), log_gamma(-0.0)), ((inf, 1), (inf, -1)));
    assert_eq!(log_gamma(-0.5).1, -1);
    assert_eq!((log_gamma(1e-300).0, log_gamma(1e306).0), (690.7755278982137, inf));
    // Next to a zero of each function.
    let next = 1f64.next_up();
    let second = std::f64::consts::PI.powi(2) / 12.0 * f64::EPSILON;
    assert_eq!(log_gamma(next).0, (second - 0.5772156649015329) * f64::EPSILON);
    assert_eq!((bessel_j(3, 0.0), bessel_y(3, 0.0), bessel_j(2, inf)), (0.0, -inf, 0.0));
    assert_eq!((bessel_j(2_000_000, 1.0), bessel_y(2_000_000, 1.0)), (0.0, -inf));
}
