//! Global functions and values (sections 19.1, 19.2, and B.2.1).
use super::*;
use crate::{
    code::ErrorKind,
    string::{Builder, JsStr},
};

pub fn install(vm: &mut Vm) {
    let global = vm.global();
    vm.functions(
        global,
        defs![
            def("decodeURI", 1, decode_uri),
            def("decodeURIComponent", 1, decode_component),
            def("encodeURI", 1, encode_uri),
            def("encodeURIComponent", 1, encode_component),
            def("escape", 1, escape),
            def("eval", 1, eval),
            def("isFinite", 1, is_finite),
            def("isNaN", 1, is_nan),
            def("unescape", 1, unescape),
        ],
    );
    let eval = Key::Str(names::eval);
    let eval = vm.own_raw(global, eval).and_then(|v| v.0.obj());
    let realm = vm.realm as usize;
    vm.realms[realm].eval = eval.unwrap_or(ObjId::NONE);
    vm.constant(global, "globalThis", Value::Obj(global), WC);
    vm.constant(global, "Infinity", Value::Num(f64::INFINITY), 0);
    vm.constant(global, "NaN", Value::Num(f64::NAN), 0);
    vm.constant(global, "undefined", Value::Undefined, 0);
}

fn eval(vm: &mut Vm, c: &Call) -> Res {
    vm.indirect_eval(c.arg(vm, 0))
}
fn is_finite(vm: &mut Vm, c: &Call) -> Res {
    Ok(Value::Bool(vm.to_number(c.arg(vm, 0))?.is_finite()))
}
fn is_nan(vm: &mut Vm, c: &Call) -> Res {
    Ok(Value::Bool(vm.to_number(c.arg(vm, 0))?.is_nan()))
}

const PLAIN: &str = "-.!~*'()_";
const RESERVED: &str = ";/?:@&=+$,#";
fn is_one(u: u32, more: &str) -> bool {
    char::from_u32(u).is_some_and(|c| c.is_ascii_alphanumeric() || more.contains(c))
}
fn bad_uri<T>(vm: &mut Vm) -> Res<T> {
    vm.throw(ErrorKind::Uri, "the text is no part of a URI")
}
fn encode(vm: &mut Vm, c: &Call, keeps: &str) -> Res {
    let s = vm.to_str(c.arg(vm, 0))?;
    let mut out = Builder::new();
    for code in s.code_points() {
        if is_one(code, keeps) {
            out.point(code);
            continue;
        }
        let Some(char) = char::from_u32(code) else {
            return bad_uri(vm);
        };
        for b in char.encode_utf8(&mut [0; 4]).bytes() {
            out.text(&format!("%{b:02X}"));
        }
    }
    Ok(vm.text(out.finish()))
}
fn encode_uri(vm: &mut Vm, c: &Call) -> Res {
    encode(vm, c, "-.!~*'()_;/?:@&=+$,#")
}
fn encode_component(vm: &mut Vm, c: &Call) -> Res {
    encode(vm, c, PLAIN)
}
/// The number that `count` hexadecimal digits are, at a place.
fn hex(s: &JsStr, at: usize, count: usize) -> Option<u32> {
    (at..at + count).try_fold(0, |n, i| {
        let digit = char::from_u32(s.get(i)?.into())?.to_digit(16)?;
        Some(n * 16 + digit)
    })
}
fn decode(vm: &mut Vm, c: &Call, keeps: &str) -> Res {
    const PERCENT: u16 = 37;
    let s = vm.to_str(c.arg(vm, 0))?;
    let mut out = Builder::new();
    let mut i = 0;
    let byte = |at: usize| match s.get(at) {
        Some(PERCENT) => hex(&s, at + 1, 2).map(|n| n as u8),
        _ => None,
    };
    while i < s.len() {
        if s.at(i) != PERCENT {
            out.unit(s.at(i));
            i += 1;
            continue;
        }
        let Some(first) = byte(i) else {
            return bad_uri(vm);
        };
        let count = match first {
            0..0x80 => 1,
            0xC0..0xE0 => 2,
            0xE0..0xF0 => 3,
            0xF0..0xF8 => 4,
            _ => return bad_uri(vm),
        };
        let bytes: Option<Vec<u8>> = (0..count).map(|k| byte(i + k * 3)).collect();
        let text = bytes.and_then(|b| String::from_utf8(b).ok());
        let Some(char) = text.and_then(|t| t.chars().next()) else {
            return bad_uri(vm);
        };
        if count == 1 && keeps.contains(char) {
            out.part(&s, i..i + 3);
        } else {
            out.point(char as u32);
        }
        i += count * 3;
    }
    Ok(vm.text(out.finish()))
}
fn decode_uri(vm: &mut Vm, c: &Call) -> Res {
    decode(vm, c, RESERVED)
}
fn decode_component(vm: &mut Vm, c: &Call) -> Res {
    decode(vm, c, "")
}
fn escape(vm: &mut Vm, c: &Call) -> Res {
    let s = vm.to_str(c.arg(vm, 0))?;
    let mut out = Builder::new();
    for u in s.units() {
        if is_one(u.into(), "@*_+-./") {
            out.unit(u);
        } else if u < 256 {
            out.text(&format!("%{u:02X}"));
        } else {
            out.text(&format!("%u{u:04X}"));
        }
    }
    Ok(vm.text(out.finish()))
}
fn unescape(vm: &mut Vm, c: &Call) -> Res {
    let s = vm.to_str(c.arg(vm, 0))?;
    let mut out = Builder::new();
    let mut i = 0;
    while i < s.len() {
        let (mut u, mut n) = (s.at(i), 1);
        if u == 37 {
            if let Some(wide) = hex(&s, i + 2, 4).filter(|_| s.get(i + 1) == Some(117)) {
                (u, n) = (wide as u16, 6);
            } else if let Some(byte) = hex(&s, i + 1, 2) {
                (u, n) = (byte as u16, 3);
            }
        }
        out.unit(u);
        i += n;
    }
    Ok(vm.text(out.finish()))
}
