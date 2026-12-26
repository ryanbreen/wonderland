//! `Uint8Array` to base64 and hexadecimal text, and back (section 23.3).
use super::*;
use crate::{code::ErrorKind, string::JsStr};

pub fn install(vm: &mut Vm) {
    let f = vm.ctor(P::Uint8Array);
    vm.functions(
        f,
        defs![
            def("fromBase64", 1, from_base64),
            def("fromHex", 1, from_hex)
        ],
    );
    let proto = vm.proto(P::Uint8Array);
    vm.functions(
        proto,
        defs![
            def("setFromBase64", 1, set_from_base64),
            def("setFromHex", 1, set_from_hex),
            def("toBase64", 0, to_base64),
            def("toHex", 0, to_hex),
        ],
    );
}

const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
#[derive(Clone, Copy, PartialEq)]
enum Last {
    Loose,
    Strict,
    Stop,
}
/// How far the text was read, the bytes, and whether it went wrong there.
struct Read {
    at: usize,
    bytes: Vec<u8>,
    bad: bool,
}

fn decode(s: &JsStr, url: bool, last: Last, most: usize) -> Read {
    let mut out = Read {
        at: 0,
        bytes: vec![],
        bad: false,
    };
    if most == 0 {
        return out;
    }
    let skip = |mut i: usize| {
        while matches!(s.get(i), Some(9 | 10 | 12 | 13 | 32)) {
            i += 1;
        }
        i
    };
    let mut chunk: Vec<u32> = vec![];
    // The bytes of a chunk that is not whole, or None if bits are left that are not zero.
    let rest = |chunk: &[u32], strict: bool| {
        let bits = chunk.iter().fold(0, |n, d| n << 6 | d) << (6 * (4 - chunk.len()));
        let bytes = [(bits >> 16) as u8, (bits >> 8) as u8, bits as u8];
        let count = chunk.len() - 1;
        (!strict || bytes[count] == 0).then(|| bytes[..count].to_vec())
    };
    let mut i = 0;
    loop {
        i = skip(i);
        let Some(u) = s.get(i) else {
            if !chunk.is_empty() && last != Last::Stop {
                match rest(&chunk, false) {
                    Some(bytes) if last == Last::Loose && chunk.len() > 1 => {
                        out.bytes.extend(bytes)
                    }
                    _ => {
                        out.bad = true;
                        return out;
                    }
                }
                out.at = s.len();
            } else if chunk.is_empty() {
                out.at = s.len();
            }
            return out;
        };
        i += 1;
        if u == 61 {
            out.bad = true;
            if chunk.len() < 2 {
                return out;
            }
            i = skip(i);
            if chunk.len() == 2 {
                match s.get(i) {
                    None => {
                        out.bad = last != Last::Stop;
                        return out;
                    }
                    Some(61) => i = skip(i + 1),
                    _ => {}
                }
            }
            if i < s.len() {
                return out;
            }
            if let Some(bytes) = rest(&chunk, last == Last::Strict) {
                out.bytes.extend(bytes);
                out.at = s.len();
                out.bad = false;
            }
            return out;
        }
        let u = match (u, url) {
            (45, true) => 43,
            (95, true) => 47,
            (43 | 47, true) => 0,
            (u, _) => u,
        };
        let Some(digit) = LETTERS.iter().position(|l| u16::from(*l) == u) else {
            out.bad = true;
            return out;
        };
        let left = most - out.bytes.len();
        if left == 1 && chunk.len() == 2 || left == 2 && chunk.len() == 3 {
            return out;
        }
        chunk.push(digit as u32);
        if chunk.len() == 4 {
            let bits = chunk.drain(..).fold(0, |n, d| n << 6 | d);
            out.bytes
                .extend([(bits >> 16) as u8, (bits >> 8) as u8, bits as u8]);
            out.at = i;
            if out.bytes.len() == most {
                return out;
            }
        }
    }
}
fn decode_hex(s: &JsStr, most: usize) -> Read {
    let mut out = Read {
        at: 0,
        bytes: vec![],
        bad: s.len() % 2 != 0,
    };
    let digit = |i: usize| char::from_u32(s.at(i).into()).and_then(|c| c.to_digit(16));
    while !out.bad && out.at < s.len() && out.bytes.len() < most {
        match (digit(out.at), digit(out.at + 1)) {
            (Some(a), Some(b)) => {
                out.bytes.push((a * 16 + b) as u8);
                out.at += 2;
            }
            _ => out.bad = true,
        }
    }
    out
}

