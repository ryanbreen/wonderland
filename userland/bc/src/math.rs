//! The functions of `-l`: textbook series on a reduced argument, cut at a working scale.
//!
//! The last digit of a result depends on the working scale, on how the argument is reduced,
//! and on the order in which a term is multiplied and divided, because each step drops the
//! digits past the working scale. Those choices were found by trying the forms that a
//! textbook gives against what GNU bc 1.07.1 prints. With the ones here all of 100,000
//! random calls of s, c, a, l, and e agreed, and so did 18,000 calls whose results lie next
//! to a change of the last digit. j() is exact instead: see bc(1).
use super::{integer, num, Result, N};

/// Constants of the last working scale, which a run of calls needs again.
#[derive(Default)]
pub struct Constants {
    /// arctan(1), a quarter of pi.
    quarter: Option<(usize, N)>,
    /// arctan(.2).
    fifth: Option<(usize, N)>,
}

fn kept(slot: &mut Option<(usize, N)>, scale: usize, make: impl FnOnce() -> N) -> N {
    match slot {
        Some((at, n)) if *at == scale => n.clone(),
        _ => {
            let n = make();
            *slot = Some((scale, n.clone()));
            n
        }
    }
}
fn decimal(text: &str) -> N {
    text.parse().unwrap()
}
fn negated(x: &N) -> N {
    N::default().sub(x)
}
fn signed(x: N, negative: bool) -> N {
    if negative {
        negated(&x)
    } else {
        x
    }
}
fn div(x: &N, y: &N, scale: usize) -> N {
    x.div(y, scale).unwrap()
}
/// first + first * step / 3 + first * step^2 / 5 and so on, for arctan and artanh.
fn odd_powers(first: &N, step: &N, scale: usize) -> N {
    let mut power = first.clone();
    let mut sum = first.clone();
    for i in (3u64..).step_by(2) {
        power = power.mul(step, scale);
        let term = div(&power, &num(i), scale);
        if term.is_zero() {
            break;
        }
        sum = sum.add(&term);
    }
    sum
}

impl Constants {
    fn atan(&mut self, x: &N, scale: usize) -> N {
        let work = scale + 3;
        let mut t = signed(x.clone(), x.is_negative());
        let fifth = decimal(".2");
        // arctan(t) = arctan(.2) + arctan((t - .2) / (1 + .2 t))
        let mut steps = 0u32;
        while t > fifth {
            steps += 1;
            t = div(&t.sub(&fifth), &num(1).add(&t.mul(&fifth, work)), work);
        }
        let mut sum = odd_powers(&t, &negated(&t.mul(&t, work)), work);
        if steps != 0 {
            let mut slot = self.fifth.take();
            let each = kept(&mut slot, scale + 5, || self.atan(&fifth, scale + 5));
            self.fifth = slot;
            sum = sum.add(&num(steps).mul(&each, work));
        }
        signed(sum.rescale(scale), x.is_negative())
    }
    fn quarter(&mut self, scale: usize) -> N {
        let mut slot = self.quarter.take();
        let quarter = kept(&mut slot, scale, || self.atan(&num(1), scale));
        self.quarter = slot;
        quarter
    }
    fn sin(&mut self, x: &N, scale: usize) -> N {
        let quarter = self.quarter(scale + scale / 10 + 2);
        let work = scale + 2;
        // Take the nearest multiple of pi away. An odd one turns the sign around.
        let mut t = signed(x.clone(), x.is_negative());
        let turns = div(&div(&t, &quarter, 0).add(&num(2)), &num(4), 0);
        t = t.sub(&turns.mul(&num(4), 0).mul(&quarter, 0));
        t = signed(t, !turns.rem(&num(2), 0).unwrap().is_zero());
        let step = negated(&t.mul(&t, work));
        let mut term = t.clone();
        let mut sum = t;
        for i in (3u64..).step_by(2) {
            term = term.mul(&div(&step, &num(i * (i - 1)), work), work);
            if term.is_zero() {
                break;
            }
            sum = sum.add(&term);
        }
        signed(sum.rescale(scale), x.is_negative())
    }
    fn cos(&mut self, x: &N, scale: usize) -> N {
        let work = scale + scale / 5;
        let right = self.quarter(work).mul(&num(2), work);
        self.sin(&x.add(&right), work).rescale(scale)
    }
}

