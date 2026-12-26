//! `Array` (section 23.1): what looks at an array, and what changes it in place.
use super::array_more as more;
use super::*;
use crate::{convert::MOST_SAFE, string::Builder};
use std::ops::ControlFlow;

pub fn install(vm: &mut Vm) {
    vm.global_class(
        P::Array,
        ctor!("Array", 1, new_array),
        defs![
            def("from", 1, more::from),
            def("fromAsync", 1, more::from_async),
            def("isArray", 1, is_array),
            def("of", 0, more::of),
            SPECIES,
        ],
        defs![
            def("at", 1, at),
            def("concat", 1, more::concat),
            def("copyWithin", 2, copy_within),
            def("entries", 0, entries),
            def("every", 1, every),
            def("fill", 1, fill),
            def("filter", 1, filter),
            def("find", 1, find),
            def("findIndex", 1, find_index),
            def("findLast", 1, find_last),
            def("findLastIndex", 1, find_last_index),
            def("flat", 0, more::flat),
            def("flatMap", 1, more::flat_map),
            def("forEach", 1, for_each),
            def("includes", 1, includes),
            def("indexOf", 1, index_of),
            def("join", 1, join),
            def("keys", 0, keys),
            def("lastIndexOf", 1, last_index_of),
            def("map", 1, map),
            def("pop", 0, pop),
            def("push", 1, push),
            def("reduce", 1, reduce),
            def("reduceRight", 1, reduce_right),
            def("reverse", 0, reverse),
            def("shift", 0, shift),
            def("slice", 2, more::slice),
            def("some", 1, some),
            def("sort", 1, more::sort),
            def("splice", 2, more::splice),
            def("toLocaleString", 0, to_locale_string),
            def("toReversed", 0, more::to_reversed),
            def("toSorted", 1, more::to_sorted),
            def("toSpliced", 2, more::to_spliced),
            def("toString", 0, to_string),
            def("unshift", 1, unshift),
            def("values", 0, values),
            def("with", 2, more::with),
        ],
    );
    let proto = vm.proto(P::Array);
    let values = vm.key("values");
    if let Some((values, _)) = vm.own_raw(proto, values) {
        vm.constant(proto, "@@iterator", values, WC);
        let realm = vm.realm as usize;
        vm.realms[realm].array_values = values.obj().unwrap_or(ObjId::NONE);
    }
    let hidden = vm.alloc_with(ObjId::NONE, Kind::Ordinary);
    let names = [
        "at",
        "copyWithin",
        "entries",
        "fill",
        "find",
        "findIndex",
        "findLast",
        "findLastIndex",
        "flat",
        "flatMap",
        "includes",
        "keys",
        "toReversed",
        "toSorted",
        "toSpliced",
        "values",
    ];
    for name in names {
        vm.constant(hidden, name, Value::Bool(true), WEC);
    }
    vm.constant(proto, "@@unscopables", Value::Obj(hidden), C);
}

// Elements by number, up to the largest whole number there is.

