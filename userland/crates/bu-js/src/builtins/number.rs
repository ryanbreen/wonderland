//! `Number` (section 21.1), and the global functions that read numbers.
use super::*;
use crate::{
    convert::{to_integer, Numeric, MOST_SAFE},
    number,
    string::trim,
};

pub fn install(vm: &mut Vm) {
    let f = vm.global_class(
        P::Number,
        ctor!("Number", 1, new_number),
        defs![
            def("isFinite", 1, is_finite),
            def("isInteger", 1, is_integer),
            def("isNaN", 1, is_nan),
            def("isSafeInteger", 1, is_safe_integer),
            def("parseFloat", 1, parse_float),
            def("parseInt", 2, parse_int),
        ],
        defs![
            def("toExponential", 1, to_exponential),
            def("toFixed", 1, to_fixed),
            def("toLocaleString", 0, to_locale_string),
            def("toPrecision", 1, to_precision),
            def("toString", 1, to_string),
            def("valueOf", 0, value_of),
        ],
    );
    let list = [
        ("EPSILON", f64::EPSILON),
        ("MAX_SAFE_INTEGER", MOST_SAFE),
        ("MAX_VALUE", f64::MAX),
        ("MIN_SAFE_INTEGER", -MOST_SAFE),
        ("MIN_VALUE", 5e-324),
        ("NaN", f64::NAN),
        ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
        ("POSITIVE_INFINITY", f64::INFINITY),
    ];
    for (name, n) in list {
        vm.constant(f, name, Value::Num(n), 0);
    }
    let global = vm.global();
    for name in ["parseFloat", "parseInt"] {
        let key = vm.key(name);
        if let Some((f, _)) = vm.own_raw(f, key) {
            vm.constant(global, name, f, WC);
        }
    }
}

fn new_number(vm: &mut Vm, c: &Call) -> Res {
    let n = match c.argc {
        0 => 0.0,
        _ => match vm.to_numeric(c.arg(vm, 0))? {
            Numeric::Num(n) => n,
            Numeric::Big(n) => n.to_f64(),
        },
    };
    if !c.is_new() {
        return Ok(Value::Num(n));
    }
    let proto = vm.proto_for(c, P::Number)?;
    Ok(Value::Obj(vm.alloc_with(proto, Kind::Number(n))))
}
fn this_number(vm: &mut Vm, c: &Call) -> Res<f64> {
    match c.this {
        Value::Num(n) => return Ok(n),
        Value::Obj(o) => {
            if let Kind::Number(n) = vm.heap.o(o).kind {
                return Ok(n);
            }
        }
        _ => {}
    }
    vm.type_error("this is no number")
}
fn value_of(vm: &mut Vm, c: &Call) -> Res {
    this_number(vm, c).map(Value::Num)
}
fn is_finite(vm: &mut Vm, c: &Call) -> Res {
    Ok(Value::Bool(
        matches!(c.arg(vm, 0), Value::Num(n) if n.is_finite()),
    ))
}
fn is_whole(v: Value) -> bool {
    matches!(v, Value::Num(n) if n.is_finite() && n.trunc() == n)
}
fn is_integer(vm: &mut Vm, c: &Call) -> Res {
    Ok(Value::Bool(is_whole(c.arg(vm, 0))))
}
fn is_nan(vm: &mut Vm, c: &Call) -> Res {
    Ok(Value::Bool(
        matches!(c.arg(vm, 0), Value::Num(n) if n.is_nan()),
    ))
}
fn is_safe_integer(vm: &mut Vm, c: &Call) -> Res {
    let v = c.arg(vm, 0);
    let small = matches!(v, Value::Num(n) if n.abs() <= MOST_SAFE);
    Ok(Value::Bool(small && is_whole(v)))
}
fn parse_float(vm: &mut Vm, c: &Call) -> Res {
    if let v @ Value::Num(n) = c.arg(vm, 0) {
        if n.is_finite() && n != 0.0 {
            return Ok(v);
        }
    }
    let s = vm.to_str(c.arg(vm, 0))?;
    let s = trim(&s, true, false);
    // A number has no character beyond ASCII, so it ends where one is.
    let text: String = s
        .units()
        .take(1 << 20)
        .map_while(|u| u8::try_from(u).ok().filter(u8::is_ascii).map(char::from))
        .collect();
    Ok(Value::Num(number::parse_start(&text)))
}
fn parse_int(vm: &mut Vm, c: &Call) -> Res {
    let s = vm.to_str(c.arg(vm, 0))?;
    let base = vm.to_int32(c.arg(vm, 1))?;
    let s = trim(&s, true, false);
    let mut at = 0;
    let neg = s.get(0) == Some(45);
    if matches!(s.get(0), Some(43 | 45)) {
        at = 1;
    }
    let is_hex = s.get(at) == Some(48) && matches!(s.get(at + 1), Some(88 | 120));
    let base = match base {
        0 if !is_hex => 10,
        0 | 16 if is_hex => {
            at += 2;
            16
        }
        2..=36 => base as u32,
        _ => return Ok(Value::Num(f64::NAN)),
    };
    let digits: Vec<u8> = (at..s.len())
        .map(|i| s.at(i))
        .map_while(|u| {
            u8::try_from(u)
                .ok()
                .filter(|b| char::from(*b).is_digit(base))
        })
        .collect();
    if digits.is_empty() {
        return Ok(Value::Num(f64::NAN));
    }
    let n = if base == 10 {
        let text = String::from_utf8(digits).unwrap_or_default();
        text.parse().unwrap_or(f64::NAN)
    } else {
        number::parse_radix(&digits, base)
    };
    Ok(Value::Num(if neg { -n } else { n }))
}