fn log(x: &N, scale: usize) -> N {
    let work = scale + 6;
    let mut t = x.clone();
    let mut factor = num(2);
    while t > num(2) || t < decimal(".5") {
        t = t.sqrt(work).unwrap();
        factor = factor.add(&factor);
    }
    let z = div(&t.sub(&num(1)), &t.add(&num(1)), work);
    let sum = odd_powers(&z, &z.mul(&z, work), work);
    factor.mul(&sum, work).rescale(scale)
}

fn exp(x: &N, scale: usize) -> Result<N> {
    let mut t = signed(x.clone(), x.is_negative());
    // e^-3 < 0.1, so past this bound no digit is left.
    if x.is_negative() && t > num(scale.saturating_add(1).saturating_mul(3)) {
        return Ok(N::default().rescale(scale));
    }
    bounded(&t)?;
    // Digits that the result has before the point: log10(e) < .44.
    let whole = usize::try_from(integer(&decimal(".44").mul(&t, scale))).unwrap_or(usize::MAX);
    let work = scale.saturating_add(6).saturating_add(whole);
    let mut halves = 0;
    while t > num(1) {
        t = div(&t, &num(2), t.scale() + 1);
        halves += 1;
    }
    let mut power = t.clone();
    let mut factorial = num(1);
    let mut sum = num(1).add(&t);
    for i in 2u64.. {
        power = power.mul(&t, work);
        factorial = factorial.mul(&num(i), 0);
        let term = div(&power, &factorial, work);
        if term.is_zero() {
            break;
        }
        sum = sum.add(&term);
    }
    for _ in 0..halves {
        sum = sum.mul(&sum, work);
    }
    Ok(if x.is_negative() {
        div(&num(1), &sum, scale)
    } else {
        sum.rescale(scale)
    })
}

/// The Bessel function of an integer order, with guard digits for all that can cancel.
fn bessel(order: i64, x: &N, scale: usize) -> Result<N> {
    let n = order.unsigned_abs();
    let magnitude = usize::try_from(bounded(x)?.unsigned_abs()).unwrap_or(usize::MAX);
    let work = magnitude
        .saturating_mul(435)
        .div_ceil(1000)
        .saturating_add(scale + 12 + x.to_string().len().saturating_sub(x.scale()));
    let half = div(x, &num(2), work);
    let mut term = num(1);
    for k in 1..=n {
        term = div(&term.mul(&half, work), &num(k), work);
        if term.is_zero() {
            break;
        }
    }
    term = signed(term, order < 0 && n % 2 == 1);
    let mut sum = term.clone();
    let step = negated(&half.mul(&half, work)).rescale(work);
    for k in 1u64.. {
        term = div(&term.mul(&step, work), &num(k).mul(&num(n + k), 0), work);
        if term.is_zero() {
            break;
        }
        sum = sum.add(&term);
    }
    Ok(sum.rescale(scale))
}

fn bounded(n: &N) -> Result<i64> {
    match integer(n) {
        i64::MIN | i64::MAX => Err("integer out of range".into()),
        n => Ok(n),
    }
}
pub fn evaluate(name: &str, args: &[N], scale: usize, constants: &mut Constants) -> Result<N> {
    Ok(match (name, args) {
        ("j", [n, x]) => bessel(bounded(n)?, x, scale)?,
        ("s", [x]) => constants.sin(x, scale),
        ("c", [x]) => constants.cos(x, scale),
        ("a", [x]) => constants.atan(x, scale),
        ("e", [x]) => exp(x, scale)?,
        ("l", [x]) if x <= &N::default() => num(1)
            .sub(&num(10).pow(scale as i64, 0).unwrap())
            .rescale(scale),
        ("l", [x]) => log(x, scale),
        _ => return Err(format!("Function {name} not defined")),
    })
}