impl Vm {
    pub(crate) fn is_array(&mut self, v: Value) -> Res<bool> {
        let mut v = v;
        loop {
            match v.obj().map(|o| &self.heap.o(o).kind) {
                Some(Kind::Array { .. }) => return Ok(true),
                Some(Kind::Proxy(p)) => {
                    v = p.target;
                    if !v.is_object() {
                        return self.type_error("the proxy was revoked");
                    }
                }
                _ => return Ok(false),
            }
        }
    }
    #[inline]
    pub(crate) fn item(&mut self, o: ObjId, i: f64) -> Res {
        if let Some(v) = self.heap.o(o).elems.get(i as usize) {
            if !v.is_empty() {
                return Ok(*v);
            }
        }
        let key = self.key_from(i);
        self.get(o, key)
    }
    /// The element, or None for a hole.
    #[inline]
    pub(crate) fn element(&mut self, o: ObjId, i: f64) -> Res<Option<Value>> {
        if let Some(v) = self.heap.o(o).elems.get(i as usize) {
            if !v.is_empty() {
                return Ok(Some(*v));
            }
        }
        let key = self.key_from(i);
        if !self.has(o, key)? {
            return Ok(None);
        }
        self.get(o, key).map(Some)
    }
    pub(crate) fn put_item(&mut self, o: ObjId, i: f64, v: Value) -> Res<()> {
        let key = self.key_from(i);
        self.put(o, key, v)
    }
    pub(crate) fn create_item(&mut self, o: ObjId, i: f64, v: Value) -> Res<()> {
        let key = self.key_from(i);
        self.create(o, key, v)
    }
    pub(crate) fn delete_item(&mut self, o: ObjId, i: f64) -> Res<()> {
        let key = self.key_from(i);
        if self.delete(o, key)? {
            return Ok(());
        }
        let name = self.key_text(key);
        self.type_error(format_args!("property {name} cannot be deleted"))
    }
    pub(crate) fn put_length(&mut self, o: ObjId, len: f64) -> Res<()> {
        self.put(o, Key::Str(names::length), Value::Num(len))
    }
    /// An array of this length, all of it holes.
    pub(crate) fn array_of_length(&mut self, len: f64) -> Res<ObjId> {
        if len > f64::from(u32::MAX) {
            return self.range_error("an array cannot be this long");
        }
        let o = self.new_array(vec![]);
        self.set_length(o, len as u32);
        Ok(o)
    }
    /// The array that a method puts its result into, which a class can choose.
    pub(crate) fn species(&mut self, o: ObjId, len: f64) -> Res<ObjId> {
        if !self.is_array(Value::Obj(o))? {
            return self.array_of_length(len);
        }
        let mut c = self.get(o, Key::Str(names::constructor))?;
        if let Some(f) = c.obj().filter(|_| self.is_constructor(c)) {
            let realm = self.function_realm(f)?;
            if realm != self.realm && self.realms[realm as usize].ctors[P::Array as usize] == f {
                c = Value::Undefined;
            }
        }
        if let Value::Obj(f) = c {
            c = self.get(f, Key::Sym(self.sym(sym::species)))?;
            if matches!(c, Value::Null) {
                c = Value::Undefined;
            }
        }
        match c {
            Value::Undefined => self.array_of_length(len),
            Value::Obj(f) if f == self.ctor(P::Array) => self.array_of_length(len),
            Value::Obj(f) if self.is_constructor(c) => self.construct(f, &[Value::Num(len)], f),
            _ => self.type_error("the species of the array is no constructor"),
        }
    }
    /// Whether the elements are one row that can be changed as it is.
    pub(crate) fn is_open_array(&self, o: ObjId) -> bool {
        const SHUT: u8 = FROZEN_SHUT | ELEMS_FROZEN | ELEMS_SEALED | IS_PROTO;
        let object = self.heap.o(o);
        matches!(object.kind, Kind::Array { fixed: false, .. })
            && object.flags & SHUT == 0
            && self.is_simple_array(o)
    }
    /// Whether an array can get another length, and new elements.
    pub(crate) fn can_fit(&self, o: ObjId) -> bool {
        let object = self.heap.o(o);
        matches!(object.kind, Kind::Array { fixed: false, .. }) && object.flags & FROZEN_SHUT == 0
    }
    /// Note that the row of elements changed its length.
    pub(crate) fn fit_length(&mut self, o: ObjId) {
        let object = self.heap.m(o);
        if let Kind::Array { len, .. } = &mut object.kind {
            *len = object.elems.len() as u32;
        }
    }
    pub(crate) fn append(&mut self, o: ObjId, values: &[Value]) {
        self.heap.m(o).elems.extend_from_slice(values);
        self.fit_length(o);
        self.heap.charge(values.len() * 16);
    }
}

/// Whether the function that runs is that of the typed arrays, which looks at its object in
/// another way.
fn is_typed(vm: &Vm, c: &Call) -> bool {
    matches!(vm.heap.o(c.func).kind, Kind::Native(def) if def.typed)
}
/// The object that a method was called on, and its length.
pub fn this_list(vm: &mut Vm, c: &Call) -> Res<(ObjId, f64)> {
    if is_typed(vm, c) {
        let (o, _, len) = vm.valid_typed(c.this)?;
        return Ok((o, len as f64));
    }
    let o = vm.to_object(c.this)?;
    vm.hold_value(Value::Obj(o));
    let len = vm.length_of(o)?;
    Ok((o, len))
}
/// The same, with the function in the first argument.
fn with_function(vm: &mut Vm, c: &Call) -> Res<(ObjId, f64, Value)> {
    let (o, len) = this_list(vm, c)?;
    let f = c.arg(vm, 0);
    if !vm.is_callable(f) {
        return vm.type_error("the argument is no function");
    }
    Ok((o, len, f))
}

