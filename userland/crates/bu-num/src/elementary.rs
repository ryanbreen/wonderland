//! exp, log, sin, cos, atan2, and powers with one rounding. Each is worked out in fixed point
//! with some bits to spare, and with more of them until the bounds of the error are rounded
//! to the same number (Ziv, "Fast evaluation of elementary mathematical functions with
//! correctly rounded last bit", 1991). By the theorem of Lindemann, that ends for every
//! argument but the ones taken out first. The series and the constants are those of Brent
//! and Zimmermann, "Modern Computer Arithmetic", chapter 4.
use super::{
    burst,
    float::{Class, Context, Float},
    Natural,
};
use std::cell::RefCell;

/// An angle of this power of two or more takes too many digits of pi.
const LARGEST_ANGLE: i64 = 1 << 24;
/// The bits from which the series of short pieces take less time.
const BURST: usize = 3000;
const BURST_SINE: usize = 50_000;

/// A fraction in units of 2^-WIDTH, a width that goes with it. It is off by less than ERROR
/// units.
#[derive(Clone, Default)]
struct Fixed {
    negative: bool,
    size: Natural,
    error: u128,
}

impl Fixed {
    fn new(size: Natural, error: u128) -> Self {
        Self {
            negative: false,
            size,
            error,
        }
    }
    fn add(&self, b: &Self) -> Self {
        let error = self.error + b.error;
        if self.negative == b.negative {
            return Self {
                negative: self.negative,
                size: self.size.add(&b.size),
                error,
            };
        }
        if self.size >= b.size {
            Self {
                negative: self.negative,
                size: self.size.sub(&b.size),
                error,
            }
        } else {
            Self {
                negative: b.negative,
                size: b.size.sub(&self.size),
                error,
            }
        }
    }
    fn negated(self) -> Self {
        Self {
            negative: !self.negative,
            ..self
        }
    }
    /// With N bits less.
    fn cut(&self, n: usize) -> Self {
        Self {
            negative: self.negative,
            size: self.size.shr(n),
            error: (self.error >> n.min(127)) + 2,
        }
    }
    /// This times 2^EXPONENT, if the bounds agree. ALSO is the sign of something else.
    fn settled(&self, context: Context, also: bool, exponent: i64) -> Option<Float> {
        let error = Natural::from(self.error);
        if self.size <= error {
            return None;
        }
        let low = self.size.sub(&error);
        context.settled(self.negative != also, &low, 2 * self.error, exponent)
    }
}

/// The bits of a fraction are whole limbs.
fn width(bits: usize) -> usize {
    bits.next_multiple_of(64)
}

/// A sum of a series by halves: the product of what divides its terms, and the sum times it.
fn atanh_parts(from: u64, to: u64, square: &Natural) -> (Natural, Natural, Natural) {
    if to - from == 1 {
        let odd = Natural::from(2 * from + 1);
        return (square.clone(), odd, 1u64.into());
    }
    let middle = from + (to - from) / 2;
    let (q1, b1, t1) = atanh_parts(from, middle, square);
    let (q2, b2, t2) = atanh_parts(middle, to, square);
    let t = t1.mul(&b2).mul(&q2).add(&b1.mul(&t2));
    (q1.mul(&q2), b1.mul(&b2), t)
}
/// log(2) = 18 atanh(1/26) - 2 atanh(1/4801) + 8 atanh(1/8749), too small by less than a
/// unit of 2^-WIDTH.
fn log_of_two(width: usize) -> Natural {
    let spare = width + 64;
    let atanh = |n: u64| {
        // Term K is 1 / ((2K + 1) N^(2K + 1)).
        let terms = spare as u64 / (2 * u64::from(n.ilog2())) + 1;
        let (q, b, t) = atanh_parts(0, terms, &(n * n).into());
        t.mul_small(n).shl(spare).div_rem(&q.mul(&b)).0
    };
    let sum = atanh(26).mul_small(18).add(&atanh(8749).mul_small(8));
    let sum = sum.sub(&atanh(4801).add(&1u64.into()).mul_small(2));
    sum.shr(64)
}