fn text_arg(vm: &mut Vm, c: &Call) -> Res<JsStr> {
    match c.arg(vm, 0) {
        Value::Str(s) => Ok(vm.heap.str(s)),
        _ => vm.type_error("the argument is no string"),
    }
}
/// The object with the options, if there is one.
fn options(vm: &mut Vm, v: Value) -> Res<Option<ObjId>> {
    match v {
        Value::Undefined => Ok(None),
        Value::Obj(o) => Ok(Some(o)),
        _ => vm.type_error("the options are no object"),
    }
}
/// The place of an option in a list of words, where the first is the usual one.
fn word(vm: &mut Vm, o: Option<ObjId>, name: StrId, words: &[&str]) -> Res<usize> {
    let v = match o {
        Some(o) => vm.get(o, Key::Str(name))?,
        None => Value::Undefined,
    };
    let found = match v {
        Value::Undefined => Some(0),
        Value::Str(s) => {
            let s = vm.heap.str(s);
            words.iter().position(|w| s.is(w))
        }
        _ => None,
    };
    match found {
        Some(i) => Ok(i),
        None => vm.type_error(format_args!("the option is one of {}", words.join(", "))),
    }
}
fn base64_options(vm: &mut Vm, v: Value) -> Res<(bool, Last)> {
    let o = options(vm, v)?;
    let url = word(vm, o, names::alphabet, &["base64", "base64url"])? == 1;
    let words = ["loose", "strict", "stop-before-partial"];
    let last = word(vm, o, names::lastChunkHandling, &words)?;
    Ok((url, [Last::Loose, Last::Strict, Last::Stop][last]))
}
fn this_bytes(vm: &mut Vm, c: &Call) -> Res<ObjId> {
    match c.this.obj().and_then(|o| Some((o, vm.typed(o)?.elem))) {
        Some((o, Elem::U8)) => Ok(o),
        _ => vm.type_error("this is no Uint8Array"),
    }
}
fn bad<T>(vm: &mut Vm) -> Res<T> {
    vm.throw(
        ErrorKind::Syntax,
        "the text is not in the form that was asked for",
    )
}
fn made(vm: &mut Vm, r: Read) -> Res {
    if r.bad {
        return bad(vm);
    }
    let proto = vm.proto(P::Uint8Array);
    let o = vm.make_typed(proto, Elem::U8, r.bytes.len())?;
    if let Some(b) = vm.typed(o).and_then(|t| vm.buffer_mut(t.buffer)) {
        b.data = r.bytes;
    }
    Ok(Value::Obj(o))
}
/// Write what was read, even if the text went wrong after it.
fn written(vm: &mut Vm, o: ObjId, r: Read) -> Res {
    if let Some(t) = vm.typed(o) {
        if let Some(b) = vm.buffer_mut(t.buffer) {
            b.data[t.offset..t.offset + r.bytes.len()].copy_from_slice(&r.bytes);
        }
    }
    if r.bad {
        return bad(vm);
    }
    let out = vm.new_object();
    vm.create(out, Key::Str(names::read), Value::from(r.at))?;
    vm.create(out, Key::Str(names::written), Value::from(r.bytes.len()))?;
    Ok(Value::Obj(out))
}
fn from_base64(vm: &mut Vm, c: &Call) -> Res {
    let s = text_arg(vm, c)?;
    let (url, last) = base64_options(vm, c.arg(vm, 1))?;
    made(vm, decode(&s, url, last, usize::MAX))
}
fn from_hex(vm: &mut Vm, c: &Call) -> Res {
    let s = text_arg(vm, c)?;
    made(vm, decode_hex(&s, usize::MAX))
}
fn set_from_base64(vm: &mut Vm, c: &Call) -> Res {
    let o = this_bytes(vm, c)?;
    let s = text_arg(vm, c)?;
    let (url, last) = base64_options(vm, c.arg(vm, 1))?;
    let (_, _, len) = vm.valid_typed(c.this)?;
    written(vm, o, decode(&s, url, last, len))
}
fn set_from_hex(vm: &mut Vm, c: &Call) -> Res {
    let o = this_bytes(vm, c)?;
    let s = text_arg(vm, c)?;
    let (_, _, len) = vm.valid_typed(c.this)?;
    written(vm, o, decode_hex(&s, len))
}
fn bytes(vm: &mut Vm, c: &Call) -> Res<Vec<u8>> {
    let (_, t, len) = vm.valid_typed(c.this)?;
    Ok(vm
        .buffer(t.buffer)
        .map_or(vec![], |b| b.data[t.offset..t.offset + len].to_vec()))
}
fn to_base64(vm: &mut Vm, c: &Call) -> Res {
    this_bytes(vm, c)?;
    let o = options(vm, c.arg(vm, 0))?;
    let url = word(vm, o, names::alphabet, &["base64", "base64url"])? == 1;
    let bare = match o {
        Some(o) => {
            let v = vm.get(o, Key::Str(names::omitPadding))?;
            vm.truthy(v)
        }
        None => false,
    };
    let mut out = vec![];
    for chunk in bytes(vm, c)?.chunks(3) {
        let bits = (0..3).fold(0, |n, i| n << 8 | u32::from(*chunk.get(i).unwrap_or(&0)));
        for i in 0..4 {
            if i > chunk.len() {
                if !bare {
                    out.push(b'=');
                }
                continue;
            }
            let digit = (bits >> (18 - 6 * i)) & 63;
            out.push(match (digit, url) {
                (62, true) => b'-',
                (63, true) => b'_',
                _ => LETTERS[digit as usize],
            });
        }
    }
    Ok(vm.text(JsStr::from_latin1(&out)))
}
fn to_hex(vm: &mut Vm, c: &Call) -> Res {
    this_bytes(vm, c)?;
    let text: String = bytes(vm, c)?.iter().map(|b| format!("{b:02x}")).collect();
    Ok(vm.text(text))
}
