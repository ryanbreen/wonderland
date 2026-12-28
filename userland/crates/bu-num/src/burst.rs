//! The exponential series and those of the sine and the cosine for a fraction of many bits.
//!
//! The fraction is a sum of pieces, each with as many bits as all before it. A piece is a
//! short number over a power of two, the terms of its series are fractions with short parts,
//! and those are added up by halves, so that long numbers only meet long ones (Brent, "The
//! complexity of multiple-precision arithmetic", 1976; Haible and Papanikolaou, "Fast
//! multiprecision evaluation of series of rational numbers", 1998). The functions of the
//! sum come from those of the pieces.
use super::Natural;

/// The halvings of the argument, each of which takes products of the full width in the end.
const HALVED: usize = 16;
/// The bits that the pieces and the doublings lose, and some more.
const LOST: usize = HALVED + 32;
/// Terms that are added up one after another.
const RUN: usize = 8;

/// The sum over i from 1 to N of X^i / (d(1) d(2) .. d(i)), with alternating signs if
/// ALTERNATE, for X = P / 2^SHIFT.
struct Series<'a> {
    divisor: &'a dyn Fn(u64) -> u64,
    alternate: bool,
    shift: usize,
    /// P^i for i up to RUN, or to the terms that every run has.
    powers: Vec<Natural>,
    run: usize,
}

impl Series<'_> {
    /// The product of the divisors of a block of terms, and the sum of the block times that
    /// and times 2^SHIFT for each term. The first term counts as positive. SQUARES has the
    /// power of P for each half, the longest last.
    fn block(&self, from: usize, squares: &[Natural]) -> (Natural, Natural) {
        let Some((power, lower)) = squares.split_last() else {
            let mut all = Natural::from(1u64);
            let mut sum = Natural::default();
            for (i, power) in self.powers.iter().enumerate() {
                let d = (self.divisor)((from + i) as u64 + 1);
                let next = sum.mul_small(d).shl(self.shift);
                sum = if self.alternate && i % 2 == 1 {
                    next.sub(power)
                } else {
                    next.add(power)
                };
                all = all.mul_small(d);
            }
            return (all, sum);
        };
        // The terms of a half are even in number, so that the second one begins positive.
        let half = self.run << lower.len();
        let (d1, s1) = self.block(from, lower);
        let (d2, s2) = self.block(from + half, lower);
        let first = s1.mul(&d2).shl(half * self.shift);
        (d1.mul(&d2), first.add(&s2.mul(power)))
    }
}

/// The sum of the series for X = P / 2^SHIFT below 2^-SMALL in units of 2^-WIDTH, too small
/// by less than three of them.
fn series(
    p: &Natural,
    shift: usize,
    small: usize,
    width: usize,
    alternate: bool,
    divisor: &dyn Fn(u64) -> u64,
) -> Natural {
    // The rest after N terms is below 2^-SMALL(N + 1) over the divisors so far.
    let (mut terms, mut bits) = (0usize, 0.);
    while bits < width as f64 + 1. {
        terms += 1;
        bits = bits.max(0.) + small as f64 + (divisor(terms as u64) as f64).log2();
    }
    // As many halves as leave runs of a few terms, an even number of them.
    let mut halves = 0;
    while terms.div_ceil(1 << halves) > RUN {
        halves += 1;
    }
    let mut run = terms.div_ceil(1 << halves);
    if halves != 0 {
        run = run.next_multiple_of(2);
    }
    let mut powers = vec![p.clone()];
    while powers.len() < run {
        powers.push(powers[powers.len() - 1].mul(p));
    }
    let mut squares = Vec::with_capacity(halves);
    for i in 0..halves {
        let power: &Natural = if i == 0 {
            &powers[run - 1]
        } else {
            &squares[i - 1]
        };
        squares.push(if i == 0 {
            power.clone()
        } else {
            power.square()
        });
    }
    let series = Series {
        divisor,
        alternate,
        shift,
        powers,
        run,
    };
    let scaled = |n: Natural, below: usize| {
        if below > width {
            n.shr(below - width)
        } else {
            n.shl(width - below)
        }
    };
    let below = (run << halves) * shift;
    let Some((power, lower)) = squares.split_last() else {
        let (all, sum) = series.block(0, &squares);
        return scaled(sum, below).div_rem(&all).0;
    };
    // The last sum only needs the highest bits.
    let half = run << lower.len();
    let (d1, s1) = series.block(0, lower);
    let (d2, s2) = series.block(half, lower);
    let extra = below.saturating_sub(width);
    let (less, fewer) = (
        extra.saturating_sub(power.bits()),
        extra.saturating_sub(s2.bits()),
    );
    let last = s2.shr(less).mul(&power.shr(fewer));
    let sum = scaled(s1.mul(&d2), half * shift).add(&scaled(last, below - less - fewer));
    sum.div_rem(&d1.mul(&d2)).0
}

