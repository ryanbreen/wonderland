//! Calculations with numbers.
use crate::builtins::Native;
use crate::operate::{fail, told, Result};
use crate::value::Value;
use bu_num::special;

pub fn argument(value: &Value) -> Result<f64> {
    match value.number() {
        Some(number) => Ok(number),
        None => fail(format!("{} number required", told(value))),
    }
}

macro_rules! one {
    ($name:literal, $calculate:expr) => {
        ($name, 0, |_, value, _| {
            let calculate: fn(f64) -> f64 = $calculate;
            Ok(calculate(argument(&value)?).into())
        })
    };
}
macro_rules! two {
    ($name:literal, $calculate:expr) => {
        ($name, 2, |_, _, with| {
            let calculate: fn(f64, f64) -> f64 = $calculate;
            Ok(calculate(argument(&with[0])?, argument(&with[1])?).into())
        })
    };
}

pub const FUNCTIONS: &[(&str, usize, Native)] = &[
    one!("floor", f64::floor),
    one!("ceil", f64::ceil),
    one!("round", f64::round),
    one!("trunc", f64::trunc),
    one!("rint", f64::round_ties_even),
    one!("nearbyint", f64::round_ties_even),
    one!("fabs", f64::abs),
    one!("sqrt", f64::sqrt),
    one!("cbrt", f64::cbrt),
    one!("exp", f64::exp),
    one!("exp2", f64::exp2),
    one!("exp10", |number| 10f64.powf(number)),
    one!("pow10", |number| 10f64.powf(number)),
    one!("expm1", f64::exp_m1),
    one!("log", f64::ln),
    one!("log2", f64::log2),
    one!("log10", f64::log10),
    one!("log1p", f64::ln_1p),
    one!("sin", f64::sin),
    one!("cos", f64::cos),
    one!("tan", f64::tan),
    one!("asin", f64::asin),
    one!("acos", f64::acos),
    one!("atan", f64::atan),
    one!("sinh", f64::sinh),
    one!("cosh", f64::cosh),
    one!("tanh", f64::tanh),
    one!("asinh", f64::asinh),
    one!("acosh", f64::acosh),
    one!("atanh", f64::atanh),
    one!("erf", special::erf),
    one!("erfc", special::erfc),
    one!("gamma", |number| special::log_gamma(number).0),
    one!("lgamma", |number| special::log_gamma(number).0),
    one!("tgamma", special::gamma),
    ("lgamma_r", 0, |_, value, _| {
        let (log, sign) = special::log_gamma(argument(&value)?);
        Ok(vec![log.into(), f64::from(sign).into()].into())
    }),
    one!("j0", |number| special::bessel_j(0, number)),
    one!("j1", |number| special::bessel_j(1, number)),
    one!("y0", |number| special::bessel_y(0, number)),
    one!("y1", |number| special::bessel_y(1, number)),
    two!("jn", |order, number| special::bessel_j(order as i32, number)),
    two!("yn", |order, number| special::bessel_y(order as i32, number)),
    one!("logb", |number| match number {
        0.0 => f64::NEG_INFINITY,
        _ if !number.is_finite() => number.abs(),
        _ => split(number).1 - 1.0,
    }),
    one!("significand", |number| match number {
        0.0 => number,
        _ if !number.is_finite() => number,
        _ => split(number).0 * 2.0,
    }),
    ("frexp", 0, |_, value, _| {
        let (part, exponent) = split(argument(&value)?);
        Ok(vec![part.into(), exponent.into()].into())
    }),
    ("modf", 0, |_, value, _| {
        let number = argument(&value)?;
        let part = if number.is_infinite() { 0.0 } else { number.fract() };
        Ok(vec![part.copysign(number).into(), number.trunc().into()].into())
    }),
    two!("pow", f64::powf),
    two!("atan2", f64::atan2),
    two!("copysign", f64::copysign),
    two!("fmax", f64::max),
    two!("fmin", f64::min),
    two!("hypot", f64::hypot),
    two!("fmod", |a, b| a % b),
    two!("fdim", |a, b| if a > b { a - b } else if a <= b { 0.0 } else { f64::NAN }),
    two!("drem", remainder),
    two!("remainder", remainder),
    two!("nextafter", next),
    two!("nexttoward", next),
    two!("ldexp", |a, b| if b.is_nan() { f64::NAN } else { scale(a, b.trunc()) }),
    two!("scalbln", |a, b| if b.is_nan() { f64::NAN } else { scale(a, b.trunc()) }),
    two!("scalb", |a, b| if b.fract() == 0.0 || b.is_infinite() { scale(a, b) } else { f64::NAN }),
    ("fma", 3, |_, _, with| {
        let (a, b) = (argument(&with[0])?, argument(&with[1])?);
        Ok(a.mul_add(b, argument(&with[2])?).into())
    }),
];