/// P, Q, and T of Chudnovsky's series for 1/pi, split in halves (Haible and Papanikolaou,
/// "Fast multiprecision evaluation of series of rational numbers", 1998). T has a sign.
fn pi_parts(from: u64, to: u64) -> (Natural, Natural, Fixed) {
    if to - from == 1 {
        let term = Natural::from(13_591_409 + 545_140_134 * u128::from(from));
        if from == 0 {
            return (1u64.into(), 1u64.into(), Fixed::new(term, 0));
        }
        let p = Natural::from(6 * from - 5)
            .mul_small(2 * from - 1)
            .mul_small(6 * from - 1);
        // 640320^3 / 24
        let q = Natural::from(from)
            .mul_small(from)
            .mul_small(from)
            .mul_small(10_939_058_860_032_000);
        let t = Fixed {
            negative: from % 2 == 1,
            size: p.mul(&term),
            error: 0,
        };
        return (p, q, t);
    }
    let middle = from + (to - from) / 2;
    let (p1, q1, t1) = pi_parts(from, middle);
    let (p2, q2, t2) = pi_parts(middle, to);
    let times = |t: Fixed, by: &Natural| Fixed {
        size: t.size.mul(by),
        ..t
    };
    let t = times(t1, &q2).add(&times(t2, &p1));
    (p1.mul(&p2), q1.mul(&q2), t)
}
/// Pi, too small by less than a unit of 2^-WIDTH, or at most a little too large.
fn pi(width: usize) -> Natural {
    let spare = width + 64;
    // Each term has 47 bits more.
    let (_, q, t) = pi_parts(0, spare as u64 / 47 + 2);
    let root = Natural::from(10_005u64).shl(2 * spare).sqrt().0;
    let pi = q.mul_small(426_880).mul(&root).div_rem(&t.size).0;
    pi.shr(64)
}

/// One of the constants, kept with as many bits as were ever asked for.
fn constant(kept: &RefCell<(usize, Natural)>, find: fn(usize) -> Natural, width: usize) -> Fixed {
    let mut kept = kept.borrow_mut();
    if kept.0 < width {
        // The next call may ask for a little more.
        let width = width + width / 4 + 128;
        *kept = (width, find(width));
    }
    Fixed::new(kept.1.shr(kept.0 - width), 2)
}
thread_local! {
    static LOG_OF_TWO: RefCell<(usize, Natural)> = RefCell::default();
    static PI: RefCell<(usize, Natural)> = RefCell::default();
}

/// The bits that go with a product of two fractions.
fn product(a: &Natural, b: &Natural, width: usize) -> Natural {
    a.mul(b).moved_down(width)
}

/// The halvings of an argument for WIDTH bits. Each saves terms of the series, and takes a
/// square in the end.
fn halvings(width: usize) -> usize {
    (1.75 * (width as f64).cbrt()) as usize
}
/// The terms i of x^i/(d(1) .. d(i)) with the same rest of i/4, added up, for a fraction X
/// below 2^-SMALL. Each sum is too small by less than eight units for each term.
fn exponential_series(
    x: &Natural,
    small: usize,
    width: usize,
    divisor: impl Fn(u64) -> u64,
) -> [Natural; 4] {
    // The powers of X up to x^GROUP, which every term makes from the ones before. The divisors
    // take some bits more off each term.
    let terms = width / (small + 4) + 1;
    let fours = (terms / 2).isqrt().div_ceil(4).max(1);
    let square = product(x, x, width);
    let fourth = product(&square, &square, width);
    let mut power = fourth.clone();
    for i in (0..fours.ilog2()).rev() {
        power = product(&power, &power, width);
        if fours >> i & 1 == 1 {
            power = product(&power, &fourth, width);
        }
    }
    let mut sums = vec![Natural::default(); 4 * fours];
    let mut term = Natural::power_of_two(width);
    let mut i = 0u64;
    'all: loop {
        // x^i without the part of X that the place of the sum stands for.
        for sum in &mut sums {
            if i != 0 {
                term = term.divided(divisor(i)).0;
            }
            if term.is_zero() {
                break 'all;
            }
            *sum = std::mem::take(sum).plus(&term);
            i += 1;
        }
        term = product(&term, &power, width);
    }
    // Horner's scheme for each rest, in powers of x^4.
    let found = [0, 1, 2, 3].map(|rest| {
        let mut sum = Natural::default();
        for part in sums.iter().skip(rest).step_by(4).rev() {
            sum = product(&sum, &fourth, width).plus(part);
        }
        sum
    });
    let [first, second, third, fourth] = found;
    [
        first,
        product(&second, x, width),
        product(&third, &square, width),
        product(&fourth, &product(&square, x, width), width),
    ]
}