/// The pieces of X / 2^WIDTH: each as a number over a power of two that is less than a power
/// of two, with both exponents.
fn pieces(x: &Natural, width: usize) -> impl Iterator<Item = (Natural, usize, usize)> + '_ {
    let mut from = width - x.bits();
    std::iter::from_fn(move || {
        while from < width {
            let to = (2 * from).min(width);
            let piece = x.shr(width - to).low_bits(to - from);
            let small = from;
            from = to;
            if !piece.is_zero() {
                let zeros = piece.trailing_zeros();
                return Some((piece.shr(zeros), to - zeros, small));
            }
        }
        None
    })
}

fn product(a: &Natural, b: &Natural, width: usize) -> Natural {
    a.mul(b).shr(width)
}

/// e^X for X / 2^WIDTH below 2^WHOLE, too small by less than two units.
pub(super) fn exp(x: &Natural, whole: usize, width: usize) -> Natural {
    let halved = HALVED + whole;
    // e^x < 2^(3/2 * 2^whole)
    let lost = LOST + halved + (3 << whole);
    let inner = width + lost;
    // The halvings only change what a bit stands for.
    let at = width + halved;
    let one = Natural::power_of_two(inner);
    let mut y = one.clone();
    for (i, (p, shift, small)) in pieces(x, at).enumerate() {
        let sum = one.add(&series(&p, shift, small, inner, false, &|i| i));
        y = if i == 0 {
            sum
        } else {
            product(&y, &sum, inner)
        };
    }
    for _ in 0..halved {
        y = y.square().shr(inner);
    }
    y.shr(lost)
}

/// The sine and one minus the cosine of X / 2^WIDTH from 0 to 2, off by less than two units.
pub(super) fn sine(x: &Natural, width: usize) -> (Natural, Natural) {
    let halved = HALVED + 1;
    // Each doubling takes four times the error, and the sine lacks the bits that a small
    // fraction has in front.
    let zeros = (width + 1).saturating_sub(x.bits());
    let lost = 2 * halved + zeros + 32;
    let inner = width + lost;
    let one = Natural::power_of_two(inner);
    let square_of_one = one.shl(inner);
    let mut pieces = pieces(x, width + halved).peekable();
    let mut sum: Option<(Natural, Natural)> = None;
    let mut rest = Natural::default();
    while let Some((p, shift, small)) = pieces.next() {
        let square = p.square();
        let series = |divisor: &dyn Fn(u64) -> u64| {
            series(&square, 2 * shift, 2 * small, inner, true, divisor)
        };
        // 1 - cos(r) = r^2/2 - r^4/24 and so on
        let less = |i| 2 * i * (2 * i - 1);
        if sum.is_none() && pieces.peek().is_none() {
            rest = series(&less);
            break;
        }
        // sin(r) = r (1 - r^2/6 + r^4/120 and so on)
        let r = p
            .shl(inner.saturating_sub(shift))
            .shr(shift.saturating_sub(inner));
        let s = r.sub(&product(&r, &series(&|i| 2 * i * (2 * i + 1)), inner));
        // The divisors of many terms are long, and a root takes less time.
        let c = if small * 64 > inner {
            series(&less)
        } else {
            one.sub(&square_of_one.sub(&s.square()).sqrt().0)
        };
        let Some((a, b)) = sum else {
            sum = Some((s, c));
            continue;
        };
        // 1 - cos(a + b), and sin(a + b)
        rest = b
            .add(&c)
            .add(&product(&a, &s, inner))
            .sub(&product(&b, &c, inner));
        if pieces.peek().is_none() {
            break;
        }
        let less = product(&a, &c, inner).add(&product(&b, &s, inner));
        sum = Some((a.add(&s).sub(&less), rest.clone()));
    }
    // 1 - cos(2x) = 4 r - 2 r^2
    for _ in 0..halved {
        rest = rest.shl(2).sub(&product(&rest, &rest, inner - 1));
    }
    let sine = rest.shl(inner + 1).sub(&rest.square()).sqrt().0;
    (sine.shr(lost), rest.shr(lost))
}
