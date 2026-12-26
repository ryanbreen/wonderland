//! `BigInt` (section 21.2).
use super::*;
use crate::{bigint::BigInt, convert::Hint};
use std::rc::Rc;

pub fn install(vm: &mut Vm) {
    vm.global_class(
        P::BigInt,
        ctor!("BigInt", 1, new_bigint),
        defs![def("asIntN", 2, as_int), def("asUintN", 2, as_uint)],
        defs![
            def("toLocaleString", 0, to_locale_string),
            def("toString", 0, to_string),
            def("valueOf", 0, value_of),
        ],
    );
    let proto = vm.proto(P::BigInt);
    vm.tag(proto, "BigInt");
}

fn new_bigint(vm: &mut Vm, c: &Call) -> Res {
    if c.is_new() {
        return vm.type_error("BigInt is not a constructor");
    }
    let v = vm.to_primitive(c.arg(vm, 0), Hint::Number)?;
    if let Value::Num(n) = v {
        if !n.is_finite() || n.trunc() != n {
            return vm.range_error("a BigInt is a whole number");
        }
        return Ok(vm.heap.big(BigInt::from_f64(n)));
    }
    let n = vm.to_bigint(v)?;
    Ok(vm.heap.big(n.as_ref().clone()))
}
fn cut(vm: &mut Vm, c: &Call) -> Res<(usize, Rc<BigInt>)> {
    let bits = vm.to_index(c.arg(vm, 0))?;
    Ok((bits, vm.to_bigint(c.arg(vm, 1))?))
}
fn as_int(vm: &mut Vm, c: &Call) -> Res {
    let (bits, n) = cut(vm, c)?;
    Ok(vm.heap.big(n.as_int(bits)))
}
fn as_uint(vm: &mut Vm, c: &Call) -> Res {
    let (bits, n) = cut(vm, c)?;
    if n.is_negative() && bits > crate::bigint::MOST_BITS {
        return vm.range_error("the BigInt is too large");
    }
    Ok(vm.heap.big(n.as_uint(bits)))
}
fn this_bigint(vm: &mut Vm, c: &Call) -> Res<BigId> {
    match c.this {
        Value::Big(n) => return Ok(n),
        Value::Obj(o) => {
            if let Kind::BigInt(n) = vm.heap.o(o).kind {
                return Ok(n);
            }
        }
        _ => {}
    }
    vm.type_error("this is no BigInt")
}
fn value_of(vm: &mut Vm, c: &Call) -> Res {
    this_bigint(vm, c).map(Value::Big)
}
fn to_string(vm: &mut Vm, c: &Call) -> Res {
    let n = this_bigint(vm, c)?;
    let base = match c.arg(vm, 0) {
        Value::Undefined => 10.0,
        v => vm.to_integer(v)?,
    };
    if !(2.0..=36.0).contains(&base) {
        return vm.range_error("the base of a number goes from 2 to 36");
    }
    let text = vm.heap.big_value(n).to_text(base as u32);
    Ok(vm.text(text))
}
fn to_locale_string(vm: &mut Vm, c: &Call) -> Res {
    let n = this_bigint(vm, c)?;
    let text = vm.heap.big_value(n).to_text(10);
    Ok(vm.text(number::grouped(&text)))
}
