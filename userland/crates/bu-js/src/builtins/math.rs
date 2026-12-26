//! `Math` (section 21.3).
use super::*;
use crate::{bigint::BigInt, convert::*, number};
use std::f64::consts;

macro_rules! simple {
    ($($name:ident $f:expr),* $(,)?) => {
        $(fn $name(vm: &mut Vm, c: &Call) -> Res {
            let n = vm.to_number(c.arg(vm, 0))?;
            let f: fn(f64) -> f64 = $f;
            Ok(Value::Num(f(n)))
        })*
    };
}
simple! {
    abs f64::abs, acos f64::acos, acosh acosh_of, asin f64::asin, asinh asinh_of,
    atan f64::atan, atanh atanh_of, cbrt f64::cbrt, ceil f64::ceil, cos f64::cos,
    cosh f64::cosh, exp f64::exp, expm1 f64::exp_m1, floor f64::floor,
    fround |n| f64::from(n as f32), f16round |n| number::from_half(number::to_half(n)),
    log f64::ln, log1p f64::ln_1p, log10 f64::log10, log2 f64::log2, round round_up,
    sign |n| if n == 0.0 || n.is_nan() { n } else { n.signum() },
    sin f64::sin, sinh f64::sinh, sqrt f64::sqrt, tan f64::tan, tanh f64::tanh,
    trunc f64::trunc, clz32 |n| f64::from((to_int32(n) as u32).leading_zeros()),
}
/// Zero keeps its sign.
fn asinh_of(n: f64) -> f64 {
    if n == 0.0 {
        n
    } else {
        n.asinh()
    }
}
/// These two keep their digits beside 1 and beside 0.
fn acosh_of(n: f64) -> f64 {
    let t = n - 1.0;
    if n > 1e150 {
        n.ln() + consts::LN_2
    } else {
        (t + (2.0 * t + t * t).sqrt()).ln_1p()
    }
}
fn atanh_of(n: f64) -> f64 {
    if n == 0.0 {
        n
    } else {
        let a = n.abs();
        (0.5 * (2.0 * a / (1.0 - a)).ln_1p()).copysign(n)
    }
}
/// To the nearest whole number, and up from the middle.
fn round_up(n: f64) -> f64 {
    let low = n.floor();
    let whole = if n - low >= 0.5 { low + 1.0 } else { low };
    whole.copysign(n)
}

pub fn install(vm: &mut Vm) {
    let o = vm.namespace_object(
        "Math",
        defs![
            def("abs", 1, abs),
            def("acos", 1, acos),
            def("acosh", 1, acosh),
            def("asin", 1, asin),
            def("asinh", 1, asinh),
            def("atan", 1, atan),
            def("atan2", 2, atan2),
            def("atanh", 1, atanh),
            def("cbrt", 1, cbrt),
            def("ceil", 1, ceil),
            def("clz32", 1, clz32),
            def("cos", 1, cos),
            def("cosh", 1, cosh),
            def("exp", 1, exp),
            def("expm1", 1, expm1),
            def("f16round", 1, f16round),
            def("floor", 1, floor),
            def("fround", 1, fround),
            def("hypot", 2, hypot),
            def("imul", 2, imul),
            def("log", 1, log),
            def("log10", 1, log10),
            def("log1p", 1, log1p),
            def("log2", 1, log2),
            def("max", 2, max),
            def("min", 2, min),
            def("pow", 2, pow),
            def("random", 0, random),
            def("round", 1, round),
            def("sign", 1, sign),
            def("sin", 1, sin),
            def("sinh", 1, sinh),
            def("sqrt", 1, sqrt),
            def("sumPrecise", 1, sum_precise),
            def("tan", 1, tan),
            def("tanh", 1, tanh),
            def("trunc", 1, trunc),
        ],
    );
    let list = [
        ("E", consts::E),
        ("LN10", consts::LN_10),
        ("LN2", consts::LN_2),
        ("LOG10E", consts::LOG10_E),
        ("LOG2E", consts::LOG2_E),
        ("PI", consts::PI),
        ("SQRT1_2", consts::FRAC_1_SQRT_2),
        ("SQRT2", consts::SQRT_2),
    ];
    for (name, n) in list {
        vm.constant(o, name, Value::Num(n), 0);
    }
}