/// How many digits the first argument asks for, in a range.
fn count(vm: &mut Vm, c: &Call) -> Res<f64> {
    Ok(to_integer(vm.to_number(c.arg(vm, 0))?))
}
fn check<T>(vm: &mut Vm, n: f64, least: f64, most: f64, r: impl FnOnce() -> T) -> Res<T> {
    if !(least..=most).contains(&n) {
        return vm.range_error(format_args!(
            "the count of digits goes from {least} to {most}"
        ));
    }
    Ok(r())
}
fn to_exponential(vm: &mut Vm, c: &Call) -> Res {
    let n = this_number(vm, c)?;
    let places = count(vm, c)?;
    if !n.is_finite() {
        return Ok(vm.text(number::to_text(n)));
    }
    let given = !c.arg(vm, 0).is_undefined();
    let text = check(vm, places, 0.0, 100.0, || {
        number::to_exponential(n, given.then_some(places as usize))
    })?;
    Ok(vm.text(text))
}
fn to_fixed(vm: &mut Vm, c: &Call) -> Res {
    let n = this_number(vm, c)?;
    let places = count(vm, c)?;
    let text = check(vm, places, 0.0, 100.0, || {
        if n.is_nan() || n.abs() >= 1e21 {
            return number::to_text(n);
        }
        let text = number::to_fixed(n.abs(), places as usize);
        if n < 0.0 {
            format!("-{text}")
        } else {
            text
        }
    })?;
    Ok(vm.text(text))
}
fn to_precision(vm: &mut Vm, c: &Call) -> Res {
    let n = this_number(vm, c)?;
    if c.arg(vm, 0).is_undefined() {
        return vm.to_string(Value::Num(n)).map(Value::Str);
    }
    let places = count(vm, c)?;
    if !n.is_finite() {
        return Ok(vm.text(number::to_text(n)));
    }
    let text = check(vm, places, 1.0, 100.0, || {
        number::to_precision(n, places as usize)
    })?;
    Ok(vm.text(text))
}
fn to_string(vm: &mut Vm, c: &Call) -> Res {
    let n = this_number(vm, c)?;
    let base = match c.arg(vm, 0) {
        Value::Undefined => 10.0,
        v => vm.to_integer(v)?,
    };
    if !(2.0..=36.0).contains(&base) {
        return vm.range_error("the base of a number goes from 2 to 36");
    }
    if base == 10.0 {
        return Ok(Value::Str(vm.number_text(n)));
    }
    Ok(vm.text(number::to_radix(n, base as u32)))
}
/// The digits in groups of three, and no more than three after the point.
pub fn grouped(text: &str) -> String {
    let (sign, text) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text),
    };
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    let mut out = sign.to_owned();
    for (i, d) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(d);
    }
    let part = part.trim_end_matches('0');
    if !part.is_empty() {
        out.push('.');
        out += part;
    }
    out
}
fn to_locale_string(vm: &mut Vm, c: &Call) -> Res {
    let n = this_number(vm, c)?;
    if n.is_nan() {
        return Ok(vm.text("NaN"));
    }
    if n.is_infinite() {
        return Ok(vm.text(if n > 0.0 { "∞" } else { "-∞" }));
    }
    let sign = if n.is_sign_negative() { "-" } else { "" };
    let text = format!("{sign}{}", number::to_fixed(n.abs(), 3));
    Ok(vm.text(grouped(&text)))
}
