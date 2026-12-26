//! `JSON` (section 25.5).
use super::*;
use crate::{
    code::ErrorKind,
    heap::Map,
    number,
    string::{Builder, JsStr},
};

pub fn install(vm: &mut Vm) {
    vm.namespace_object(
        "JSON",
        defs![
            def("isRawJSON", 1, is_raw),
            def("parse", 2, parse_text),
            def("rawJSON", 1, raw),
            def("stringify", 3, stringify),
        ],
    );
}
/// The most values inside values, which need the stack of the host.
const DEEPEST: usize = 5000;

/// What a value was in the text, for the function that looks at each: where a plain one
/// stands, or the parts.
enum Record {
    Plain(Value, usize, usize),
    Array(Value, Vec<Record>),
    Object(Value, Map<Key, Record>),
}
struct Parser<'a> {
    vm: &'a mut Vm,
    text: &'a JsStr,
    at: usize,
    depth: usize,
    /// Whether to keep records.
    records: bool,
}

pub fn parse(vm: &mut Vm, text: &JsStr) -> Res {
    parse_with(vm, text, false).map(|r| r.0)
}
fn parse_with(vm: &mut Vm, text: &JsStr, records: bool) -> Res<(Value, Record)> {
    let mut p = Parser {
        vm,
        text,
        at: 0,
        depth: 0,
        records,
    };
    let r = p.value()?;
    p.space();
    if p.at < text.len() {
        return p.unexpected();
    }
    Ok(r)
}
impl Parser<'_> {
    #[cold]
    fn unexpected<T>(&mut self) -> Res<T> {
        let before = self.text.slice(0..self.at);
        let line = before.units().filter(|u| *u == 10).count() + 1;
        let start = before.units().rposition_of(10);
        let column = self.at - start + 1;
        let what = match self.text.get(self.at) {
            Some(_) => {
                let (c, _) = self.text.code_point(self.at);
                format!("{:?}", char::from_u32(c).unwrap_or('\u{FFFD}'))
            }
            None => "the end".into(),
        };
        let text = format!("unexpected {what} in JSON at line {line}, column {column}");
        self.vm.throw(ErrorKind::Syntax, text)
    }
    fn space(&mut self) {
        while matches!(self.text.get(self.at), Some(32 | 9 | 10 | 13)) {
            self.at += 1;
        }
    }
    fn plain(&self, v: Value, start: usize) -> (Value, Record) {
        (v, Record::Plain(v, start, self.at))
    }
    fn value(&mut self) -> Res<(Value, Record)> {
        self.space();
        let start = self.at;
        match self.text.get(start) {
            Some(123) => self.object(),
            Some(91) => self.array(),
            Some(34) => {
                let s = self.string()?;
                let s = Value::Str(self.vm.heap.string(s));
                Ok(self.plain(s, start))
            }
            Some(45 | 48..=57) => {
                let n = self.number()?;
                Ok(self.plain(Value::Num(n), start))
            }
            Some(116) => self.word("true", Value::Bool(true)),
            Some(102) => self.word("false", Value::Bool(false)),
            Some(110) => self.word("null", Value::Null),
            _ => self.unexpected(),
        }
    }
    fn word(&mut self, word: &str, v: Value) -> Res<(Value, Record)> {
        let start = self.at;
        for b in word.bytes() {
            if self.text.get(self.at) != Some(b.into()) {
                return self.unexpected();
            }
            self.at += 1;
        }
        Ok(self.plain(v, start))
    }
    fn digits(&mut self) -> Res<()> {
        let start = self.at;
        while matches!(self.text.get(self.at), Some(48..=57)) {
            self.at += 1;
        }
        if self.at == start {
            return self.unexpected();
        }
        Ok(())
    }
    fn number(&mut self) -> Res<f64> {
        let start = self.at;
        if self.text.get(self.at) == Some(45) {
            self.at += 1;
        }
        if self.text.get(self.at) == Some(48) {
            self.at += 1;
        } else {
            self.digits()?;
        }
        let mut whole = true;
        if self.text.get(self.at) == Some(46) {
            whole = false;
            self.at += 1;
            self.digits()?;
        }
        if matches!(self.text.get(self.at), Some(69 | 101)) {
            whole = false;
            self.at += 1;
            if matches!(self.text.get(self.at), Some(43 | 45)) {
                self.at += 1;
            }
            self.digits()?;
        }
        if whole && self.at - start < 16 {
            let first = usize::from(self.text.at(start) == 45);
            let n = (start + first..self.at)
                .fold(0u64, |n, i| n * 10 + u64::from(self.text.at(i) - 48));
            let n = n as f64;
            return Ok(if first == 1 { -n } else { n });
        }
        let text = self.text.slice(start..self.at);
        Ok(number::parse_start(text.ascii().unwrap_or_default()))
    }
    fn string(&mut self) -> Res<JsStr> {
        self.at += 1;
        let start = self.at;
        // Most strings have nothing in them that needs a second look.
        loop {
            match self.text.get(self.at) {
                Some(34) => {
                    self.at += 1;
                    return Ok(self.text.slice(start..self.at - 1));
                }
                Some(92) => break,
                Some(u) if u >= 32 => self.at += 1,
                _ => return self.unexpected(),
            }
        }
        let mut out = Builder::new();
        out.part(self.text, start..self.at);
        loop {
            let from = self.at;
            while matches!(self.text.get(self.at), Some(u) if u >= 32 && u != 34 && u != 92) {
                self.at += 1;
            }
            out.part(self.text, from..self.at);
            match self.text.get(self.at) {
                Some(34) => {
                    self.at += 1;
                    return Ok(out.finish());
                }
                Some(92) => {}
                _ => return self.unexpected(),
            }
            self.at += 1;
            let u = match self.text.get(self.at) {
                Some(u @ (34 | 92 | 47)) => u,
                Some(98) => 8,
                Some(102) => 12,
                Some(110) => 10,
                Some(114) => 13,
                Some(116) => 9,
                Some(117) => {
                    let mut n = 0;
                    for _ in 0..4 {
                        self.at += 1;
                        let digit = self
                            .text
                            .get(self.at)
                            .and_then(|u| char::from_u32(u.into()));
                        match digit.and_then(|c| c.to_digit(16)) {
                            Some(d) => n = n << 4 | d as u16,
                            None => return self.unexpected(),
                        }
                    }
                    n
                }
                _ => return self.unexpected(),
            };
            out.unit(u);
            self.at += 1;
        }
    }
    fn enter(&mut self) -> Res<()> {
        self.at += 1;
        self.depth += 1;
        if self.depth > DEEPEST {
            return self.vm.range_error("too many values inside values");
        }
        self.vm.check_stack()?;
        self.vm.turn()?;
        self.space();
        Ok(())
    }
    /// Whether another part follows, or the end.
    fn more(&mut self, end: u16) -> Res<bool> {
        self.space();
        match self.text.get(self.at) {
            Some(44) => {
                self.at += 1;
                Ok(true)
            }
            Some(u) if u == end => {
                self.at += 1;
                self.depth -= 1;
                Ok(false)
            }
            _ => self.unexpected(),
        }
    }
    fn array(&mut self) -> Res<(Value, Record)> {
        let a = Value::Obj(self.vm.new_array(vec![]));
        let mark = self.vm.mark();
        let mut parts = vec![];
        self.enter()?;
        if self.text.get(self.at) == Some(93) {
            self.at += 1;
            self.depth -= 1;
            return Ok((a, Record::Array(a, parts)));
        }
        loop {
            let (v, record) = self.value()?;
            self.vm.turn()?;
            self.vm.push_more(a, v)?;
            self.vm.sweep_to(mark);
            if self.records {
                self.vm.heap.charge(size_of::<Record>());
                parts.push(record);
            }
            if !self.more(93)? {
                return Ok((a, Record::Array(a, parts)));
            }
        }
    }
    fn object(&mut self) -> Res<(Value, Record)> {
        let o = self.vm.new_object();
        let v = Value::Obj(o);
        let mark = self.vm.mark();
        let mut parts = Map::default();
        self.enter()?;
        if self.text.get(self.at) == Some(125) {
            self.at += 1;
            self.depth -= 1;
            return Ok((v, Record::Object(v, parts)));
        }
        loop {
            self.space();
            if self.text.get(self.at) != Some(34) {
                return self.unexpected();
            }
            let name = self.string()?;
            let key = match name.index() {
                Some(i) => Key::Idx(i),
                None => Key::Str(self.vm.heap.intern(name)),
            };
            self.space();
            if self.text.get(self.at) != Some(58) {
                return self.unexpected();
            }
            self.at += 1;
            let (part, record) = self.value()?;
            self.vm.turn()?;
            self.vm.create(o, key, part)?;
            self.vm.sweep_to(mark);
            if self.records {
                self.vm.heap.charge(2 * size_of::<(Key, Record)>());
                parts.insert(key, record);
            }
            if !self.more(125)? {
                return Ok((v, Record::Object(v, parts)));
            }
        }
    }
}
trait LastPlace {
    /// The place after the last of these units, or the start.
    fn rposition_of(self, unit: u16) -> usize;
}
impl<I: Iterator<Item = u16>> LastPlace for I {
    fn rposition_of(self, unit: u16) -> usize {
        self.enumerate()
            .filter(|(_, u)| *u == unit)
            .last()
            .map_or(0, |(i, _)| i + 1)
    }
}