fn two(vm: &mut Vm, c: &Call) -> Res<(f64, f64)> {
    let a = vm.to_number(c.arg(vm, 0))?;
    Ok((a, vm.to_number(c.arg(vm, 1))?))
}
fn atan2(vm: &mut Vm, c: &Call) -> Res {
    let (y, x) = two(vm, c)?;
    Ok(Value::Num(y.atan2(x)))
}
fn pow(vm: &mut Vm, c: &Call) -> Res {
    let (a, b) = two(vm, c)?;
    Ok(Value::Num(power(a, b)))
}
fn imul(vm: &mut Vm, c: &Call) -> Res {
    let (a, b) = two(vm, c)?;
    Ok(Value::from(to_int32(a).wrapping_mul(to_int32(b))))
}
/// All arguments as numbers.
fn numbers(vm: &mut Vm, c: &Call) -> Res<Vec<f64>> {
    (0..c.argc).map(|i| vm.to_number(c.arg(vm, i))).collect()
}
fn hypot(vm: &mut Vm, c: &Call) -> Res {
    let all = numbers(vm, c)?;
    if all.iter().any(|n| n.is_infinite()) {
        return Ok(Value::Num(f64::INFINITY));
    }
    let most = all.iter().fold(0.0, |a: f64, b| a.max(b.abs()));
    if all.iter().any(|n| n.is_nan()) || most == 0.0 {
        let nan = all.iter().any(|n| n.is_nan());
        return Ok(Value::Num(if nan { f64::NAN } else { 0.0 }));
    }
    // Scaled so that no square is out of range, and summed with the error of each step.
    let (mut sum, mut lost) = (0.0, 0.0);
    for n in all {
        let square = (n / most) * (n / most) - lost;
        let next: f64 = sum + square;
        lost = (next - sum) - square;
        sum = next;
    }
    Ok(Value::Num(sum.sqrt() * most))
}
fn max(vm: &mut Vm, c: &Call) -> Res {
    let mut out = f64::NEG_INFINITY;
    for n in numbers(vm, c)? {
        if n.is_nan() || out.is_nan() {
            out = f64::NAN;
        } else if n > out || n == 0.0 && out == 0.0 && n.is_sign_positive() {
            out = n;
        }
    }
    Ok(Value::Num(out))
}
fn min(vm: &mut Vm, c: &Call) -> Res {
    let mut out = f64::INFINITY;
    for n in numbers(vm, c)? {
        if n.is_nan() || out.is_nan() {
            out = f64::NAN;
        } else if n < out || n == 0.0 && out == 0.0 && n.is_sign_negative() {
            out = n;
        }
    }
    Ok(Value::Num(out))
}
/// A xorshift generator with a multiplication at its end (Vigna 2016).
fn random(vm: &mut Vm, _: &Call) -> Res {
    let mut x = vm.random;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    vm.random = x;
    let bits = x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
    Ok(Value::Num(bits as f64 / 9007199254740992.0))
}

/// A sum without any rounding: digits of 32 bits, each with room for many carries. The unit
/// of the lowest is the smallest number there is.
struct Sum {
    digits: [i64; 70],
    added: u32,
}
impl Sum {
    fn carry(&mut self) {
        for i in 0..self.digits.len() - 1 {
            let over = self.digits[i] >> 32;
            self.digits[i] -= over << 32;
            self.digits[i + 1] += over;
        }
        self.added = 0;
    }
    fn add(&mut self, n: f64) {
        let bits = n.abs().to_bits();
        let power = (bits >> 52) as usize;
        let hidden = u64::from(power > 0) << 52;
        let shift = power.max(1) - 1;
        let part = u128::from(bits & ((1 << 52) - 1) | hidden) << (shift % 32);
        for i in 0..3 {
            let digit = i64::from((part >> (32 * i)) as u32);
            self.digits[shift / 32 + i] += if n < 0.0 { -digit } else { digit };
        }
        self.added += 1;
        if self.added == 1 << 30 {
            self.carry();
        }
    }
    fn result(&self) -> f64 {
        let mut n = BigInt::default();
        for digit in self.digits.iter().rev() {
            n = n.shl(32).add(&BigInt::from_i64(*digit));
        }
        let sign = if n.is_negative() { -1.0 } else { 1.0 };
        let n = if n.is_negative() { n.negated() } else { n };
        // Round to 53 bits here, because the unit makes the number too large for a double.
        let extra = n.bits().saturating_sub(53);
        let mut top = n.shr(extra).to_u64();
        if extra > 0 {
            let rest = n.sub(&BigInt::from_u64(top).shl(extra));
            let half = BigInt::from_u64(1).shl(extra - 1);
            if rest > half || rest == half && top & 1 == 1 {
                top += 1;
            }
        }
        let unit = match extra {
            0..52 => f64::from_bits(1 << extra),
            _ if extra - 51 > 2046 => f64::INFINITY,
            _ => f64::from_bits((extra as u64 - 51) << 52),
        };
        sign * top as f64 * unit
    }
}
fn sum_precise(vm: &mut Vm, c: &Call) -> Res {
    let mut sum = Sum {
        digits: [0; 70],
        added: 0,
    };
    // What the sum is, unless all numbers were finite and not only -0.
    let mut special = Some(-0.0);
    vm.iterate(c.arg(vm, 0), |vm, v| {
        vm.turn()?;
        let Value::Num(n) = v else {
            return vm.type_error("Math.sumPrecise adds only numbers");
        };
        match special {
            Some(s) if s != 0.0 => special = Some(if n.is_finite() { s } else { s + n }),
            _ if !n.is_finite() => special = Some(n),
            _ if n == 0.0 && n.is_sign_negative() => {}
            _ => {
                special = None;
                sum.add(n);
            }
        }
        Ok(true)
    })?;
    Ok(Value::Num(special.unwrap_or_else(|| sum.result())))
}