/// e^X for a fraction from 0 to 1.
fn exp_fixed(x: &Fixed, width: usize) -> Fixed {
    if width >= BURST {
        return Fixed::new(burst::exp(&x.size, 0, width), 2 + 4 * x.error);
    }
    let halved = halvings(width);
    let lost = self::width(halved + width.ilog2() as usize + 20);
    let width = width + lost;
    let sums = exponential_series(&x.size.shl(lost - halved), halved, width, |i| i);
    let mut y = sums[0].add(&sums[1]).add(&sums[2]).add(&sums[3]);
    // Each square doubles the error over the number, which stays below 3.
    for _ in 0..halved {
        y = product(&y, &y, width);
    }
    Fixed::new(y.shr(lost), 2 + 4 * x.error)
}
/// The sine and one minus the cosine of a fraction from 0 to 2.
fn sine_fixed(x: &Fixed, width: usize) -> (Fixed, Fixed) {
    if width >= BURST_SINE {
        let (sine, rest) = burst::sine(&x.size, width);
        let error = 2 + 2 * x.error;
        return (Fixed::new(sine, error), Fixed::new(rest, error));
    }
    let halved = halvings(width) / 2 + 1;
    // The cosine has the bits of the sine that a small fraction lacks in front.
    let zeros = (width + 1).saturating_sub(x.size.bits());
    let lost = self::width(2 * halved + zeros + width.ilog2() as usize + 20);
    let width = width + lost;
    let square = x.size.square().shl(2 * lost - 2 * halved).shr(width);
    let sums = exponential_series(&square, 2 * halved - 2, width, |i| 2 * i * (2 * i - 1));
    // 1 - cos(x) = x^2/2 - x^4/24 and so on. The first term is 1.
    let one = Natural::power_of_two(width);
    let mut rest = sums[1].add(&sums[3]).sub(&sums[2]).sub(&sums[0].sub(&one));
    // 1 - cos(2x) = 4 r - 2 r^2
    for _ in 0..halved {
        rest = rest.shl(2).sub(&product(&rest, &rest, width - 1));
    }
    let sine = rest.shl(width + 1).sub(&rest.square()).sqrt().0;
    let error = 2 + 2 * x.error;
    (
        Fixed::new(sine.shr(lost), error),
        Fixed::new(rest.shr(lost), error),
    )
}

/// The logarithm of a fraction M from 0.75 to 1.5.
fn log_fixed(m: &Fixed, width: usize) -> Fixed {
    // The first bits come from a logarithm of a sixth of the width, and the others from the
    // first terms of a series.
    let near = if width <= 512 {
        let below = width - 60;
        let lead = m.size.shr(below).to_u64().unwrap_or(0) as f64;
        let log = (lead / (1u64 << 60) as f64).ln();
        Fixed {
            negative: log < 0.,
            size: Natural::from((log.abs() * (1u64 << 60) as f64) as u64).shl(below),
            error: 0,
        }
    } else {
        let half = self::width(width / 6 + 32);
        let less = width - half;
        let log = log_fixed(&Fixed::new(m.size.shr(less), 0), half);
        Fixed {
            size: log.size.shl(less),
            error: 0,
            ..log
        }
    };
    // m = e^near (1 + d), and M is e^-near times that.
    let one = Natural::power_of_two(width);
    let (power, double) = if near.negative {
        (exp_fixed(&near.clone().negated(), width), 0)
    } else {
        // 2 e^-near
        let two = LOG_OF_TWO.with(|kept| constant(kept, log_of_two, width));
        let rest = Fixed::new(two.size.sub(&near.size), two.error);
        (exp_fixed(&rest, width), 1)
    };
    let whole = m.size.mul(&power.size).shr(width + double);
    let d = Fixed::new(whole, 2 * power.error + 3 * m.error + 2).add(&Fixed {
        negative: true,
        size: one,
        error: 0,
    });
    // log(1 + d) = d - d^2/2 + d^3/3 and so on, where D is tiny.
    let mut sum = near.add(&d);
    let mut power = d.size.clone();
    let mut i = 2;
    loop {
        power = product(&power, &d.size, width);
        let term = power.div_small(i).0;
        sum.error += 2;
        if term.is_zero() {
            break;
        }
        sum = sum.add(&Fixed {
            negative: d.negative || i % 2 == 0,
            size: term,
            error: 0,
        });
        i += 1;
    }
    sum.error += 2 * d.error;
    sum
}

/// The angle from 0 to pi/4 whose tangent is the fraction T.
fn atan_fixed(t: &Fixed, width: usize) -> Fixed {
    let near = if width <= 512 {
        let below = width - 60;
        let lead = t.size.shr(below).to_u64().unwrap_or(0) as f64;
        let angle = (lead / (1u64 << 60) as f64).atan();
        Natural::from((angle * (1u64 << 60) as f64) as u64).shl(below)
    } else {
        let half = self::width(width / 6 + 32);
        let less = width - half;
        let angle = atan_fixed(&Fixed::new(t.size.shr(less), 0), half);
        angle.size.shl(less)
    };
    let near = Fixed::new(near, 0);
    let (sine, rest) = sine_fixed(&near, width);
    let cosine = Natural::power_of_two(width).sub(&rest.size);
    // The tangent of the rest: (t cos - sin) / (cos + t sin). The divisor is at least 1.
    let error = 2 * sine.error + 2 * rest.error + 2 * t.error + 2;
    let up = Fixed::new(product(&t.size, &cosine, width), 0).add(&Fixed {
        negative: true,
        size: sine.size.clone(),
        error: 0,
    });
    let down = cosine.add(&product(&t.size, &sine.size, width));
    let z = up.size.shl(width).div_rem(&down).0;
    let square = product(&z, &z, width);
    let mut sum = near.add(&Fixed {
        negative: up.negative,
        size: z.clone(),
        error: 2 * error + 2,
    });
    let mut power = z;
    let mut i = 3;
    loop {
        power = product(&power, &square, width);
        let term = power.div_small(i).0;
        sum.error += 2;
        if term.is_zero() {
            break;
        }
        sum = sum.add(&Fixed {
            negative: up.negative != (i % 4 == 3),
            size: term,
            error: 0,
        });
        i += 2;
    }
    sum
}