fn parse_text(vm: &mut Vm, c: &Call) -> Res {
    let text = vm.to_str(c.arg(vm, 0))?;
    let f = c.arg(vm, 1);
    if !vm.is_callable(f) {
        return parse(vm, &text);
    }
    // The records name values that the program can drop, so an array keeps them.
    let (v, record) = parse_with(vm, &text, true)?;
    let all = Value::Obj(vm.new_array(vec![]));
    keep(vm, all, &record);
    let root = vm.new_object();
    vm.create(root, Key::Str(names::empty), v)?;
    revive(vm, root, Key::Str(names::empty), f, Some(&record), &text)
}
fn keep(vm: &mut Vm, all: Value, record: &Record) {
    match record {
        Record::Plain(v, ..) => vm.push_elem(all, *v),
        Record::Array(v, parts) => {
            vm.push_elem(all, *v);
            parts.iter().for_each(|p| keep(vm, all, p));
        }
        Record::Object(v, parts) => {
            vm.push_elem(all, *v);
            parts.values().for_each(|p| keep(vm, all, p));
        }
    }
}
fn deeper(vm: &mut Vm) -> Res<()> {
    vm.check_stack()?;
    vm.depth += 1;
    Ok(())
}
fn revive(
    vm: &mut Vm,
    holder: ObjId,
    key: Key,
    f: Value,
    record: Option<&Record>,
    text: &JsStr,
) -> Res {
    deeper(vm)?;
    let r = revive_inside(vm, holder, key, f, record, text);
    vm.depth -= 1;
    r
}
fn revive_inside(
    vm: &mut Vm,
    holder: ObjId,
    key: Key,
    f: Value,
    record: Option<&Record>,
    text: &JsStr,
) -> Res {
    vm.turn()?;
    let v = vm.get(holder, key)?;
    vm.hold_value(v);
    let record = record.filter(|r| {
        let (Record::Plain(old, ..) | Record::Array(old, _) | Record::Object(old, _)) = r;
        vm.same(*old, v, true)
    });
    let context = vm.new_object();
    if let Some(Record::Plain(_, start, end)) = record {
        let source = vm.text(text.slice(*start..*end));
        vm.create(context, Key::Str(names::source), source)?;
    }
    if let Value::Obj(o) = v {
        let mark = vm.mark();
        let one = |vm: &mut Vm, key: Key, record: Option<&Record>| -> Res<()> {
            let new = revive(vm, o, key, f, record, text)?;
            if new.is_undefined() {
                vm.delete(o, key)?;
            } else {
                vm.define_plain(o, key, new, WEC)?;
            }
            vm.sweep_to(mark);
            Ok(())
        };
        if vm.is_array(v)? {
            let len = vm.length_of(o)?;
            let parts = match record {
                Some(Record::Array(_, parts)) => parts.as_slice(),
                _ => &[],
            };
            let mut i = 0.0;
            while i < len {
                let key = vm.key_from(i);
                one(vm, key, parts.get(i as usize))?;
                i += 1.0;
            }
        } else {
            let parts = match record {
                Some(Record::Object(_, parts)) => Some(parts),
                _ => None,
            };
            for key in vm.visible_keys(o)? {
                one(vm, key, parts.and_then(|p| p.get(&key)))?;
            }
        }
    }
    let name = vm.key_value(key);
    vm.call(f, Value::Obj(holder), &[name, v, Value::Obj(context)])
}

