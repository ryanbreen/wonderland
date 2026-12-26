//! `RegExp` (sections 22.2.4 to 22.2.9).
use super::{
    string::{expand, is_regexp, part, Found},
    *,
};
use crate::{
    code::{ErrorKind, Literal},
    regexp::{Program, Stop, MEMORY},
    string::{is_space, Builder, JsStr},
};
use std::rc::Rc;

/// The flags in the order in which `flags` gives them, and their getters.
const FLAGS: [(u8, StrId); 8] = [
    (b'd', names::hasIndices),
    (b'g', names::global),
    (b'i', names::ignoreCase),
    (b'm', names::multiline),
    (b's', names::dotAll),
    (b'u', names::unicode),
    (b'v', names::unicodeSets),
    (b'y', names::sticky),
];

pub fn install(vm: &mut Vm) {
    vm.global_class(
        P::RegExp,
        ctor!("RegExp", 2, regexp),
        defs![def("escape", 1, escape), SPECIES],
        defs![
            def("exec", 1, exec),
            def("get dotAll", 0, flag),
            def("get flags", 0, flags),
            def("get global", 0, flag),
            def("get hasIndices", 0, flag),
            def("get ignoreCase", 0, flag),
            def("get multiline", 0, flag),
            def("get source", 0, source),
            def("get sticky", 0, flag),
            def("get unicode", 0, flag),
            def("get unicodeSets", 0, flag),
            def("compile", 2, compile),
            def("test", 1, test),
            def("toString", 0, to_string),
            def("@@match", 1, r#match),
            def("@@matchAll", 1, match_all),
            def("@@replace", 2, replace),
            def("@@search", 1, search),
            def("@@split", 2, split),
        ],
    );
    let proto = vm.proto(P::RegExpStringIterator);
    vm.functions(proto, defs![def("next", 0, next)]);
    vm.tag(proto, "RegExp String Iterator");

    // New ones begin with the shape that has `lastIndex`.
    let realm = vm.realm as usize;
    let proto = vm.proto(P::RegExp);
    let root = vm.heap.root_shape(proto);
    let shape = vm.heap.next_shape(root, Key::Str(names::lastIndex), W);
    let shape = shape.unwrap_or(root);
    vm.heap.kept_shapes.push(shape);
    vm.realms[realm].regexp = shape;
    let o = vm.heap.o(proto);
    vm.realms[realm].regexp_proto = (o.shape, o.slots.clone());
}

fn this_regexp(vm: &mut Vm, v: Value) -> Res<ObjId> {
    match v {
        Value::Obj(o) if matches!(vm.heap.o(o).kind, Kind::RegExp(_)) => Ok(o),
        _ => vm.type_error("this is no regular expression"),
    }
}
fn this_object(vm: &mut Vm, c: &Call) -> Res<ObjId> {
    match c.this {
        Value::Obj(o) => Ok(o),
        _ => vm.type_error("this is no object"),
    }
}

impl Vm {
    fn compile_regexp(&mut self, source: StrId, flags: StrId) -> Res<Rc<Program>> {
        let (text, options) = (self.heap.str(source), self.heap.str(flags));
        let mut made = Program::new(&text, &options, self.heap.left());
        if let Err(MEMORY) = made {
            self.collect();
            made = Program::new(&text, &options, self.heap.left().max(1 << 16));
        }
        match made {
            Ok(p) => {
                self.heap.charge(p.weight());
                Ok(Rc::new(p))
            }
            Err(MEMORY) => self.range_error("the regular expression needs too much memory"),
            Err(why) => {
                let (text, options) = (text.to_text(), options.to_text());
                let text = format!("in the regular expression /{text}/{options}, {why}");
                self.throw(ErrorKind::Syntax, text)
            }
        }
    }
    fn regexp_object(
        &mut self,
        proto: ObjId,
        source: StrId,
        flags: StrId,
        program: Rc<Program>,
    ) -> ObjId {
        let kind = Kind::RegExp(Box::new(RegExp {
            source,
            flags,
            program,
        }));
        let zero = Value::Num(0.0);
        if proto == self.proto(P::RegExp) {
            let shape = self.here().regexp;
            let o = self.heap.alloc(shape, kind);
            self.heap.m(o).slots.push(zero);
            return o;
        }
        let o = self.alloc_with(proto, kind);
        self.heap.add_prop(o, Key::Str(names::lastIndex), zero, W);
        o
    }
    pub(crate) fn new_regexp(&mut self, source: StrId, flags: StrId) -> Res<ObjId> {
        let program = self.compile_regexp(source, flags)?;
        let proto = self.proto(P::RegExp);
        Ok(self.regexp_object(proto, source, flags, program))
    }
    pub(crate) fn regexp_literal(&mut self, l: &Literal) -> Res {
        let program = match l.program.get() {
            Some(p) => p.clone(),
            None => {
                let p = self.compile_regexp(l.source, l.flags)?;
                l.program.get_or_init(|| p).clone()
            }
        };
        let proto = self.proto(P::RegExp);
        Ok(Value::Obj(
            self.regexp_object(proto, l.source, l.flags, program),
        ))
    }
    fn regexp_of(&self, o: ObjId) -> Option<&RegExp> {
        match &self.heap.o(o).kind {
            Kind::RegExp(r) => Some(r),
            _ => None,
        }
    }
    fn regexp_program(&mut self, o: ObjId) -> Res<Rc<Program>> {
        match self.regexp_of(o) {
            Some(r) => Ok(r.program.clone()),
            None => self.type_error("this is no regular expression"),
        }
    }
    /// Whether nothing of a regular expression and its prototype was changed, so that no
    /// code of the script takes part in a search.
    fn is_plain_regexp(&self, o: ObjId) -> bool {
        let realm = self.here();
        let proto = self.heap.o(realm.protos[P::RegExp as usize]);
        self.regexp_of(o).is_some()
            && self.heap.o(o).shape == realm.regexp
            && matches!(self.heap.o(o).slots[..], [Value::Num(_)])
            && proto.shape == realm.regexp_proto.0
            && proto.slots == realm.regexp_proto.1
    }
    fn run_regexp(
        &mut self,
        p: &Program,
        s: &JsStr,
        at: usize,
        there: bool,
    ) -> Res<Option<Vec<usize>>> {
        let mut error = Value::Empty;
        let result = p.exec(s, at, there, &mut || match self.look_at_clock() {
            Ok(()) => true,
            Err(e) => {
                error = e;
                false
            }
        });
        match result {
            Ok(found) => Ok(found),
            Err(Stop::Time) => Err(error),
            Err(Stop::Memory) => self.range_error("the regular expression needs too much memory"),
        }
    }
    /// The places of the next match, with `lastIndex` read and written.
    fn exec_places(&mut self, o: ObjId, s: &JsStr) -> Res<Option<Vec<usize>>> {
        let key = Key::Str(names::lastIndex);
        let last = self.get(o, key)?;
        let last = self.to_length(last)?;
        let p = self.regexp_program(o)?;
        let sticky = p.flags.sticky;
        let keeps = sticky || p.flags.global;
        let at = if keeps { last } else { 0.0 };
        let found = if at > s.len() as f64 {
            None
        } else {
            self.run_regexp(&p, s, at as usize, sticky)?
        };
        if keeps {
            let last = found.as_ref().map_or(0, |f| f[1]);
            self.put(o, key, Value::from(last))?;
        }
        Ok(found)
    }
    /// The array that `exec` gives.
    fn match_array(&mut self, p: &Program, s: StrId, found: &[usize]) -> Res {
        let mut values = Vec::with_capacity(found.len() / 2);
        for at in found.chunks(2) {
            let v = match at[0] {
                usize::MAX => Value::Undefined,
                _ => part(self, s, at[0], at[1]),
            };
            self.hold_value(v);
            values.push(v);
        }
        let groups = self.groups(p, &values);
        let a = self.new_array(values);
        let index = Value::from(found[0]);
        for (key, v) in [
            (names::index, index),
            (names::input, Value::Str(s)),
            (names::groups, groups),
        ] {
            self.heap.add_prop(a, Key::Str(key), v, WEC);
        }
        if p.flags.indices {
            let mut pairs = vec![];
            for at in found.chunks(2) {
                let pair = match at[0] {
                    usize::MAX => Value::Undefined,
                    _ => {
                        let both = vec![Value::from(at[0]), Value::from(at[1])];
                        Value::Obj(self.new_array(both))
                    }
                };
                pairs.push(pair);
            }
            let groups = self.groups(p, &pairs);
            let all = self.new_array(pairs);
            self.heap
                .add_prop(all, Key::Str(names::groups), groups, WEC);
            let key = Key::Str(names::indices);
            self.heap.add_prop(a, key, Value::Obj(all), WEC);
        }
        Ok(Value::Obj(a))
    }
    /// The object with the groups that have names, of what each group has.
    fn groups(&mut self, p: &Program, values: &[Value]) -> Value {
        if !p.has_names() {
            return Value::Undefined;
        }
        let o = self.alloc_with(ObjId::NONE, Kind::Ordinary);
        for (name, v) in p.names.iter().zip(&values[1..]) {
            let Some(name) = name else { continue };
            let name = self.heap.string(name.clone());
            let key = self.heap.key_of(name);
            match self.own_raw(o, key) {
                None => self.heap.add_prop(o, key, *v, WEC),
                // One name for groups of which only one can take part.
                Some(_) if !v.is_undefined() => {
                    let _ = self.define_plain(o, key, *v, WEC);
                }
                Some(_) => {}
            }
        }
        Value::Obj(o)
    }
    fn builtin_exec(&mut self, o: ObjId, s: StrId) -> Res {
        let text = self.heap.str(s);
        let found = self.exec_places(o, &text)?;
        let p = self.regexp_program(o)?;
        match found {
            Some(found) => self.match_array(&p, s, &found),
            None => Ok(Value::Null),
        }
    }
    /// `RegExpExec`: the method `exec` of the object, whatever it is.
    fn regexp_exec(&mut self, o: ObjId, s: StrId) -> Res<Option<ObjId>> {
        let result = if self.is_plain_regexp(o) {
            self.builtin_exec(o, s)?
        } else {
            let f = self.get(o, Key::Str(names::exec))?;
            if self.is_callable(f) {
                self.call(f, Value::Obj(o), &[Value::Str(s)])?
            } else {
                self.builtin_exec(o, s)?
            }
        };
        match result {
            Value::Null => Ok(None),
            Value::Obj(o) => Ok(Some(o)),
            _ => self.type_error("exec gave neither an object nor null"),
        }
    }
    fn flags_of(&mut self, o: ObjId) -> Res<JsStr> {
        let v = self.get(o, Key::Str(names::flags))?;
        self.to_str(v)
    }
    /// Go past an empty match, or it would be found for ever.
    fn step_over(&mut self, o: ObjId, s: &JsStr, unicode: bool) -> Res<()> {
        let key = Key::Str(names::lastIndex);
        let at = self.get(o, key)?;
        let at = self.to_length(at)?;
        self.put(o, key, Value::Num(advance(s, at, unicode)))
    }
}
const WEC: u8 = W | E | C;

fn has(flags: &JsStr, flag: u8) -> bool {
    flags.units().any(|u| u == flag.into())
}
fn is_unicode(flags: &JsStr) -> bool {
    has(flags, b'u') || has(flags, b'v')
}
fn advance(s: &JsStr, at: f64, unicode: bool) -> f64 {
    if !unicode || at + 1.0 >= s.len() as f64 {
        return at + 1.0;
    }
    at + s.code_point(at as usize).1 as f64
}

fn regexp(vm: &mut Vm, c: &Call) -> Res {
    let (pattern, flags) = (c.arg(vm, 0), c.arg(vm, 1));
    let is_one = is_regexp(vm, pattern)?;
    if !c.is_new() && is_one && flags.is_undefined() {
        let ctor = vm.get_of(pattern, Key::Str(names::constructor))?;
        if ctor == Value::Obj(c.func) {
            return Ok(pattern);
        }
    }
    let inner = pattern.obj().and_then(|o| vm.regexp_of(o));
    let (source, options) = match inner {
        Some(r) => (
            Value::Str(r.source),
            if flags.is_undefined() {
                Value::Str(r.flags)
            } else {
                flags
            },
        ),
        None if is_one => {
            let source = vm.get_of(pattern, Key::Str(names::source))?;
            vm.hold_value(source);
            let flags = match flags {
                Value::Undefined => vm.get_of(pattern, Key::Str(names::flags))?,
                v => v,
            };
            (source, flags)
        }
        None => (pattern, flags),
    };
    let proto = vm.proto_for(c, P::RegExp)?;
    let (source, flags) = texts(vm, source, options)?;
    let program = vm.compile_regexp(source, flags)?;
    Ok(Value::Obj(vm.regexp_object(proto, source, flags, program)))
}
fn texts(vm: &mut Vm, source: Value, flags: Value) -> Res<(StrId, StrId)> {
    let mut text = |v: Value| match v {
        Value::Undefined => Res::Ok(names::empty),
        v => {
            let s = vm.to_string(v)?;
            vm.hold_value(Value::Str(s));
            Ok(s)
        }
    };
    Ok((text(source)?, text(flags)?))
}
/// `compile` of annex B: the same object with another pattern.
fn compile(vm: &mut Vm, c: &Call) -> Res {
    let o = this_regexp(vm, c.this)?;
    let (pattern, flags) = (c.arg(vm, 0), c.arg(vm, 1));
    let inner = pattern.obj().and_then(|o| vm.regexp_of(o));
    let inner = inner.map(|r| (Value::Str(r.source), Value::Str(r.flags)));
    let (source, options) = match inner {
        Some(_) if !flags.is_undefined() => {
            return vm.type_error("the flags cannot come with a regular expression")
        }
        Some(both) => both,
        None => (pattern, flags),
    };
    let (source, flags) = texts(vm, source, options)?;
    let program = vm.compile_regexp(source, flags)?;
    vm.heap.m(o).kind = Kind::RegExp(Box::new(RegExp {
        source,
        flags,
        program,
    }));
    vm.put(o, Key::Str(names::lastIndex), Value::Num(0.0))?;
    Ok(c.this)
}
fn escape(vm: &mut Vm, c: &Call) -> Res {
    let Value::Str(s) = c.arg(vm, 0) else {
        return vm.type_error("the argument is no string");
    };
    let mut out = Builder::new();
    for (i, u) in vm.heap.str(s).code_points().enumerate() {
        let c = char::from_u32(u).unwrap_or('\u{FFFD}');
        if i == 0 && c.is_ascii_alphanumeric() {
            out.text(&format!("\\x{u:02x}"));
        } else if "^$\\.*+?()[]{}|/".contains(c) {
            out.unit(92);
            out.point(u);
        } else if let Some(at) = "\t\n\x0B\x0C\r".find(c) {
            out.unit(92);
            out.unit(b"tnvfr"[at].into());
        } else if ",-=<>#&!%:;@~'`\"".contains(c)
            || u < 0x10000 && is_space(u as u16)
            || (0xD800..0xE000).contains(&u)
        {
            out.text(&if u < 256 {
                format!("\\x{u:02x}")
            } else {
                format!("\\u{u:04x}")
            });
        } else {
            out.point(u);
        }
    }
    Ok(vm.text(out.finish()))
}

fn exec(vm: &mut Vm, c: &Call) -> Res {
    let o = this_regexp(vm, c.this)?;
    let s = vm.to_string(c.arg(vm, 0))?;
    vm.hold_value(Value::Str(s));
    vm.builtin_exec(o, s)
}
/// The object and the text that a method works on.
fn subject(vm: &mut Vm, c: &Call) -> Res<(ObjId, StrId)> {
    let o = this_object(vm, c)?;
    let s = vm.to_string(c.arg(vm, 0))?;
    vm.hold_value(Value::Str(s));
    Ok((o, s))
}
fn test(vm: &mut Vm, c: &Call) -> Res {
    let (o, s) = subject(vm, c)?;
    if vm.is_plain_regexp(o) {
        let text = vm.heap.str(s);
        return Ok(Value::Bool(vm.exec_places(o, &text)?.is_some()));
    }
    Ok(Value::Bool(vm.regexp_exec(o, s)?.is_some()))
}
fn to_string(vm: &mut Vm, c: &Call) -> Res {
    let o = this_object(vm, c)?;
    let source = vm.get(o, Key::Str(names::source))?;
    let source = vm.to_str(source)?;
    let flags = vm.flags_of(o)?;
    let mut out = Builder::new();
    out.text("/");
    out.push(&source);
    out.text("/");
    out.push(&flags);
    Ok(vm.text(out.finish()))
}
fn flags(vm: &mut Vm, c: &Call) -> Res {
    let o = this_object(vm, c)?;
    let mut out = String::new();
    for (flag, name) in FLAGS {
        let v = vm.get(o, Key::Str(name))?;
        if vm.truthy(v) {
            out.push(flag.into());
        }
    }
    Ok(vm.text(out))
}
fn flag(vm: &mut Vm, c: &Call) -> Res {
    let o = this_object(vm, c)?;
    let Some(r) = vm.regexp_of(o) else {
        if o == vm.proto(P::RegExp) {
            return Ok(Value::Undefined);
        }
        return vm.type_error("this is no regular expression");
    };
    let f = r.program.flags;
    let name = match vm.heap.o(c.func).kind {
        Kind::Native(def) => &def.name[4..],
        _ => "",
    };
    Ok(Value::Bool(match name {
        "dotAll" => f.dot_all,
        "global" => f.global,
        "hasIndices" => f.indices,
        "ignoreCase" => f.ignore_case,
        "multiline" => f.multiline,
        "sticky" => f.sticky,
        "unicode" => f.unicode && !f.sets,
        _ => f.sets,
    }))
}
fn source(vm: &mut Vm, c: &Call) -> Res {
    let o = this_object(vm, c)?;
    let Some(source) = vm.regexp_of(o).map(|r| r.source) else {
        if o == vm.proto(P::RegExp) {
            return Ok(vm.text("(?:)"));
        }
        return vm.type_error("this is no regular expression");
    };
    let text = vm.heap.str(source);
    if text.is_empty() {
        return Ok(vm.text("(?:)"));
    }
    // What would end a literal has to have a backslash, except for a slash in a class.
    let mut out = Builder::new();
    let (mut escaped, mut class) = (false, false);
    for u in text.units() {
        let end = match u {
            10 => Some("\\n"),
            13 => Some("\\r"),
            0x2028 => Some("\\u2028"),
            0x2029 => Some("\\u2029"),
            47 if !escaped && !class => Some("\\/"),
            _ => None,
        };
        match end {
            Some(end) if escaped => out.text(&end[1..]),
            Some(end) => out.text(end),
            None => out.unit(u),
        }
        match u {
            _ if escaped => escaped = false,
            92 => escaped = true,
            91 => class = true,
            93 => class = false,
            _ => {}
        }
    }
    Ok(vm.text(out.finish()))
}

// The methods with symbols for names.

fn r#match(vm: &mut Vm, c: &Call) -> Res {
    let (o, s) = subject(vm, c)?;
    let flags = vm.flags_of(o)?;
    if !has(&flags, b'g') {
        return Ok(vm.regexp_exec(o, s)?.map_or(Value::Null, Value::Obj));
    }
    let unicode = is_unicode(&flags);
    let text = vm.heap.str(s);
    let key = Key::Str(names::lastIndex);
    vm.put(o, key, Value::Num(0.0))?;
    let out = Value::Obj(vm.new_array(vec![]));
    let mark = vm.mark();
    let mut count = 0;
    loop {
        vm.turn()?;
        let one = if vm.is_plain_regexp(o) {
            match vm.exec_places(o, &text)? {
                Some(found) => part(vm, s, found[0], found[1]),
                None => break,
            }
        } else {
            match vm.regexp_exec(o, s)? {
                Some(found) => {
                    let v = vm.get(found, Key::Idx(0))?;
                    Value::Str(vm.to_string(v)?)
                }
                None => break,
            }
        };
        vm.push_elem(out, one);
        count += 1;
        if let Value::Str(one) = one {
            if vm.heap.len(one) == 0 {
                vm.step_over(o, &text, unicode)?;
            }
        }
        vm.sweep_to(mark);
    }
    Ok(if count == 0 { Value::Null } else { out })
}
fn match_all(vm: &mut Vm, c: &Call) -> Res {
    let (o, s) = subject(vm, c)?;
    let ctor = vm.species_ctor(o, P::RegExp)?;
    let flags = vm.get(o, Key::Str(names::flags))?;
    let flags = vm.to_string(flags)?;
    vm.hold_value(Value::Str(flags));
    let f = ctor.obj().unwrap_or(ObjId::NONE);
    let matcher = vm.construct(f, &[Value::Obj(o), Value::Str(flags)], f)?;
    let key = Key::Str(names::lastIndex);
    let last = vm.get(o, key)?;
    let last = vm.to_length(last)?;
    vm.put(matcher, key, Value::Num(last))?;
    let flags = vm.heap.str(flags);
    let i = RegExpIter {
        matcher: Value::Obj(matcher),
        string: Value::Str(s),
        global: has(&flags, b'g'),
        unicode: is_unicode(&flags),
        done: false,
    };
    let kind = Kind::RegExpIter(Box::new(i));
    Ok(Value::Obj(vm.alloc(P::RegExpStringIterator, kind)))
}
fn next(vm: &mut Vm, c: &Call) -> Res {
    let i = c.this.obj().and_then(|o| match &vm.heap.o(o).kind {
        Kind::RegExpIter(i) => Some((o, i.matcher, i.string, i.global, i.unicode, i.done)),
        _ => None,
    });
    let Some((o, Value::Obj(matcher), Value::Str(s), global, unicode, done)) = i else {
        return vm.type_error("this is no iterator of a regular expression");
    };
    if done {
        return Ok(vm.result(Value::Undefined, true));
    }
    let found = vm.regexp_exec(matcher, s)?;
    if found.is_none() || !global {
        if let Kind::RegExpIter(i) = &mut vm.heap.m(o).kind {
            i.done = true;
        }
    }
    let Some(found) = found else {
        return Ok(vm.result(Value::Undefined, true));
    };
    vm.hold_value(Value::Obj(found));
    if global {
        let v = vm.get(found, Key::Idx(0))?;
        if vm.to_str(v)?.is_empty() {
            let text = vm.heap.str(s);
            vm.step_over(matcher, &text, unicode)?;
        }
    }
    Ok(vm.result(Value::Obj(found), false))
}
fn search(vm: &mut Vm, c: &Call) -> Res {
    let (o, s) = subject(vm, c)?;
    let key = Key::Str(names::lastIndex);
    let zero = Value::Num(0.0);
    let before = vm.get(o, key)?;
    vm.hold_value(before);
    if !vm.same(before, zero, true) {
        vm.put(o, key, zero)?;
    }
    let found = vm.regexp_exec(o, s)?;
    let after = vm.get(o, key)?;
    if !vm.same(after, before, true) {
        vm.put(o, key, before)?;
    }
    match found {
        Some(found) => vm.get(found, Key::Str(names::index)),
        None => Ok(Value::Num(-1.0)),
    }
}
/// What `replace` puts in: what a function gives, or a text with parts of the match.
enum New {
    Function(Value),
    Text(JsStr),
}
impl New {
    fn write(
        &self,
        vm: &mut Vm,
        s: StrId,
        m: &Found,
        matched: Value,
        out: &mut Builder,
    ) -> Res<()> {
        match self {
            New::Function(f) => {
                let mut args = vec![matched];
                args.extend_from_slice(m.groups);
                args.extend([Value::from(m.start), Value::Str(s)]);
                if !m.names.is_undefined() {
                    args.push(m.names);
                }
                let v = vm.call(*f, Value::Undefined, &args)?;
                out.push(&vm.to_str(v)?);
            }
            New::Text(new) => {
                let mut m = *m;
                if !m.names.is_undefined() {
                    m.names = Value::Obj(vm.to_object(m.names)?);
                }
                expand(vm, &m, new, out)?;
            }
        }
        string::fits(vm, out.len() as f64)
    }
}
fn replace(vm: &mut Vm, c: &Call) -> Res {
    let (o, s) = subject(vm, c)?;
    let new = match c.arg(vm, 1) {
        f if vm.is_callable(f) => New::Function(f),
        v => New::Text(vm.to_str(v)?),
    };
    let flags = vm.flags_of(o)?;
    let global = has(&flags, b'g');
    let unicode = is_unicode(&flags);
    let text = vm.heap.str(s);
    let key = Key::Str(names::lastIndex);
    if global {
        vm.put(o, key, Value::Num(0.0))?;
    }
    if vm.is_plain_regexp(o) {
        return replace_plain(vm, o, s, &new);
    }
    let mut results = vec![];
    loop {
        vm.turn()?;
        let Some(found) = vm.regexp_exec(o, s)? else {
            break;
        };
        vm.hold_value(Value::Obj(found));
        results.push(found);
        if !global {
            break;
        }
        let v = vm.get(found, Key::Idx(0))?;
        if vm.to_str(v)?.is_empty() {
            vm.step_over(o, &text, unicode)?;
        }
    }
    let mut out = Builder::new();
    let mut at = 0;
    let mark = vm.mark();
    for found in results {
        vm.turn()?;
        let count = vm.length_of(found)?;
        let v = vm.get(found, Key::Idx(0))?;
        let matched = vm.to_string(v)?;
        vm.hold_value(Value::Str(matched));
        let len = vm.heap.len(matched);
        let v = vm.get(found, Key::Str(names::index))?;
        let start = vm.to_integer(v)?.clamp(0.0, text.len() as f64) as usize;
        let mut groups = vec![];
        let mut i = 1.0;
        while i < count {
            vm.turn()?;
            let k = vm.key_from(i);
            let mut v = vm.get(found, k)?;
            if !v.is_undefined() {
                v = Value::Str(vm.to_string(v)?);
            }
            vm.hold_value(v);
            groups.push(v);
            i += 1.0;
        }
        let names = vm.get(found, Key::Str(names::groups))?;
        let whole = vm.heap.str(matched);
        let m = Found {
            text: &text,
            whole: Some(&whole),
            start,
            end: (start + len).min(text.len()),
            groups: &groups,
            names,
        };
        let mut one = Builder::new();
        new.write(vm, s, &m, Value::Str(matched), &mut one)?;
        if start >= at {
            out.part(&text, at..start);
            out.push(&one.finish());
            string::fits(vm, out.len() as f64)?;
            at = (start + len).min(text.len());
        }
        vm.sweep_to(mark);
    }
    if at < text.len() {
        out.part(&text, at..text.len());
    }
    Ok(vm.text(out.finish()))
}
/// The same without arrays, for a regular expression that nobody changed.
fn replace_plain(vm: &mut Vm, o: ObjId, s: StrId, new: &New) -> Res {
    let text = vm.heap.str(s);
    let p = vm.regexp_program(o)?;
    // All are found before a function runs, which could change the regular expression.
    let mut results = vec![];
    if p.flags.global {
        let mut at = 0;
        while at <= text.len() {
            vm.turn()?;
            let Some(found) = vm.run_regexp(&p, &text, at, p.flags.sticky)? else {
                break;
            };
            let end = found[1];
            at = if found[0] == end {
                advance(&text, end as f64, p.flags.unicode) as usize
            } else {
                end
            };
            vm.room(results.len() * 48)?;
            results.push(found);
        }
    } else {
        results.extend(vm.exec_places(o, &text)?);
    }
    if results.is_empty() {
        return Ok(Value::Str(s));
    }
    let mut out = Builder::new();
    let mut at = 0;
    let mark = vm.mark();
    let functional = matches!(new, New::Function(_));
    let plain = match new {
        New::Text(t) => t.units().all(|u| u != 36),
        New::Function(_) => false,
    };
    for found in results {
        vm.turn()?;
        out.part(&text, at..found[0]);
        at = found[1];
        if let (New::Text(t), true) = (new, plain) {
            out.push(t);
            string::fits(vm, out.len() as f64)?;
            continue;
        }
        let mut values = vec![];
        for (i, place) in found.chunks(2).enumerate() {
            let v = match place[0] {
                usize::MAX => Value::Undefined,
                // `expand` takes the whole match from the text itself.
                _ if i == 0 && !functional => Value::Undefined,
                from => part(vm, s, from, place[1]),
            };
            vm.hold_value(v);
            values.push(v);
        }
        let m = Found {
            text: &text,
            whole: None,
            start: found[0],
            end: found[1],
            groups: &values[1..],
            names: vm.groups(&p, &values),
        };
        new.write(vm, s, &m, values[0], &mut out)?;
        vm.sweep_to(mark);
    }
    out.part(&text, at..text.len());
    string::fits(vm, out.len() as f64)?;
    Ok(vm.text(out.finish()))
}
fn split(vm: &mut Vm, c: &Call) -> Res {
    let (o, s) = subject(vm, c)?;
    let ctor = vm.species_ctor(o, P::RegExp)?;
    let flags = vm.flags_of(o)?;
    let unicode = is_unicode(&flags);
    let mut options = Builder::new();
    options.push(&flags);
    if !has(&flags, b'y') {
        options.text("y");
    }
    let options = vm.text(options.finish());
    let f = ctor.obj().unwrap_or(ObjId::NONE);
    let splitter = vm.construct(f, &[Value::Obj(o), options], f)?;
    vm.hold_value(Value::Obj(splitter));
    let limit = match c.arg(vm, 1) {
        Value::Undefined => u32::MAX,
        v => vm.to_int32(v)? as u32,
    };
    let out = Value::Obj(vm.new_array(vec![]));
    if limit == 0 {
        return Ok(out);
    }
    let text = vm.heap.str(s);
    let len = text.len();
    if len == 0 {
        if vm.regexp_exec(splitter, s)?.is_none() {
            vm.push_elem(out, Value::Str(s));
        }
        return Ok(out);
    }
    let key = Key::Str(names::lastIndex);
    let mark = vm.mark();
    let (mut from, mut at) = (0, 0);
    let mut count = 0;
    if vm.is_plain_regexp(splitter) {
        // Search from place to place at once, and not with one try for each.
        let p = vm.regexp_program(splitter)?;
        while at < len {
            vm.turn()?;
            let Some(found) = vm.run_regexp(&p, &text, at, false)? else {
                break;
            };
            let (start, end) = (found[0], found[1].min(len));
            if start >= len {
                break;
            }
            if end == from {
                at = advance(&text, start.max(at) as f64, unicode) as usize;
                continue;
            }
            for (i, place) in found.chunks(2).enumerate() {
                let v = match place[0] {
                    _ if i == 0 => part(vm, s, from, start),
                    usize::MAX => Value::Undefined,
                    a => part(vm, s, a, place[1]),
                };
                vm.push_elem(out, v);
                count += 1;
                if count == limit {
                    return Ok(out);
                }
            }
            vm.sweep_to(mark);
            from = end;
            at = from;
        }
        let last = part(vm, s, from, len);
        vm.push_elem(out, last);
        return Ok(out);
    }
    while at < len {
        vm.turn()?;
        vm.put(splitter, key, Value::from(at))?;
        let found = vm.regexp_exec(splitter, s)?;
        let end = match found {
            Some(_) => {
                let end = vm.get(splitter, key)?;
                vm.to_length(end)?.min(len as f64) as usize
            }
            None => from,
        };
        let Some(found) = found.filter(|_| end != from) else {
            at = advance(&text, at as f64, unicode) as usize;
            continue;
        };
        vm.hold_value(Value::Obj(found));
        let one = part(vm, s, from, at);
        vm.push_elem(out, one);
        count += 1;
        if count == limit {
            return Ok(out);
        }
        from = end;
        let groups = vm.length_of(found)?;
        let mut i = 1.0;
        while i < groups {
            let k = vm.key_from(i);
            let v = vm.get(found, k)?;
            vm.push_elem(out, v);
            count += 1;
            if count == limit {
                return Ok(out);
            }
            i += 1.0;
        }
        vm.sweep_to(mark);
        at = from;
    }
    let last = part(vm, s, from, len);
    vm.push_elem(out, last);
    Ok(out)
}