impl Float {
    /// The size of this number with WIDTH bits after the point.
    fn fixed(&self, width: usize) -> Fixed {
        let shift = self.exponent + width as i64;
        if shift >= 0 {
            return Fixed::new(self.digits.shl(shift as usize), 0);
        }
        let shift = usize::try_from(shift.unsigned_abs()).unwrap_or(usize::MAX);
        Fixed::new(self.digits.shr(shift), 1)
    }
}

impl Context {
    /// A number next to one, on the side of zero if LESS.
    fn beside_one(self, less: bool) -> Float {
        let bits = self.precision + 4;
        let one = Natural::power_of_two(bits);
        let digits = if less { one.sub(&1u64.into()) } else { one };
        self.rounded(false, digits, -(bits as i64), true)
    }
    /// A finite number that is not zero, a little less in size: by less than the part
    /// 2^BELOW of it. None if that can matter.
    fn a_little_less(self, x: &Float, below: i64) -> Option<Float> {
        let bits = x.digits.bits() as i64;
        // Digits past the half of the last one, all in front of the difference.
        let room = (self.precision as i64 + 3 - bits).max(0);
        if bits + room > -below {
            return None;
        }
        let digits = x.digits.shl(room as usize).sub(&1u64.into());
        Some(self.rounded(x.negative, digits, x.exponent - room, true))
    }

    /// e^X for the fraction X, which FIND gives in any width.
    fn exponential(self, find: impl Fn(usize) -> Fixed) -> Float {
        let mut spare = 64;
        loop {
            let width = self::width(self.precision + spare);
            let x = find(width);
            // A small argument may have few bits, which the rest of a division would not.
            let whole = x.size.bits().saturating_sub(width);
            if width >= BURST && whole <= 3 {
                let mut y = burst::exp(&x.size, whole, width);
                let mut error = 2 + (x.error << (3 << whole));
                if x.negative {
                    y = Natural::power_of_two(2 * width).div_rem(&y).0;
                    error += 1;
                }
                let power = Fixed::new(y, error);
                if let Some(found) = power.settled(self, false, -(width as i64)) {
                    return found;
                }
                spare *= 2;
                continue;
            }
            // The whole powers of two, for which log(2) needs as many bits more.
            let more = (x.size.bits() + 8).saturating_sub(width);
            let (count, rest) = if more == 0 && !x.negative {
                (0, x)
            } else {
                let two = LOG_OF_TWO.with(|kept| constant(kept, log_of_two, width + more));
                let size = x.size.shl(more);
                let (count, rest) = size.div_rem(&two.size);
                let count = count.to_u64().unwrap_or(u64::MAX);
                let (count, rest) = if x.negative {
                    (-(count as i64) - 1, two.size.sub(&rest))
                } else {
                    (count as i64, rest)
                };
                // Each of the whole ones is off by the error of log(2).
                let rest = Fixed::new(rest, 2 << more).cut(more);
                (count, Fixed::new(rest.size, rest.error + x.error))
            };
            let power = exp_fixed(&rest, width);
            if let Some(found) = power.settled(self, false, count - width as i64) {
                return found;
            }
            spare *= 2;
        }
    }
    pub fn exp(self, x: &Float) -> Float {
        match (x.class, x.negative) {
            (Class::Nan, _) => return x.clone(),
            (Class::Zero, _) | (Class::Infinite, true) => {
                let zero = Float::zero(false);
                let one = Float::whole(false, 1u64.into());
                return if x.is_zero() { one } else { zero };
            }
            (Class::Infinite, false) => return x.clone(),
            _ => {}
        }
        let top = x.top();
        if top < -(self.precision as i64 + 5) {
            return self.beside_one(x.negative);
        }
        if top > 40 {
            return self.far(false, !x.negative);
        }
        self.exponential(|width| {
            let size = x.fixed(width);
            Fixed {
                negative: x.negative,
                ..size
            }
        })
    }
    /// A number that is above all others, or below them and not zero.
    fn far(self, negative: bool, large: bool) -> Float {
        let exponent = if large { 1 << 40 } else { -(1 << 40) };
        self.rounded(negative, 1u64.into(), exponent, true)
    }