type Turn = ControlFlow<()>;
const GO: Res<Turn> = Ok(ControlFlow::Continue(()));
const STOP: Res<Turn> = Ok(ControlFlow::Break(()));

/// Call a function with each element, from either end. `holes` says whether one that is not
/// there counts as undefined.
#[allow(clippy::too_many_arguments)]
#[inline]
fn walk(
    vm: &mut Vm,
    c: &Call,
    o: ObjId,
    len: f64,
    f: Value,
    (backward, holes): (bool, bool),
    mut act: impl FnMut(&mut Vm, f64, Value, Value) -> Res<Turn>,
) -> Res<()> {
    let holes = holes || is_typed(vm, c);
    let this = c.arg(vm, 1);
    let mark = vm.mark();
    let mut n = 0.0;
    while n < len {
        let i = if backward { len - 1.0 - n } else { n };
        n += 1.0;
        vm.turn()?;
        let v = if holes {
            vm.item(o, i)?
        } else {
            match vm.element(o, i)? {
                Some(v) => v,
                None => continue,
            }
        };
        vm.hold_value(v);
        let r = vm.call(f, this, &[v, Value::Num(i), Value::Obj(o)])?;
        if act(vm, i, v, r)?.is_break() {
            break;
        }
        vm.sweep_to(mark);
    }
    Ok(())
}
const FORWARD: (bool, bool) = (false, false);