fn is_raw(vm: &mut Vm, c: &Call) -> Res {
    let kind = c.arg(vm, 0).obj().map(|o| &vm.heap.o(o).kind);
    Ok(Value::Bool(matches!(kind, Some(Kind::RawJson))))
}
fn raw(vm: &mut Vm, c: &Call) -> Res {
    let s = vm.to_string(c.arg(vm, 0))?;
    vm.hold_value(Value::Str(s));
    let text = vm.heap.str(s);
    let fits = |u: Option<u16>| matches!(u, Some(34 | 45 | 48..=57 | 97..=122));
    if !fits(text.get(0)) || !fits(text.len().checked_sub(1).map(|i| text.at(i))) {
        return vm.throw(
            ErrorKind::Syntax,
            "raw JSON is one plain value and nothing more",
        );
    }
    parse(vm, &text)?;
    let o = vm.alloc_with(ObjId::NONE, Kind::RawJson);
    vm.create(o, Key::Str(names::rawJSON), Value::Str(s))?;
    vm.set_integrity(o, true)?;
    Ok(Value::Obj(o))
}

/// A text that is being written.
struct Writer {
    out: Builder,
    replacer: Value,
    keys: Option<Vec<Key>>,
    gap: JsStr,
    indent: usize,
    stack: Vec<ObjId>,
}
pub fn quote(out: &mut Builder, s: &JsStr) {
    out.unit(34);
    let mut from = 0;
    let mut i = 0;
    while i < s.len() {
        let u = s.at(i);
        let short = match u {
            8 => "\\b",
            9 => "\\t",
            10 => "\\n",
            12 => "\\f",
            13 => "\\r",
            34 => "\\\"",
            92 => "\\\\",
            0..32 => "",
            0xD800..0xE000 => {
                let (_, n) = s.code_point(i);
                if n == 2 {
                    i += 2;
                    continue;
                }
                ""
            }
            _ => {
                i += 1;
                continue;
            }
        };
        out.part(s, from..i);
        if short.is_empty() {
            out.text(&format!("\\u{u:04x}"));
        } else {
            out.text(short);
        }
        i += 1;
        from = i;
    }
    out.part(s, from..s.len());
    out.unit(34);
}
impl Writer {
    fn line(&mut self) {
        if !self.gap.is_empty() {
            self.out.unit(10);
            for _ in 0..self.indent {
                self.out.push(&self.gap);
            }
        }
    }
    /// Write a property. The result says whether there was anything to write. `before` is
    /// written in front of it.
    fn property(&mut self, vm: &mut Vm, o: ObjId, key: Key, before: Before) -> Res<bool> {
        vm.turn()?;
        let mark = vm.mark();
        let mut v = vm.get(o, key)?;
        if matches!(v, Value::Obj(_) | Value::Big(_)) {
            vm.hold_value(v);
            let f = vm.get_of(v, Key::Str(names::toJSON))?;
            if vm.is_callable(f) {
                let name = vm.key_value(key);
                v = vm.call(f, v, &[name])?;
            }
        }
        if !self.replacer.is_undefined() {
            let name = vm.key_value(key);
            v = vm.call(self.replacer, Value::Obj(o), &[name, v])?;
        }
        if let Value::Obj(inner) = v {
            vm.hold_value(v);
            v = match vm.heap.o(inner).kind {
                Kind::Number(_) => Value::Num(vm.to_number(v)?),
                Kind::String(_) => Value::Str(vm.to_string(v)?),
                Kind::Boolean(b) => Value::Bool(b),
                Kind::BigInt(n) => Value::Big(n),
                _ => v,
            };
        }
        let skipped = match v {
            Value::Undefined | Value::Sym(_) | Value::Empty => true,
            Value::Obj(_) => vm.is_callable(v),
            _ => false,
        };
        if skipped && !matches!(before, Before::Element(_)) {
            vm.sweep_to(mark);
            return Ok(false);
        }
        match before {
            Before::Nothing => {}
            Before::Element(first) | Before::Name(first) => {
                if !first {
                    self.out.unit(44);
                }
                self.line();
                if let Before::Name(_) = before {
                    match key {
                        Key::Idx(i) => self.out.text(&format!("\"{i}\"")),
                        Key::Str(s) => quote(&mut self.out, &vm.heap.str(s)),
                        Key::Sym(_) => {}
                    }
                    self.out.unit(58);
                    if !self.gap.is_empty() {
                        self.out.unit(32);
                    }
                }
            }
        }
        match v {
            _ if skipped => self.out.text("null"),
            Value::Null => self.out.text("null"),
            Value::Bool(b) => self.out.text(if b { "true" } else { "false" }),
            Value::Num(n) if n.is_finite() => self.out.text(&number::to_text(n)),
            Value::Num(_) => self.out.text("null"),
            Value::Str(s) => quote(&mut self.out, &vm.heap.str(s)),
            Value::Big(_) => return vm.type_error("a BigInt has no form in JSON"),
            Value::Obj(inner) => self.object(vm, inner)?,
            _ => {}
        }
        if self.out.len() > crate::string::MAX_LENGTH {
            return vm.range_error("the string is too long");
        }
        vm.sweep_to(mark);
        Ok(true)
    }
    fn object(&mut self, vm: &mut Vm, o: ObjId) -> Res<()> {
        if let Kind::RawJson = vm.heap.o(o).kind {
            let text = vm.get(o, Key::Str(names::rawJSON))?;
            let text = vm.to_str(text)?;
            self.out.push(&text);
            return Ok(());
        }
        if self.stack.contains(&o) {
            return vm.type_error("an object that contains itself has no form in JSON");
        }
        if self.stack.len() > DEEPEST {
            return vm.range_error("too many values inside values");
        }
        vm.check_stack()?;
        self.stack.push(o);
        self.indent += 1;
        let list = vm.is_array(Value::Obj(o))?;
        let mut first = true;
        if list {
            self.out.unit(91);
            let len = vm.length_of(o)?;
            let mut i = 0.0;
            while i < len {
                let key = vm.key_from(i);
                self.property(vm, o, key, Before::Element(first))?;
                first = false;
                i += 1.0;
            }
        } else {
            self.out.unit(123);
            let keys = match &self.keys {
                Some(keys) => keys.clone(),
                None => vm.visible_keys(o)?,
            };
            for key in keys {
                if self.property(vm, o, key, Before::Name(first))? {
                    first = false;
                }
            }
        }
        self.stack.pop();
        self.indent -= 1;
        if !first {
            self.line();
        }
        self.out.unit(if list { 93 } else { 125 });
        Ok(())
    }
}
/// What comes before a value: nothing, a comma, or a comma and its name.
#[derive(Clone, Copy)]
enum Before {
    Nothing,
    Element(bool),
    Name(bool),
}
fn stringify(vm: &mut Vm, c: &Call) -> Res {
    let mut w = Writer {
        out: Builder::new(),
        replacer: Value::Undefined,
        keys: None,
        gap: JsStr::empty(),
        indent: 0,
        stack: vec![],
    };
    let replacer = c.arg(vm, 1);
    if vm.is_callable(replacer) {
        w.replacer = replacer;
    } else if let (Value::Obj(list), true) = (replacer, vm.is_array(replacer)?) {
        let mut keys = vec![];
        let len = vm.length_of(list)?;
        let mut i = 0.0;
        while i < len {
            vm.turn()?;
            let v = vm.item(list, i)?;
            let kind = v.obj().map(|o| &vm.heap.o(o).kind);
            let fits = matches!(v, Value::Str(_) | Value::Num(_))
                || matches!(kind, Some(Kind::String(_) | Kind::Number(_)));
            if fits {
                let s = vm.to_string(v)?;
                let key = vm.heap.key_of(s);
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            i += 1.0;
        }
        w.keys = Some(keys);
    }
    let mut space = c.arg(vm, 2);
    if let Value::Obj(o) = space {
        match vm.heap.o(o).kind {
            Kind::Number(_) => space = Value::Num(vm.to_number(space)?),
            Kind::String(_) => space = Value::Str(vm.to_string(space)?),
            _ => {}
        }
    }
    match space {
        Value::Num(n) => w.gap = " ".repeat(n.clamp(0.0, 10.0) as usize).into(),
        Value::Str(s) => {
            let s = vm.heap.str(s);
            w.gap = s.slice(0..s.len().min(10));
        }
        _ => {}
    }
    let root = vm.new_object();
    vm.create(root, Key::Str(names::empty), c.arg(vm, 0))?;
    if !w.property(vm, root, Key::Str(names::empty), Before::Nothing)? {
        return Ok(Value::Undefined);
    }
    Ok(vm.text(w.out.finish()))
}