/// A part from a half to one, and the power of two that makes the number of it.
fn split(number: f64) -> (f64, f64) {
    if number == 0.0 || !number.is_finite() {
        return (number, 0.0);
    }
    // One with fewer digits than others gets them first.
    let (number, less) = match number.is_normal() {
        true => (number, 0.0),
        false => (number * (1u64 << 54) as f64, 54.0),
    };
    let bits = number.to_bits();
    let exponent = (bits >> 52 & 0x7ff) as f64 - 1022.0;
    (f64::from_bits(bits & !(0x7ff << 52) | 1022 << 52), exponent - less)
}

fn scale(number: f64, by: f64) -> f64 {
    if number == 0.0 || !number.is_finite() {
        return number;
    }
    // Three steps, so that no power in between is out of range and only the last one rounds.
    let by = by.clamp(-2200.0, 2200.0);
    let (part, exponent) = split(number);
    let all = exponent + by;
    let power = |by: f64| 2f64.powi(by as i32);
    match all {
        _ if all > 1000.0 => part * power(1000.0) * power((all - 1000.0).min(1000.0)),
        _ if all < -1000.0 => part * power(-1000.0) * power((all + 1000.0).max(-1000.0)),
        _ => part * power(all),
    }
}

/// What is left of `a` after the closest whole multiple of `b`, the even one of two.
fn remainder(a: f64, b: f64) -> f64 {
    if b == 0.0 || a.is_infinite() || a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if b.is_infinite() {
        return a;
    }
    let b = b.abs();
    let mut left = a.abs();
    // The last bit of the quotient says whether it is even.
    let mut odd = false;
    if b <= f64::MAX / 2.0 {
        left %= b * 2.0;
    }
    if left >= b {
        left -= b;
        odd = true;
    }
    let other = b - left;
    if left > other || left == other && odd {
        left = -other;
    }
    if a.is_sign_negative() {
        -left
    } else {
        left
    }
}

fn next(from: f64, to: f64) -> f64 {
    if from.is_nan() || to.is_nan() {
        return f64::NAN;
    }
    match from.total_cmp(&to) {
        _ if from == to => to,
        std::cmp::Ordering::Less => from.next_up(),
        _ => from.next_down(),
    }
}

#[test]
fn the_edges_of_what_a_number_can_be() {
    let least = f64::from_bits(1);
    assert_eq!(split(least), (0.5, -1073.0));
    assert_eq!(scale(0.5, -1073.0), least);
    assert_eq!(scale(least, 2097.0), 2f64.powi(1023));
    assert_eq!(scale(1.0, 5000.0), f64::INFINITY);
    assert_eq!(scale(-1.0, -5000.0).to_bits(), (-0.0f64).to_bits());
    assert_eq!((remainder(5.0, 2.0), remainder(7.0, 2.0)), (1.0, -1.0));
    assert_eq!((remainder(-5.0, 3.0), remainder(f64::MAX, f64::MAX)), (1.0, 0.0));
    assert_eq!(next(0.0, -1.0), -least);
}