fn new_array(vm: &mut Vm, c: &Call) -> Res {
    let proto = vm.proto_for(c, P::Array)?;
    let mut values = vec![];
    let mut length = None;
    match c.arg(vm, 0) {
        Value::Num(n) if c.argc == 1 => {
            if f64::from(n as u32) != n {
                return vm.range_error("the length of an array is a whole number below 2^32");
            }
            length = Some(n as u32);
        }
        _ => values = c.args(vm),
    }
    let o = vm.new_array(values);
    if proto != vm.proto(P::Array) {
        vm.heap.set_proto(o, proto);
    }
    if let Some(n) = length {
        vm.set_length(o, n);
    }
    Ok(Value::Obj(o))
}
fn is_array(vm: &mut Vm, c: &Call) -> Res {
    vm.is_array(c.arg(vm, 0)).map(Value::Bool)
}
pub fn at(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    let n = vm.to_integer(c.arg(vm, 0))?;
    let i = if n < 0.0 { len + n } else { n };
    if i < 0.0 || i >= len {
        return Ok(Value::Undefined);
    }
    vm.item(o, i)
}
fn copy_within(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    let to = vm.relative(c.arg(vm, 0), len, 0.0)?;
    let from = vm.relative(c.arg(vm, 1), len, 0.0)?;
    let end = vm.relative(c.arg(vm, 2), len, len)?;
    let count = (end - from).min(len - to);
    let backward = from < to && to < from + count;
    let mut n = 0.0;
    while n < count {
        vm.turn()?;
        let i = if backward { count - 1.0 - n } else { n };
        match vm.element(o, from + i)? {
            Some(v) => vm.put_item(o, to + i, v)?,
            None => vm.delete_item(o, to + i)?,
        }
        n += 1.0;
    }
    Ok(Value::Obj(o))
}
fn iterator(vm: &mut Vm, c: &Call, what: What) -> Res {
    let o = if is_typed(vm, c) {
        vm.valid_typed(c.this)?.0
    } else {
        vm.to_object(c.this)?
    };
    Ok(vm.array_iterator(Value::Obj(o), what))
}
pub fn entries(vm: &mut Vm, c: &Call) -> Res {
    iterator(vm, c, What::Entries)
}
pub fn keys(vm: &mut Vm, c: &Call) -> Res {
    iterator(vm, c, What::Keys)
}
pub fn values(vm: &mut Vm, c: &Call) -> Res {
    iterator(vm, c, What::Values)
}
pub fn every(vm: &mut Vm, c: &Call) -> Res {
    let (o, len, f) = with_function(vm, c)?;
    let mut all = true;
    walk(vm, c, o, len, f, FORWARD, |vm, _, _, r| {
        all = vm.truthy(r);
        if all {
            GO
        } else {
            STOP
        }
    })?;
    Ok(Value::Bool(all))
}
pub fn some(vm: &mut Vm, c: &Call) -> Res {
    let (o, len, f) = with_function(vm, c)?;
    let mut any = false;
    walk(vm, c, o, len, f, FORWARD, |vm, _, _, r| {
        any = vm.truthy(r);
        if any {
            STOP
        } else {
            GO
        }
    })?;
    Ok(Value::Bool(any))
}
pub fn for_each(vm: &mut Vm, c: &Call) -> Res {
    let (o, len, f) = with_function(vm, c)?;
    walk(vm, c, o, len, f, FORWARD, |vm, _, _, r| {
        vm.drop_value(r)?;
        GO
    })?;
    Ok(Value::Undefined)
}
fn map(vm: &mut Vm, c: &Call) -> Res {
    let (o, len, f) = with_function(vm, c)?;
    let to = vm.species(o, len)?;
    vm.hold_value(Value::Obj(to));
    walk(vm, c, o, len, f, FORWARD, |vm, i, _, r| {
        vm.create_item(to, i, r)?;
        GO
    })?;
    Ok(Value::Obj(to))
}
fn filter(vm: &mut Vm, c: &Call) -> Res {
    let (o, len, f) = with_function(vm, c)?;
    let to = vm.species(o, 0.0)?;
    vm.hold_value(Value::Obj(to));
    let mut n = 0.0;
    walk(vm, c, o, len, f, FORWARD, |vm, _, v, r| {
        if vm.truthy(r) {
            vm.create_item(to, n, v)?;
            n += 1.0;
        }
        GO
    })?;
    Ok(Value::Obj(to))
}
/// The first element that the function takes, with its place.
fn search(vm: &mut Vm, c: &Call, backward: bool) -> Res<Option<(f64, Value)>> {
    let (o, len, f) = with_function(vm, c)?;
    let mut found = None;
    walk(vm, c, o, len, f, (backward, true), |vm, i, v, r| {
        if vm.truthy(r) {
            found = Some((i, v));
            return STOP;
        }
        GO
    })?;
    Ok(found)
}
pub fn find(vm: &mut Vm, c: &Call) -> Res {
    Ok(search(vm, c, false)?.map_or(Value::Undefined, |f| f.1))
}
pub fn find_last(vm: &mut Vm, c: &Call) -> Res {
    Ok(search(vm, c, true)?.map_or(Value::Undefined, |f| f.1))
}
pub fn find_index(vm: &mut Vm, c: &Call) -> Res {
    Ok(Value::Num(search(vm, c, false)?.map_or(-1.0, |f| f.0)))
}
pub fn find_last_index(vm: &mut Vm, c: &Call) -> Res {
    Ok(Value::Num(search(vm, c, true)?.map_or(-1.0, |f| f.0)))
}
fn fold(vm: &mut Vm, c: &Call, backward: bool) -> Res {
    let (o, len, f) = with_function(vm, c)?;
    let mut n = 0.0;
    let mut now = (c.argc > 1).then(|| c.arg(vm, 1));
    let holes = is_typed(vm, c);
    let mark = vm.mark();
    while n < len {
        let i = if backward { len - 1.0 - n } else { n };
        n += 1.0;
        vm.turn()?;
        let v = match vm.element(o, i)? {
            Some(v) => v,
            None if holes => Value::Undefined,
            None => continue,
        };
        now = Some(match now {
            None => v,
            Some(now) => vm.call(f, Value::Undefined, &[now, v, Value::Num(i), Value::Obj(o)])?,
        });
        vm.sweep_to(mark);
        vm.hold_value(now.unwrap_or(Value::Undefined));
    }
    match now {
        Some(v) => Ok(v),
        None => vm.type_error("an empty array has no first value to reduce"),
    }
}
pub fn reduce(vm: &mut Vm, c: &Call) -> Res {
    fold(vm, c, false)
}
pub fn reduce_right(vm: &mut Vm, c: &Call) -> Res {
    fold(vm, c, true)
}
fn fill(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    let v = c.arg(vm, 0);
    let mut i = vm.relative(c.arg(vm, 1), len, 0.0)?;
    let end = vm.relative(c.arg(vm, 2), len, len)?;
    while i < end {
        vm.turn()?;
        vm.put_item(o, i, v)?;
        i += 1.0;
    }
    Ok(Value::Obj(o))
}
pub fn includes(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    if len == 0.0 {
        return Ok(Value::Bool(false));
    }
    let wanted = c.arg(vm, 0);
    let mut i = vm.relative(c.arg(vm, 1), len, 0.0)?;
    let mark = vm.mark();
    while i < len {
        vm.turn()?;
        let v = vm.item(o, i)?;
        if vm.same(v, wanted, false) {
            return Ok(Value::Bool(true));
        }
        vm.sweep_to(mark);
        i += 1.0;
    }
    Ok(Value::Bool(false))
}
pub fn index_of(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    if len == 0.0 {
        return Ok(Value::Num(-1.0));
    }
    let wanted = c.arg(vm, 0);
    let mut i = vm.relative(c.arg(vm, 1), len, 0.0)?;
    let mark = vm.mark();
    while i < len {
        vm.turn()?;
        if let Some(v) = vm.element(o, i)? {
            if vm.strict_equal(v, wanted) {
                return Ok(Value::Num(i));
            }
        }
        vm.sweep_to(mark);
        i += 1.0;
    }
    Ok(Value::Num(-1.0))
}
pub fn last_index_of(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    if len == 0.0 {
        return Ok(Value::Num(-1.0));
    }
    let wanted = c.arg(vm, 0);
    let mut i = len - 1.0;
    if c.argc > 1 {
        let n = vm.to_integer(c.arg(vm, 1))?;
        i = if n < 0.0 { len + n } else { n.min(len - 1.0) };
    }
    let mark = vm.mark();
    while i >= 0.0 {
        vm.turn()?;
        if let Some(v) = vm.element(o, i)? {
            if vm.strict_equal(v, wanted) {
                return Ok(Value::Num(i));
            }
        }
        vm.sweep_to(mark);
        i -= 1.0;
    }
    Ok(Value::Num(-1.0))
}
/// Join the elements, each as `part` writes it. One that is null or undefined is empty.
pub fn join_with(
    vm: &mut Vm,
    o: ObjId,
    len: f64,
    separator: &crate::string::JsStr,
    part: fn(&mut Vm, Value) -> Res<StrId>,
) -> Res {
    if len * separator.len() as f64 > crate::string::MAX_LENGTH as f64 {
        return vm.range_error("the string is too long");
    }
    let mut out = Builder::new();
    let mark = vm.mark();
    let mut i = 0.0;
    while i < len {
        vm.turn()?;
        if i > 0.0 {
            out.push(separator);
        }
        let v = vm.item(o, i)?;
        if !v.is_nullish() {
            let s = part(vm, v)?;
            out.push(&vm.heap.str(s));
        }
        if out.len() > crate::string::MAX_LENGTH {
            return vm.range_error("the string is too long");
        }
        vm.sweep_to(mark);
        i += 1.0;
    }
    Ok(vm.text(out.finish()))
}
pub fn join(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    let separator = match c.arg(vm, 0) {
        Value::Undefined => ",".into(),
        v => vm.to_str(v)?,
    };
    join_with(vm, o, len, &separator, Vm::to_string)
}
fn to_string(vm: &mut Vm, c: &Call) -> Res {
    let o = vm.to_object(c.this)?;
    vm.hold_value(Value::Obj(o));
    let f = vm.get(o, Key::Str(names::join))?;
    if vm.is_callable(f) {
        return vm.call(f, Value::Obj(o), &[]);
    }
    object::to_string(
        vm,
        &Call {
            this: Value::Obj(o),
            ..*c
        },
    )
}
/// What `toLocaleString` of a value says.
pub fn local_text(vm: &mut Vm, v: Value) -> Res<StrId> {
    let key = vm.key("toLocaleString");
    let f = vm.get_of(v, key)?;
    let r = vm.call(f, v, &[])?;
    vm.to_string(r)
}
pub fn to_locale_string(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    join_with(vm, o, len, &",".into(), local_text)
}

