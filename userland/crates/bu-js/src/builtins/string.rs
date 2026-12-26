//! `String` (section 22.1).
use super::*;
use crate::{
    string::{trim, Builder, JsStr, MAX_LENGTH},
    unicode,
};

pub fn install(vm: &mut Vm) {
    vm.global_class(
        P::String,
        ctor!("String", 1, new_string),
        defs![
            def("fromCharCode", 1, from_char_code),
            def("fromCodePoint", 1, from_code_point),
            def("raw", 1, raw),
        ],
        defs![
            def("at", 1, at),
            def("charAt", 1, char_at),
            def("charCodeAt", 1, char_code_at),
            def("codePointAt", 1, code_point_at),
            def("concat", 1, concat),
            def("endsWith", 1, ends_with),
            def("includes", 1, includes),
            def("indexOf", 1, index_of),
            def("isWellFormed", 0, is_well_formed),
            def("lastIndexOf", 1, last_index_of),
            def("localeCompare", 1, locale_compare),
            def("match", 1, r#match),
            def("matchAll", 1, match_all),
            def("normalize", 0, normalize),
            def("padEnd", 1, pad_end),
            def("padStart", 1, pad_start),
            def("repeat", 1, repeat),
            def("replace", 2, replace),
            def("replaceAll", 2, replace_all),
            def("search", 1, search),
            def("slice", 2, slice),
            def("split", 2, split),
            def("startsWith", 1, starts_with),
            def("substr", 2, substr),
            def("substring", 2, substring),
            def("toLocaleLowerCase", 0, to_lower),
            def("toLocaleUpperCase", 0, to_upper),
            def("toLowerCase", 0, to_lower),
            def("toString", 0, value_of),
            def("toUpperCase", 0, to_upper),
            def("toWellFormed", 0, to_well_formed),
            def("trim", 0, trim_both),
            def("trimEnd", 0, trim_end),
            def("trimStart", 0, trim_start),
            def("valueOf", 0, value_of),
            def("@@iterator", 0, iterator),
            def("anchor", 1, markup),
            def("big", 0, markup),
            def("blink", 0, markup),
            def("bold", 0, markup),
            def("fixed", 0, markup),
            def("fontcolor", 1, markup),
            def("fontsize", 1, markup),
            def("italics", 0, markup),
            def("link", 1, markup),
            def("small", 0, markup),
            def("strike", 0, markup),
            def("sub", 0, markup),
            def("sup", 0, markup),
        ],
    );
    // Two functions that have an old name too.
    let proto = vm.proto(P::String);
    for (old, new) in [("trimLeft", "trimStart"), ("trimRight", "trimEnd")] {
        let new = vm.key(new);
        if let Some((f, _)) = vm.own_raw(proto, new) {
            vm.constant(proto, old, f, WC);
        }
    }
}

fn new_string(vm: &mut Vm, c: &Call) -> Res {
    let s = match c.arg(vm, 0) {
        _ if c.argc == 0 => names::empty,
        v @ Value::Sym(_) if !c.is_new() => {
            let Value::Sym(s) = v else { return Ok(v) };
            let mut text = Builder::new();
            text.text("Symbol(");
            if let Some(d) = vm.heap.syms[s.at()].description {
                text.push(&vm.heap.str(d));
            }
            text.text(")");
            return Ok(vm.text(text.finish()));
        }
        v => vm.to_string(v)?,
    };
    if !c.is_new() {
        return Ok(Value::Str(s));
    }
    vm.hold_value(Value::Str(s));
    let proto = vm.proto_for(c, P::String)?;
    vm.heap.str(s);
    Ok(Value::Obj(vm.alloc_with(proto, Kind::String(s))))
}
fn from_char_code(vm: &mut Vm, c: &Call) -> Res {
    let mut out = Builder::new();
    for i in 0..c.argc {
        out.unit(vm.to_int32(c.arg(vm, i))? as u16);
    }
    Ok(vm.text(out.finish()))
}
fn from_code_point(vm: &mut Vm, c: &Call) -> Res {
    let mut out = Builder::new();
    for i in 0..c.argc {
        let n = vm.to_number(c.arg(vm, i))?;
        if n.trunc() != n || !(0.0..=1114111.0).contains(&n) {
            return vm.range_error("a code point is a whole number from 0 to 0x10FFFF");
        }
        out.point(n as u32);
    }
    Ok(vm.text(out.finish()))
}
fn raw(vm: &mut Vm, c: &Call) -> Res {
    let parts = vm.to_object(c.arg(vm, 0))?;
    let parts = vm.get(parts, Key::Str(names::raw))?;
    let parts = vm.to_object(parts)?;
    vm.hold_value(Value::Obj(parts));
    let len = vm.length_of(parts)?;
    let mut out = Builder::new();
    let mark = vm.mark();
    let mut i = 0.0;
    while i < len {
        vm.turn()?;
        let part = vm.item(parts, i)?;
        out.push(&vm.to_str(part)?);
        i += 1.0;
        if i < len && (i as usize) < c.argc {
            out.push(&vm.to_str(c.arg(vm, i as usize))?);
        }
        fits(vm, out.len() as f64)?;
        vm.sweep_to(mark);
    }
    Ok(vm.text(out.finish()))
}
pub fn fits(vm: &mut Vm, len: f64) -> Res<()> {
    if len > MAX_LENGTH as f64 {
        return vm.range_error("the string is too long");
    }
    vm.room(len as usize)
}

/// The text that a method was called on.
fn this_id(vm: &mut Vm, c: &Call) -> Res<StrId> {
    match c.this {
        Value::Str(s) => Ok(s),
        Value::Undefined | Value::Null => vm.type_error("undefined and null are no strings"),
        v => {
            let s = vm.to_string(v)?;
            vm.hold_value(Value::Str(s));
            Ok(s)
        }
    }
}
fn this_text(vm: &mut Vm, c: &Call) -> Res<JsStr> {
    let s = this_id(vm, c)?;
    Ok(vm.heap.str(s))
}
fn value_of(vm: &mut Vm, c: &Call) -> Res {
    match c.this {
        Value::Str(_) => return Ok(c.this),
        Value::Obj(o) => {
            if let Kind::String(s) = vm.heap.o(o).kind {
                return Ok(Value::Str(s));
            }
        }
        _ => {}
    }
    vm.type_error("this is no string")
}
/// A part of a string as a value.
pub fn part(vm: &mut Vm, s: StrId, start: usize, end: usize) -> Value {
    if start >= end {
        return Value::Str(names::empty);
    }
    if start == 0 && end == vm.heap.len(s) {
        return Value::Str(s);
    }
    if end - start == 1 {
        let u = vm.heap.unit_at(s, start).unwrap_or(0);
        return Value::Str(vm.heap.unit(u));
    }
    let text = vm.heap.str(s);
    vm.text(text.slice(start..end))
}

fn at(vm: &mut Vm, c: &Call) -> Res {
    let s = this_id(vm, c)?;
    let n = vm.to_integer(c.arg(vm, 0))?;
    let len = vm.heap.len(s) as f64;
    let i = if n < 0.0 { len + n } else { n };
    if i < 0.0 || i >= len {
        return Ok(Value::Undefined);
    }
    Ok(part(vm, s, i as usize, i as usize + 1))
}
/// The unit that the first argument asks for, if there is one.
fn unit(vm: &mut Vm, c: &Call) -> Res<Option<(StrId, usize)>> {
    let s = this_id(vm, c)?;
    let i = vm.to_integer(c.arg(vm, 0))?;
    let ok = i >= 0.0 && i < vm.heap.len(s) as f64;
    Ok(ok.then_some((s, i as usize)))
}
fn char_at(vm: &mut Vm, c: &Call) -> Res {
    Ok(match unit(vm, c)? {
        Some((s, i)) => part(vm, s, i, i + 1),
        None => Value::Str(names::empty),
    })
}
fn char_code_at(vm: &mut Vm, c: &Call) -> Res {
    Ok(match unit(vm, c)? {
        Some((s, i)) => Value::from(u32::from(vm.heap.unit_at(s, i).unwrap_or(0))),
        None => Value::Num(f64::NAN),
    })
}
fn code_point_at(vm: &mut Vm, c: &Call) -> Res {
    Ok(match unit(vm, c)? {
        Some((s, i)) => Value::from(vm.heap.str(s).code_point(i).0),
        None => Value::Undefined,
    })
}
fn concat(vm: &mut Vm, c: &Call) -> Res {
    let mut s = this_id(vm, c)?;
    for i in 0..c.argc {
        let more = vm.to_string(c.arg(vm, i))?;
        if let Value::Str(both) = vm.concat(s, more)? {
            s = both;
        }
    }
    Ok(Value::Str(s))
}
/// Whether a value is a regular expression, or says that it is one.
pub fn is_regexp(vm: &mut Vm, v: Value) -> Res<bool> {
    let Value::Obj(o) = v else { return Ok(false) };
    match vm.get(o, Key::Sym(vm.sym(sym::r#match)))? {
        Value::Undefined => Ok(matches!(vm.heap.o(o).kind, Kind::RegExp(_))),
        v => Ok(vm.truthy(v)),
    }
}
/// The text and what to look for in it, which cannot be a regular expression.
fn needle(vm: &mut Vm, c: &Call) -> Res<(JsStr, JsStr)> {
    let s = this_text(vm, c)?;
    let v = c.arg(vm, 0);
    if is_regexp(vm, v)? {
        return vm.type_error("the argument cannot be a regular expression");
    }
    Ok((s, vm.to_str(v)?))
}
fn ends_with(vm: &mut Vm, c: &Call) -> Res {
    let (s, n) = needle(vm, c)?;
    let len = s.len() as f64;
    let end = match c.arg(vm, 1) {
        Value::Undefined => len,
        v => vm.to_integer(v)?.clamp(0.0, len),
    };
    let start = (end as usize).checked_sub(n.len());
    Ok(Value::Bool(start.is_some_and(|i| s.matches(&n, i))))
}
fn starts_with(vm: &mut Vm, c: &Call) -> Res {
    let (s, n) = needle(vm, c)?;
    let start = vm.to_integer(c.arg(vm, 1))?.clamp(0.0, s.len() as f64);
    Ok(Value::Bool(s.matches(&n, start as usize)))
}
fn includes(vm: &mut Vm, c: &Call) -> Res {
    let (s, n) = needle(vm, c)?;
    let start = vm.to_integer(c.arg(vm, 1))?.clamp(0.0, s.len() as f64);
    Ok(Value::Bool(s.find(&n, start as usize).is_some()))
}
fn place(i: Option<usize>) -> Value {
    i.map_or(Value::Num(-1.0), Value::from)
}
fn index_of(vm: &mut Vm, c: &Call) -> Res {
    let s = this_text(vm, c)?;
    let n = vm.to_str(c.arg(vm, 0))?;
    let start = vm.to_integer(c.arg(vm, 1))?.clamp(0.0, s.len() as f64);
    Ok(place(s.find(&n, start as usize)))
}
fn last_index_of(vm: &mut Vm, c: &Call) -> Res {
    let s = this_text(vm, c)?;
    let n = vm.to_str(c.arg(vm, 0))?;
    let from = vm.to_number(c.arg(vm, 1))?;
    let from = if from.is_nan() {
        f64::INFINITY
    } else {
        from.trunc()
    };
    Ok(place(s.rfind(&n, from.clamp(0.0, s.len() as f64) as usize)))
}
fn is_well_formed(vm: &mut Vm, c: &Call) -> Res {
    let s = this_text(vm, c)?;
    let ok = matches!(s, JsStr::L(_)) || s.code_points().all(|c| char::from_u32(c).is_some());
    Ok(Value::Bool(ok))
}
fn to_well_formed(vm: &mut Vm, c: &Call) -> Res {
    let s = this_id(vm, c)?;
    match vm.heap.str(s) {
        JsStr::L(_) => Ok(Value::Str(s)),
        text => Ok(vm.text(text.to_text())),
    }
}
fn locale_compare(vm: &mut Vm, c: &Call) -> Res {
    let s = this_text(vm, c)?;
    let t = vm.to_str(c.arg(vm, 0))?;
    Ok(Value::from(unicode::compare(&s, &t) as i32))
}
fn normalize(vm: &mut Vm, c: &Call) -> Res {
    let s = this_id(vm, c)?;
    let form = match c.arg(vm, 0) {
        Value::Undefined => "NFC".into(),
        v => vm.to_str(v)?.to_text(),
    };
    let (composes, compatible) = match form.as_str() {
        "NFC" => (true, false),
        "NFD" => (false, false),
        "NFKC" => (true, true),
        "NFKD" => (false, true),
        _ => return vm.range_error("a normal form is NFC, NFD, NFKC, or NFKD"),
    };
    let text = vm.heap.str(s);
    if text.ascii().is_some() {
        return Ok(Value::Str(s));
    }
    Ok(vm.text(unicode::normalize(&text, composes, compatible)))
}
fn pad(vm: &mut Vm, c: &Call, start: bool) -> Res {
    let s = this_id(vm, c)?;
    let wanted = vm.to_length(c.arg(vm, 0))?;
    let len = vm.heap.len(s);
    if wanted <= len as f64 {
        return Ok(Value::Str(s));
    }
    let fill = match c.arg(vm, 1) {
        Value::Undefined => " ".into(),
        v => vm.to_str(v)?,
    };
    if fill.is_empty() {
        return Ok(Value::Str(s));
    }
    fits(vm, wanted)?;
    let count = wanted as usize - len;
    let text = vm.heap.str(s);
    let mut out = Builder::new();
    if !start {
        out.push(&text);
    }
    for _ in 0..count / fill.len() {
        out.push(&fill);
    }
    out.part(&fill, 0..count % fill.len());
    if start {
        out.push(&text);
    }
    Ok(vm.text(out.finish()))
}
fn pad_end(vm: &mut Vm, c: &Call) -> Res {
    pad(vm, c, false)
}
fn pad_start(vm: &mut Vm, c: &Call) -> Res {
    pad(vm, c, true)
}
fn repeat(vm: &mut Vm, c: &Call) -> Res {
    let s = this_text(vm, c)?;
    let n = vm.to_integer(c.arg(vm, 0))?;
    if n < 0.0 || n.is_infinite() {
        return vm.range_error("a string can be repeated 0 times or more, and not without end");
    }
    if s.is_empty() || n == 0.0 {
        return Ok(Value::Str(names::empty));
    }
    fits(vm, s.len() as f64 * n)?;
    Ok(match s {
        JsStr::L(b) => vm.text(JsStr::from_latin1(&b.repeat(n as usize))),
        JsStr::W(u) => vm.text(JsStr::from_units(&u.repeat(n as usize))),
    })
}
fn slice(vm: &mut Vm, c: &Call) -> Res {
    let s = this_id(vm, c)?;
    let len = vm.heap.len(s) as f64;
    let start = vm.relative(c.arg(vm, 0), len, 0.0)?;
    let end = vm.relative(c.arg(vm, 1), len, len)?;
    Ok(part(vm, s, start as usize, end as usize))
}
fn substr(vm: &mut Vm, c: &Call) -> Res {
    let s = this_id(vm, c)?;
    let len = vm.heap.len(s) as f64;
    let start = vm.relative(c.arg(vm, 0), len, 0.0)?;
    let count = match c.arg(vm, 1) {
        Value::Undefined => len,
        v => vm.to_integer(v)?.clamp(0.0, len),
    };
    Ok(part(
        vm,
        s,
        start as usize,
        (start + count).min(len) as usize,
    ))
}
fn substring(vm: &mut Vm, c: &Call) -> Res {
    let s = this_id(vm, c)?;
    let len = vm.heap.len(s) as f64;
    let start = vm.to_integer(c.arg(vm, 0))?.clamp(0.0, len);
    let end = match c.arg(vm, 1) {
        Value::Undefined => len,
        v => vm.to_integer(v)?.clamp(0.0, len),
    };
    Ok(part(
        vm,
        s,
        start.min(end) as usize,
        start.max(end) as usize,
    ))
}
fn to_lower(vm: &mut Vm, c: &Call) -> Res {
    let s = this_text(vm, c)?;
    Ok(vm.text(unicode::to_lower(&s)))
}
fn to_upper(vm: &mut Vm, c: &Call) -> Res {
    let s = this_text(vm, c)?;
    Ok(vm.text(unicode::to_upper(&s)))
}
fn trim_both(vm: &mut Vm, c: &Call) -> Res {
    let s = this_text(vm, c)?;
    Ok(vm.text(trim(&s, true, true)))
}
fn trim_end(vm: &mut Vm, c: &Call) -> Res {
    let s = this_text(vm, c)?;
    Ok(vm.text(trim(&s, false, true)))
}
fn trim_start(vm: &mut Vm, c: &Call) -> Res {
    let s = this_text(vm, c)?;
    Ok(vm.text(trim(&s, true, false)))
}
fn iterator(vm: &mut Vm, c: &Call) -> Res {
    let s = this_id(vm, c)?;
    let kind = Kind::StringIter(Box::new((s, 0)));
    Ok(Value::Obj(vm.alloc(P::StringIterator, kind)))
}
/// The methods that put a string into a tag of HTML (section B.2.2).
fn markup(vm: &mut Vm, c: &Call) -> Res {
    let s = this_text(vm, c)?;
    let name = match vm.heap.o(c.func).kind {
        Kind::Native(def) => def.name,
        _ => "",
    };
    let (tag, attribute) = match name {
        "anchor" => ("a", "name"),
        "link" => ("a", "href"),
        "fontcolor" => ("font", "color"),
        "fontsize" => ("font", "size"),
        "bold" => ("b", ""),
        "italics" => ("i", ""),
        "fixed" => ("tt", ""),
        name => (name, ""),
    };
    let mut out = Builder::new();
    out.text("<");
    out.text(tag);
    if !attribute.is_empty() {
        let v = vm.to_str(c.arg(vm, 0))?;
        out.text(&format!(" {attribute}=\""));
        for u in v.units() {
            if u == 34 {
                out.text("&quot;");
            } else {
                out.unit(u);
            }
        }
        out.text("\"");
    }
    out.text(">");
    out.push(&s);
    out.text(&format!("</{tag}>"));
    Ok(vm.text(out.finish()))
}

// What can work with a regular expression.

/// Let an object that is the first argument do it, if it has a method for that.
fn delegate(vm: &mut Vm, c: &Call, symbol: usize, more: Option<Value>) -> Res<Option<Value>> {
    if c.this.is_nullish() {
        return vm.type_error("undefined and null are no strings");
    }
    let v = c.arg(vm, 0);
    if !v.is_object() {
        return Ok(None);
    }
    let key = Key::Sym(vm.sym(symbol));
    let Some(f) = vm.method(v, key)? else {
        return Ok(None);
    };
    match more {
        Some(more) => vm.call(f, v, &[c.this, more]),
        None => vm.call(f, v, &[c.this]),
    }
    .map(Some)
}
/// Make a regular expression of the first argument, and call its method.
fn with_regexp(vm: &mut Vm, c: &Call, symbol: usize, flags: &str) -> Res {
    let s = this_id(vm, c)?;
    let source = match c.arg(vm, 0) {
        Value::Undefined => names::empty,
        v => vm.to_string(v)?,
    };
    let flags = vm.heap.string(flags);
    let r = vm.new_regexp(source, flags)?;
    let key = Key::Sym(vm.sym(symbol));
    let f = vm.get(r, key)?;
    vm.call(f, Value::Obj(r), &[Value::Str(s)])
}
fn r#match(vm: &mut Vm, c: &Call) -> Res {
    match delegate(vm, c, sym::r#match, None)? {
        Some(r) => Ok(r),
        None => with_regexp(vm, c, sym::r#match, ""),
    }
}
/// A regular expression that is to find everything has to have the flag for it.
fn needs_global(vm: &mut Vm, c: &Call) -> Res<()> {
    let v = c.arg(vm, 0);
    if c.this.is_nullish() {
        return vm.type_error("undefined and null are no strings");
    }
    if is_regexp(vm, v)? {
        let flags = vm.get_of(v, Key::Str(names::flags))?;
        if flags.is_nullish() {
            return vm.type_error("the regular expression has no flags");
        }
        if !vm.to_str(flags)?.units().any(|u| u == 103) {
            return vm.type_error("the regular expression needs the flag g");
        }
    }
    Ok(())
}
fn match_all(vm: &mut Vm, c: &Call) -> Res {
    needs_global(vm, c)?;
    match delegate(vm, c, sym::matchAll, None)? {
        Some(r) => Ok(r),
        None => with_regexp(vm, c, sym::matchAll, "g"),
    }
}
fn search(vm: &mut Vm, c: &Call) -> Res {
    match delegate(vm, c, sym::search, None)? {
        Some(r) => Ok(r),
        None => with_regexp(vm, c, sym::search, ""),
    }
}
fn replace(vm: &mut Vm, c: &Call) -> Res {
    match delegate(vm, c, sym::replace, Some(c.arg(vm, 1)))? {
        Some(r) => Ok(r),
        None => replace_text(vm, c, false),
    }
}
fn replace_all(vm: &mut Vm, c: &Call) -> Res {
    needs_global(vm, c)?;
    match delegate(vm, c, sym::replace, Some(c.arg(vm, 1)))? {
        Some(r) => Ok(r),
        None => replace_text(vm, c, true),
    }
}
fn replace_text(vm: &mut Vm, c: &Call, all: bool) -> Res {
    let s = this_id(vm, c)?;
    let wanted = vm.to_string(c.arg(vm, 0))?;
    vm.hold_value(Value::Str(wanted));
    let f = c.arg(vm, 1);
    let calls = vm.is_callable(f);
    let new = if calls {
        names::empty
    } else {
        vm.to_string(f)?
    };
    let new = vm.heap.str(new);
    let (text, needle) = (vm.heap.str(s), vm.heap.str(wanted));
    let mut out = Builder::new();
    let (mut from, mut at) = (0, 0);
    let mark = vm.mark();
    while let Some(i) = text.find(&needle, at) {
        vm.turn()?;
        out.part(&text, from..i);
        from = i + needle.len();
        if calls {
            let args = [Value::Str(wanted), Value::from(i), Value::Str(s)];
            let r = vm.call(f, Value::Undefined, &args)?;
            out.push(&vm.to_str(r)?);
            vm.sweep_to(mark);
        } else {
            let found = Found {
                text: &text,
                whole: None,
                start: i,
                end: from,
                groups: &[],
                names: Value::Undefined,
            };
            expand(vm, &found, &new, &mut out)?;
        }
        fits(vm, out.len() as f64)?;
        at = i + needle.len().max(1);
        if !all || at > text.len() {
            break;
        }
    }
    if from == 0 && at == 0 {
        return Ok(Value::Str(s));
    }
    out.part(&text, from..text.len());
    fits(vm, out.len() as f64)?;
    Ok(vm.text(out.finish()))
}
/// What `replace` found: the place, and what the groups have.
#[derive(Clone, Copy)]
pub struct Found<'a> {
    pub text: &'a JsStr,
    /// What was found, where that may not be what stands there.
    pub whole: Option<&'a JsStr>,
    pub start: usize,
    pub end: usize,
    pub groups: &'a [Value],
    pub names: Value,
}
/// Write the replacement, where `$` stands for parts of what was found (section 22.1.3.19.1).
pub fn expand(vm: &mut Vm, m: &Found, new: &JsStr, out: &mut Builder) -> Res<()> {
    const DOLLAR: u16 = 36;
    let digit = |i: usize| {
        new.get(i)
            .and_then(|u| (48..58).contains(&u).then(|| u as usize - 48))
    };
    let mut i = 0;
    while i < new.len() {
        let next = (i..new.len()).find(|i| new.at(*i) == DOLLAR);
        let at = next.unwrap_or(new.len());
        out.part(new, i..at);
        fits(vm, out.len() as f64)?;
        if next.is_none() {
            break;
        }
        i = at + 1;
        match new.get(i) {
            Some(36) => out.unit(DOLLAR),
            Some(38) => match m.whole {
                Some(whole) => out.push(whole),
                None => out.part(m.text, m.start..m.end),
            },
            Some(96) => out.part(m.text, 0..m.start),
            Some(39) => out.part(m.text, m.end.min(m.text.len())..m.text.len()),
            Some(48..58) => {
                let one = digit(i).unwrap_or(0);
                let two = digit(i + 1).map(|d| one * 10 + d);
                let ok = |n: &usize| *n > 0 && *n <= m.groups.len();
                let n = match (two.filter(ok), Some(one).filter(ok)) {
                    (Some(n), _) => {
                        i += 1;
                        n
                    }
                    (None, Some(n)) => n,
                    _ => {
                        out.unit(DOLLAR);
                        continue;
                    }
                };
                if !m.groups[n - 1].is_undefined() {
                    out.push(&vm.to_str(m.groups[n - 1])?);
                }
            }
            Some(60) if !m.names.is_undefined() => {
                let Some(end) = (i..new.len()).find(|i| new.at(*i) == 62) else {
                    out.unit(DOLLAR);
                    continue;
                };
                let name = vm.heap.string(new.slice(i + 1..end));
                let key = vm.heap.key_of(name);
                let v = vm.get_of(m.names, key)?;
                if !v.is_undefined() {
                    out.push(&vm.to_str(v)?);
                }
                i = end;
            }
            _ => {
                out.unit(DOLLAR);
                continue;
            }
        }
        i += 1;
    }
    Ok(())
}
fn split(vm: &mut Vm, c: &Call) -> Res {
    if let Some(r) = delegate(vm, c, sym::split, Some(c.arg(vm, 1)))? {
        return Ok(r);
    }
    let s = this_id(vm, c)?;
    let limit = match c.arg(vm, 1) {
        Value::Undefined => u32::MAX,
        v => vm.to_int32(v)? as u32,
    };
    let v = c.arg(vm, 0);
    let by = vm.to_str(v)?;
    let out = Value::Obj(vm.new_array(vec![]));
    if limit == 0 {
        return Ok(out);
    }
    if v.is_undefined() {
        vm.push_elem(out, Value::Str(s));
        return Ok(out);
    }
    let text = vm.heap.str(s);
    let mark = vm.mark();
    let mut count = 0;
    if by.is_empty() {
        vm.room(text.len() * 16)?;
        for u in text.units().take(limit as usize) {
            let one = Value::Str(vm.heap.unit(u));
            vm.push_elem(out, one);
            vm.sweep_to(mark);
        }
        return Ok(out);
    }
    let mut from = 0;
    while let Some(i) = text.find(&by, from) {
        vm.turn()?;
        let one = part(vm, s, from, i);
        vm.push_elem(out, one);
        vm.sweep_to(mark);
        count += 1;
        if count == limit {
            return Ok(out);
        }
        from = i + by.len();
    }
    let last = part(vm, s, from, text.len());
    vm.push_elem(out, last);
    Ok(out)
}