    /// The logarithm of the size of X with at least WIDTH bits after the point. X is not one,
    /// and takes as many bits more as the logarithm has zeros there.
    fn log_of(self, x: &Float, width: usize) -> Fixed {
        let bits = x.digits.bits();
        // Both of the highest bits, or a number from 1 to 1.5.
        let count = if bits > 1 && x.digits.bit(bits - 2) {
            x.top()
        } else {
            x.top() - 1
        };
        let part = Float {
            exponent: x.exponent - count,
            ..x.clone()
        };
        let log = log_fixed(&part.fixed(width), width);
        if count == 0 {
            return log;
        }
        let two = LOG_OF_TWO.with(|kept| constant(kept, log_of_two, width));
        Fixed {
            negative: count < 0,
            size: two.size.mul_small(count.unsigned_abs()),
            error: 2 * u128::from(count.unsigned_abs()),
        }
        .add(&log)
    }
    /// The zeros after the point of the logarithm of the size of X, or none.
    fn zeros_of_log(self, x: &Float) -> usize {
        let one = Float::whole(false, 1u64.into());
        let bits = x.digits.bits() + 2;
        let size = Float {
            negative: false,
            ..x.clone()
        };
        let distance = Context::new(bits, self.round).sub(&size, &one);
        (1 - distance.top()).max(0) as usize
    }
    fn is_one(x: &Float) -> bool {
        x.class == Class::Finite && x.top() == 1 && {
            x.digits.trailing_zeros() + 1 == x.digits.bits()
        }
    }
    pub fn log(self, x: &Float) -> Float {
        match x.class {
            Class::Nan => return x.clone(),
            Class::Zero => return Float::infinity(true),
            _ if x.negative => return Float::nan(),
            Class::Infinite => return x.clone(),
            _ if Self::is_one(x) => return Float::zero(false),
            _ => {}
        }
        let zeros = self.zeros_of_log(x);
        let mut spare = 64;
        loop {
            let width = self::width(self.precision + zeros + spare);
            let log = self.log_of(x, width);
            if let Some(found) = log.settled(self, false, -(width as i64)) {
                return found;
            }
            spare *= 2;
        }
    }

    /// The sine, or the cosine. None if X is too large.
    fn wave(self, x: &Float, cosine: bool) -> Option<Float> {
        let top = x.top();
        if cosine && 2 * top < -(self.precision as i64 + 5) {
            return Some(self.beside_one(true));
        }
        if !cosine && top < 0 {
            // x - x^3/6 and so on
            if let Some(found) = self.a_little_less(x, 2 * top - 2) {
                return Some(found);
            }
        }
        if top > LARGEST_ANGLE {
            return None;
        }
        let large = top.max(0) as usize;
        let mut spare = 64 + if cosine { 0 } else { (-top).max(0) as usize };
        loop {
            let width = self::width(self.precision + spare);
            // The bits before the point take as many of pi.
            let more = self::width(large + 8);
            let pi = PI.with(|kept| constant(kept, pi, width + more - 1));
            let (quarters, rest) = x.fixed(width + more).size.div_rem(&pi.size);
            let quarter = quarters.low_bits(2).to_u64().unwrap_or(0) + u64::from(cosine);
            let (sine, rest) = sine_fixed(&Fixed::new(rest.shr(more), 4), width);
            let found = if quarter % 2 == 0 {
                sine
            } else {
                let one = Fixed::new(Natural::power_of_two(width), 0);
                one.add(&rest.negated())
            };
            let negative = (quarter / 2 % 2 == 1) != (x.negative && !cosine);
            if let Some(found) = found.settled(self, negative, -(width as i64)) {
                return Some(found);
            }
            // A result next to zero lacks the bits in front of its first one.
            spare = 2 * spare + width.saturating_sub(found.size.bits());
        }
    }
    /// None if X is so large that its place on the circle takes too long to find.
    pub fn sin(self, x: &Float) -> Option<Float> {
        match x.class {
            Class::Nan | Class::Zero => Some(x.clone()),
            Class::Infinite => Some(Float::nan()),
            Class::Finite => self.wave(x, false),
        }
    }
    pub fn cos(self, x: &Float) -> Option<Float> {
        match x.class {
            Class::Nan => Some(x.clone()),
            Class::Zero => Some(Float::whole(false, 1u64.into())),
            Class::Infinite => Some(Float::nan()),
            Class::Finite => self.wave(x, true),
        }
    }