// Changes at the ends.

fn push(vm: &mut Vm, c: &Call) -> Res {
    if let Value::Obj(o) = c.this {
        let object = vm.heap.o(o);
        if object.elems.len() + c.argc < u32::MAX as usize && vm.is_open_array(o) {
            for i in 0..c.argc {
                vm.push_elem(c.this, c.arg(vm, i));
            }
            return Ok(Value::from(vm.heap.o(o).elems.len()));
        }
    }
    let (o, len) = this_list(vm, c)?;
    if len + c.argc as f64 > MOST_SAFE {
        return vm.type_error("the list cannot be this long");
    }
    let mut n = len;
    for i in 0..c.argc {
        vm.put_item(o, n, c.arg(vm, i))?;
        n += 1.0;
    }
    vm.put_length(o, n)?;
    Ok(Value::Num(n))
}
fn pop(vm: &mut Vm, c: &Call) -> Res {
    if let Value::Obj(o) = c.this {
        if vm.is_open_array(o) {
            let v = vm.heap.m(o).elems.pop();
            vm.fit_length(o);
            let v = v.filter(|v| !v.is_empty());
            return Ok(v.unwrap_or(Value::Undefined));
        }
    }
    let (o, len) = this_list(vm, c)?;
    if len == 0.0 {
        vm.put_length(o, 0.0)?;
        return Ok(Value::Undefined);
    }
    let v = vm.item(o, len - 1.0)?;
    vm.delete_item(o, len - 1.0)?;
    vm.put_length(o, len - 1.0)?;
    Ok(v)
}
fn shift(vm: &mut Vm, c: &Call) -> Res {
    if let Value::Obj(o) = c.this {
        if vm.is_open_array(o) {
            if vm.heap.o(o).elems.is_empty() {
                return Ok(Value::Undefined);
            }
            let v = vm.heap.m(o).elems.remove(0);
            vm.fit_length(o);
            return Ok(if v.is_empty() { Value::Undefined } else { v });
        }
    }
    let (o, len) = this_list(vm, c)?;
    if len == 0.0 {
        vm.put_length(o, 0.0)?;
        return Ok(Value::Undefined);
    }
    let v = vm.item(o, 0.0)?;
    vm.hold_value(v);
    vm.move_items(o, 1.0, 0.0, len - 1.0)?;
    vm.delete_item(o, len - 1.0)?;
    vm.put_length(o, len - 1.0)?;
    Ok(v)
}
fn unshift(vm: &mut Vm, c: &Call) -> Res {
    if let Value::Obj(o) = c.this {
        if vm.heap.o(o).elems.len() + c.argc < u32::MAX as usize && vm.is_open_array(o) {
            let args = c.args(vm);
            vm.heap.m(o).elems.splice(0..0, args);
            vm.fit_length(o);
            vm.heap.charge(c.argc * 16);
            return Ok(Value::from(vm.heap.o(o).elems.len()));
        }
    }
    let (o, len) = this_list(vm, c)?;
    let count = c.argc as f64;
    if count > 0.0 {
        if len + count > MOST_SAFE {
            return vm.type_error("the list cannot be this long");
        }
        vm.move_items(o, 0.0, count, len)?;
        for i in 0..c.argc {
            vm.put_item(o, i as f64, c.arg(vm, i))?;
        }
    }
    vm.put_length(o, len + count)?;
    Ok(Value::Num(len + count))
}
impl Vm {
    /// Move elements of anything to another place, where holes stay holes.
    pub(crate) fn move_items(&mut self, o: ObjId, from: f64, to: f64, count: f64) -> Res<()> {
        let mark = self.mark();
        let mut n = 0.0;
        while n < count {
            self.turn()?;
            let i = if to > from { count - 1.0 - n } else { n };
            match self.element(o, from + i)? {
                Some(v) => self.put_item(o, to + i, v)?,
                None => self.delete_item(o, to + i)?,
            }
            self.sweep_to(mark);
            n += 1.0;
        }
        Ok(())
    }
}
fn reverse(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    if vm.is_open_array(o) {
        vm.heap.m(o).elems.reverse();
        return Ok(Value::Obj(o));
    }
    let middle = (len / 2.0).floor();
    let mark = vm.mark();
    let mut i = 0.0;
    while i < middle {
        vm.turn()?;
        let j = len - 1.0 - i;
        let low = vm.element(o, i)?;
        vm.hold_value(low.unwrap_or(Value::Undefined));
        let high = vm.element(o, j)?;
        vm.hold_value(high.unwrap_or(Value::Undefined));
        match high {
            Some(v) => vm.put_item(o, i, v)?,
            None if low.is_some() => vm.delete_item(o, i)?,
            None => {}
        }
        match low {
            Some(v) => vm.put_item(o, j, v)?,
            None if high.is_some() => vm.delete_item(o, j)?,
            None => {}
        }
        vm.sweep_to(mark);
        i += 1.0;
    }
    Ok(Value::Obj(o))
}