    /// The angle of the point (X, Y).
    pub fn atan2(self, y: &Float, x: &Float) -> Float {
        use Class::*;
        if x.is_nan() || y.is_nan() {
            return if y.is_nan() { y } else { x }.clone();
        }
        // The size of the angle in quarters of pi, if it is one of a few.
        let quarters = match (y.class, x.class) {
            (Zero, _) if x.negative => 4,
            (Zero, _) => return y.clone(),
            (_, Zero) => 2,
            (Infinite, Infinite) if x.negative => 3,
            (Infinite, Infinite) => 1,
            (Infinite, _) => 2,
            (_, Infinite) if x.negative => 4,
            (_, Infinite) => return Float::zero(y.negative),
            _ => 0,
        };
        let steep = y.compare_size(x).is_gt();
        let (low, high) = if steep { (x, y) } else { (y, x) };
        let apart = high.top() - low.top();
        // y/x (1 - (y/x)^2/3) and so on: the first bits are those of the quotient.
        let small = quarters == 0 && !steep && !x.negative;
        if small {
            let mut bits = self.precision + 8;
            while (bits as i64) < 2 * apart - 4 {
                let shift = (bits + high.digits.bits()).saturating_sub(low.digits.bits());
                let (q, rest) = low.digits.shl(shift).div_rem(&high.digits);
                let exponent = low.exponent - high.exponent - shift as i64;
                let width = 1 + u128::from(!rest.is_zero());
                let q = q.sub(&1u64.into());
                if let Some(found) = self.settled(y.negative, &q, width, exponent) {
                    return found;
                }
                bits *= 2;
            }
        }
        let mut spare = 64
            + if small {
                apart.unsigned_abs() as usize + 1
            } else {
                0
            };
        loop {
            let width = self::width(self.precision + spare);
            let turn = |n: u64| {
                let pi = PI.with(|kept| constant(kept, pi, width));
                Fixed::new(pi.size.mul_small(n).shr(2), 4)
            };
            let angle = if quarters != 0 {
                turn(quarters)
            } else {
                let shift = low.exponent - high.exponent + width as i64;
                let (up, down) = if shift >= 0 {
                    (low.digits.shl(shift as usize), high.digits.clone())
                } else if shift.unsigned_abs() < 1 << 40 && -shift <= low.digits.bits() as i64 {
                    let shift = shift.unsigned_abs() as usize;
                    (low.digits.clone(), high.digits.shl(shift))
                } else {
                    // Less than a unit.
                    (Natural::default(), 1u64.into())
                };
                let angle = atan_fixed(&Fixed::new(up.div_rem(&down).0, 1), width);
                match (steep, x.negative) {
                    (false, false) => angle,
                    (false, true) => turn(4).add(&angle.negated()),
                    (true, false) => turn(2).add(&angle.negated()),
                    (true, true) => turn(2).add(&angle),
                }
            };
            if let Some(found) = angle.settled(self, y.negative, -(width as i64)) {
                return found;
            }
            spare *= 2;
        }
    }

    /// X to the power of Y.
    pub fn pow(self, x: &Float, y: &Float) -> Float {
        use Class::*;
        let one = Float::whole(false, 1u64.into());
        if y.is_zero() || Self::is_one(x) && !x.negative {
            return one;
        }
        if x.is_nan() || y.is_nan() {
            return if x.is_nan() { x } else { y }.clone();
        }
        // The sign that an odd power keeps.
        let negative = x.negative
            && y.class == Finite
            && y.is_whole()
            && y.exponent + y.digits.trailing_zeros() as i64 == 0;
        let extreme = |large: bool| {
            if large {
                Float::infinity(negative)
            } else {
                Float::zero(negative)
            }
        };
        if x.class != Finite {
            return extreme((x.class == Infinite) != y.negative);
        }
        if y.class == Infinite {
            if Self::is_one(x) {
                return one;
            }
            return extreme((x.top() > 0) != y.negative);
        }
        if x.negative && !y.is_whole() {
            return Float::nan();
        }
        if Self::is_one(x) {
            return Float { negative, ..one };
        }
        if let Some(found) = self.exact_power(x, y, negative) {
            return found;
        }
        // The rounding goes by the sign of the result.
        let mirrored = if negative { self.mirrored() } else { self };
        // The size of the logarithm says when the result is out of range, or next to one.
        let zeros = self.zeros_of_log(x);
        let rough = self.log_of(x, self::width(zeros + 64));
        let grows = rough.negative == y.negative;
        let log_top = rough.size.bits() as i64 - self::width(zeros + 64) as i64;
        let top = log_top + y.top();
        if top > 40 {
            return self.far(negative, grows);
        }
        if top < -(self.precision as i64 + 5) {
            let near = mirrored.beside_one(!grows);
            return Float { negative, ..near };
        }
        let found = mirrored.exponential(|width| {
            // As many bits more as Y has before the point.
            let more = self::width(y.top().max(0) as usize + 2);
            let log = self.log_of(x, width + more);
            // log * y / 2^more, with the exponent of Y.
            let size = log.size.mul(&y.digits);
            let shift = more as i64 - y.exponent;
            let size = if shift >= 0 {
                size.shr(shift as usize)
            } else {
                size.shl(shift.unsigned_abs() as usize)
            };
            let left = more as i64 - y.top();
            Fixed {
                negative: !grows,
                size,
                error: (log.error >> left.clamp(0, 127)) + 2,
            }
        });
        Float { negative, ..found }
    }
    /// A power that is a number of this precision or in the middle of two, and others that
    /// take no more time that way.
    fn exact_power(self, x: &Float, y: &Float, negative: bool) -> Option<Float> {
        let zeros = x.digits.trailing_zeros();
        let mut odd = x.digits.shr(zeros);
        let mut exponent = x.exponent + zeros as i64;
        let zeros = y.digits.trailing_zeros();
        let count = y.digits.shr(zeros);
        let mut scale = y.exponent + zeros as i64;
        // Y is COUNT * 2^SCALE. A power to a half is exact for a square.
        while scale < 0 {
            if exponent % 2 != 0 {
                return None;
            }
            let (root, rest) = odd.sqrt();
            if !rest.is_zero() {
                return None;
            }
            // One is a square as often as its exponent allows.
            if root == odd {
                let halves = exponent.trailing_zeros().min(63);
                if i64::from(halves) < -scale {
                    return None;
                }
                exponent >>= -scale;
                scale = 0;
                break;
            }
            odd = root;
            exponent /= 2;
            scale += 1;
        }
        let far = |large: bool| Some(self.far(negative, large));
        let grows = (x.top() > 0) != y.negative;
        let bits = odd.bits();
        let count = if scale < 64 {
            count.shl(scale as usize).to_u64()
        } else {
            None
        };
        let limit = self.precision as u64 + 64;
        let Some(count) = count.filter(|&n| n < 1 << 31) else {
            // A power of two of that size is out of range.
            return if bits == 1 { far(grows) } else { None };
        };
        if bits > 1 && count.saturating_mul(bits as u64 - 1) > limit {
            return None;
        }
        let power = if bits == 1 {
            odd
        } else {
            odd.pow(count as usize)
        };
        let exponent = exponent * count as i64;
        if !y.negative {
            return Some(self.rounded(negative, power, exponent, false));
        }
        let shift = power.bits() + self.precision + 2;
        let (q, rest) = Natural::power_of_two(shift).div_rem(&power);
        let exponent = -exponent - shift as i64;
        Some(self.rounded(negative, q, exponent, !rest.is_zero()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::float::{tests::Random, Round};
    use std::cmp::Ordering;

    type Function = fn(Context, &Float, &Float) -> Float;
    type Named = (&'static str, Function, fn(f64, f64) -> f64);
    const FUNCTIONS: [Named; 6] = [
        ("exp", |c, x, _| c.exp(x), |x, _| x.exp()),
        ("log", |c, x, _| c.log(x), |x, _| x.ln()),
        ("sin", |c, x, _| c.sin(x).unwrap(), |x, _| x.sin()),
        ("cos", |c, x, _| c.cos(x).unwrap(), |x, _| x.cos()),
        ("atan2", |c, x, y| c.atan2(x, y), f64::atan2),
        ("pow", |c, x, y| c.pow(x, y), f64::powf),
    ];

    /// Numbers of a few bits or many, near zero, near one, and large.
    fn number(random: &mut Random) -> Float {
        let context = Context::new(1 + random.next() as usize % 300, Round::Nearest);
        let digits = Natural::from(random.next() >> (random.next() % 64)).add(&1u64.into());
        let negative = random.next() % 3 == 0;
        let one = Float::whole(false, 1u64.into());
        let bits = digits.bits() as i64;
        let exponent = match random.next() % 6 {
            0 => -bits - (random.next() % 200) as i64,
            1 => -bits + (random.next() % 30) as i64,
            _ => -bits + (random.next() % 6) as i64,
        };
        let n = context.rounded(negative, digits, exponent, false);
        let n = context.div(&n, &Float::from((1 + random.next() % 3) as f64));
        match random.next() % 6 {
            0 => Context::new(500, Round::Nearest).add(&one, &n),
            1 => Context::new(500, Round::Nearest).add(&one, &n).negated(),
            2 => Float::whole(negative, (random.next() % 50).into()),
            _ => n,
        }
    }

    /// A result does not depend on the precision that it is worked out in, and is close to
    /// that of the library.
    #[test]
    fn functions_are_rounded_once() {
        let mut random = Random(5);
        for i in 0..6000 {
            let (x, y) = (number(&mut random), number(&mut random));
            let (name, function, library) = FUNCTIONS[i % FUNCTIONS.len()];
            let long = function(Context::new(1100, Round::Zero), &x, &y);
            let what = format!("{name} {:e} {:e}", x.to_f64(), y.to_f64());
            let expected = library(x.to_f64(), y.to_f64());
            let found = long.to_f64();
            if long.is_nan() || expected.is_nan() {
                assert!(long.is_nan() || x.top() > 1000, "{what}");
                continue;
            }
            let inexact = x.precision() > 53 || y.precision() > 53;
            let near = (found - expected).abs() <= expected.abs() * 1e-13;
            assert!(
                near || found == expected || inexact,
                "{what}: {found:e} {expected:e}"
            );
            for round in [
                Round::Nearest,
                Round::Zero,
                Round::Up,
                Round::Down,
                Round::Away,
            ] {
                let precision = 1 + random.next() as usize % 1000;
                let context = Context::new(precision, round);
                let found = function(context, &x, &y);
                let expected = if long.is_finite() && !long.is_zero() && long.top().abs() < 1 << 29
                {
                    let rest = long.digits.bits() > 1090;
                    let digits = long.digits.clone();
                    context.rounded(long.negative, digits, long.exponent, rest)
                } else {
                    continue;
                };
                assert_eq!(
                    found.compare(&expected),
                    Some(Ordering::Equal),
                    "{what} {precision} {round:?}"
                );
            }
        }
    }

    /// The series of short pieces and the ones of the whole fraction, for fractions of a few
    /// bits or many, and with zeros in front.
    #[test]
    fn pieces_make_the_same_sums() {
        let mut random = Random(7);
        let close = |a: &Natural, b: &Natural| {
            let apart = if a > b { a.sub(b) } else { b.sub(a) };
            apart <= 4u64.into()
        };
        for i in 0..120 {
            let width = self::width([600, 1500, 2900][i % 3]);
            let limbs = (0..width / 64).map(|_| match random.next() % 3 {
                0 => 0,
                1 => u64::MAX,
                _ => random.next(),
            });
            let mut x = Natural::new(limbs.collect());
            if i % 4 == 1 {
                x = x.shr(width - 20).shl(width - 20);
            }
            if i % 4 == 2 {
                x = x.shr(random.next() as usize % width);
            }
            let all = Fixed::new(x.clone(), 0);
            let power = exp_fixed(&all, width).size;
            assert!(close(&burst::exp(&x, 0, width), &power), "{i}");
            // The square of it, from twice the fraction.
            let square = product(&power, &power, width);
            let double = burst::exp(&x.shl(1), 1, width);
            assert!(close(&double.shr(4), &square.shr(4)), "{i}");
            let (sine, rest) = sine_fixed(&all, width);
            let found = burst::sine(&x, width);
            assert!(
                close(&found.0, &sine.size) && close(&found.1, &rest.size),
                "{i}"
            );
        }
    }

    /// (-1 - 2^-112)^40 is a little more than one.
    #[test]
    fn a_power_next_to_one_has_its_side() {
        let context = Context::new(113, Round::Down);
        let x = context.sub(&Float::from(-1.), &Float::from(2f64.powi(-112)));
        let power = context.pow(&x, &Float::from(40.));
        assert_eq!(power.compare(&Float::from(1.)), Some(Ordering::Greater));
    }

    #[test]
    fn long_results_agree_with_each_other() {
        let digits = |n: &Float| String::from_utf8(n.digits(50, Round::Nearest).0).unwrap();
        let one = Float::whole(false, 1u64.into());
        for bits in [200, 3000, 40_000] {
            let context = Context::new(bits, Round::Nearest);
            // The numbers of the reference works, to fifty digits.
            assert_eq!(
                digits(&context.exp(&one)),
                "27182818284590452353602874713526624977572470937000"
            );
            let pi = context.atan2(&Float::zero(false), &one.clone().negated());
            assert_eq!(
                digits(&pi),
                "31415926535897932384626433832795028841971693993751"
            );
            let two = Float::whole(false, 2u64.into());
            assert_eq!(
                digits(&context.log(&two)),
                "69314718055994530941723212145817656807550013436026"
            );
            let third = context.div(&one, &Float::whole(false, 3u64.into()));
            let close = |a: &Float, b: &Float| {
                let apart = context.sub(a, b);
                apart.is_zero() || apart.top() < b.top() - bits as i64 + 8
            };
            assert!(close(&context.log(&context.exp(&third)), &third));
            let (sin, cos) = (context.sin(&third).unwrap(), context.cos(&third).unwrap());
            assert!(close(&context.atan2(&sin, &cos), &third));
            let root = context.pow(&two, &third);
            assert!(close(
                &context.pow(&root, &Float::whole(false, 3u64.into())),
                &two
            ));
        }
    }
}
