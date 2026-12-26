//! `Array` (section 23.1): what makes another array, and sorting.
use super::{array::this_list, *};
use crate::{convert::MOST_SAFE, string::JsStr};
use std::cmp::Ordering;

// New arrays from anything.

/// An array, or what the constructor makes that the function was called on.
fn make(vm: &mut Vm, ctor: Value, len: Option<f64>) -> Res<ObjId> {
    let o = match ctor {
        Value::Obj(f) if f != vm.ctor(P::Array) && vm.is_constructor(ctor) => {
            let args = len.map(Value::Num);
            vm.construct(f, args.as_slice(), f)?
        }
        _ => vm.array_of_length(len.unwrap_or(0.0))?,
    };
    vm.hold_value(Value::Obj(o));
    Ok(o)
}
pub fn of(vm: &mut Vm, c: &Call) -> Res {
    let o = make(vm, c.this, Some(c.argc as f64))?;
    for i in 0..c.argc {
        vm.create_item(o, i as f64, c.arg(vm, i))?;
    }
    vm.put_length(o, c.argc as f64)?;
    Ok(Value::Obj(o))
}
pub fn from(vm: &mut Vm, c: &Call) -> Res {
    let (items, f, this) = (c.arg(vm, 0), c.arg(vm, 1), c.arg(vm, 2));
    let maps = !f.is_undefined();
    if maps && !vm.is_callable(f) {
        return vm.type_error("the second argument is no function");
    }
    let key = Key::Sym(vm.sym(sym::iterator));
    if let Some(method) = vm.method(items, key)? {
        vm.hold_value(method);
        let o = make(vm, c.this, None)?;
        let i = vm.iterator_from(items, method)?;
        let mut n = 0.0;
        vm.iterate_from(&i, &mut |vm, v| {
            vm.turn()?;
            let mut v = v;
            if maps {
                v = vm.call(f, this, &[v, Value::Num(n)])?;
            }
            vm.create_item(o, n, v)?;
            n += 1.0;
            Ok(true)
        })?;
        vm.put_length(o, n)?;
        return Ok(Value::Obj(o));
    }
    let list = vm.to_object(items)?;
    vm.hold_value(Value::Obj(list));
    let len = vm.length_of(list)?;
    let o = make(vm, c.this, Some(len))?;
    let mark = vm.mark();
    let mut i = 0.0;
    while i < len {
        vm.turn()?;
        let mut v = vm.item(list, i)?;
        if maps {
            v = vm.call(f, this, &[v, Value::Num(i)])?;
        }
        vm.create_item(o, i, v)?;
        vm.sweep_to(mark);
        i += 1.0;
    }
    vm.put_length(o, len)?;
    Ok(Value::Obj(o))
}

/// What `Array.fromAsync` does, in the language itself, because it waits in its middle. `help`
/// does the steps that a program must not be able to change.
const FROM_ASYNC: &str = "(async function (C, items, f, that, help) {
    const maps = f !== undefined, method = help(0, items, f);
    let i = 0;
    if (method) {
        const list = help(1, C);
        for await (const v of help(2, items, method)) {
            help(3, list, i, maps ? await help(4, f, that, v, i) : v);
            i++;
        }
        help(5, list, i);
        return list;
    }
    const from = help(6, items), count = help(7, from), list = help(1, C, count);
    while (i < count) {
        const v = await help(8, from, i);
        help(3, list, i, maps ? await help(4, f, that, v, i) : v);
        i++;
    }
    help(5, list, i);
    return list;
})";
static HELP: Def = def("", 0, help);

pub fn from_async(vm: &mut Vm, c: &Call) -> Res {
    let realm = vm.realm as usize;
    if vm.realms[realm].from_async == ObjId::NONE {
        let f = vm.internal(FROM_ASYNC)?;
        vm.realms[realm].from_async = f;
    }
    let f = Value::Obj(vm.realms[realm].from_async);
    let help = Value::Obj(vm.native(&HELP));
    let args = [c.this, c.arg(vm, 0), c.arg(vm, 1), c.arg(vm, 2), help];
    vm.call(f, Value::Undefined, &args)
}
fn help(vm: &mut Vm, c: &Call) -> Res {
    let (a, b) = (c.arg(vm, 1), c.arg(vm, 2));
    let o = a.obj().unwrap_or(ObjId::NONE);
    let step = vm.to_number(c.arg(vm, 0))?;
    Ok(match step as u32 {
        0 => {
            if !b.is_undefined() && !vm.is_callable(b) {
                return vm.type_error("the second argument is no function");
            }
            let key = Key::Sym(vm.sym(sym::asyncIterator));
            if let Some(f) = vm.method(a, key)? {
                return Ok(Value::Obj(vm.new_array(vec![f])));
            }
            let key = Key::Sym(vm.sym(sym::iterator));
            match vm.method(a, key)? {
                Some(f) => Value::Obj(vm.new_array(vec![f, f])),
                None => Value::Undefined,
            }
        }
        1 => {
            let len = if c.argc > 2 {
                Some(vm.to_number(b)?)
            } else {
                None
            };
            Value::Obj(make(vm, a, len)?)
        }
        2 => {
            // An object whose iterator is that of the list, got just now.
            let methods = b.obj().map_or(vec![], |o| vm.heap.o(o).elems.clone());
            let f = methods.first().copied().unwrap_or(Value::Undefined);
            let mut i = vm.call(f, a, &[])?;
            if !i.is_object() {
                return vm.type_error("the iterator is no object");
            }
            if methods.len() > 1 {
                let from = vm.direct_iterator(i)?;
                i = vm.async_from_sync(from).object;
            }
            let give = Value::Obj(vm.closure(held_value, 0, vec![i]));
            let o = vm.alloc_with(ObjId::NONE, Kind::Ordinary);
            vm.constant(o, "@@asyncIterator", give, WEC);
            Value::Obj(o)
        }
        3 => {
            let i = vm.to_number(b)?;
            vm.create_item(o, i, c.arg(vm, 3))?;
            Value::Undefined
        }
        4 => vm.call(a, b, &[c.arg(vm, 3), c.arg(vm, 4)])?,
        5 => {
            let len = vm.to_number(b)?;
            vm.put_length(o, len)?;
            Value::Undefined
        }
        6 => Value::Obj(vm.to_object(a)?),
        7 => Value::Num(vm.length_of(o)?),
        _ => {
            let i = vm.to_number(b)?;
            vm.item(o, i)?
        }
    })
}
fn held_value(vm: &mut Vm, c: &Call) -> Res {
    Ok(vm.held(c, 0))
}

// Parts and wholes.

fn is_spreadable(vm: &mut Vm, v: Value) -> Res<bool> {
    let Value::Obj(o) = v else { return Ok(false) };
    let key = Key::Sym(vm.sym(sym::isConcatSpreadable));
    match vm.get(o, key)? {
        Value::Undefined => vm.is_array(v),
        v => Ok(vm.truthy(v)),
    }
}
pub fn concat(vm: &mut Vm, c: &Call) -> Res {
    let this = vm.to_object(c.this)?;
    vm.hold_value(Value::Obj(this));
    let to = vm.species(this, 0.0)?;
    vm.hold_value(Value::Obj(to));
    let mut n = 0.0;
    let mark = vm.mark();
    for v in std::iter::once(Value::Obj(this)).chain(c.args(vm)) {
        let from = match v {
            Value::Obj(o) if is_spreadable(vm, v)? => o,
            _ => {
                if n >= MOST_SAFE {
                    return vm.type_error("the list cannot be this long");
                }
                vm.create_item(to, n, v)?;
                n += 1.0;
                continue;
            }
        };
        let len = vm.length_of(from)?;
        if n + len > MOST_SAFE {
            return vm.type_error("the list cannot be this long");
        }
        let plain = vm.is_simple_array(from) && vm.is_open_array(to) && from != to;
        if plain && vm.heap.o(to).elems.len() as f64 == n && n + len < f64::from(u32::MAX) {
            vm.room(len as usize * 16)?;
            let values = vm.heap.o(from).elems.clone();
            vm.append(to, &values);
            n += len;
            continue;
        }
        vm.copy_items(from, 0.0, to, n, len)?;
        n += len;
        vm.sweep_to(mark);
    }
    vm.put_length(to, n)?;
    Ok(Value::Obj(to))
}
impl Vm {
    /// Copy elements to new places of another object, and leave holes out.
    fn copy_items(&mut self, from: ObjId, at: f64, to: ObjId, n: f64, count: f64) -> Res<()> {
        let mark = self.mark();
        let mut i = 0.0;
        while i < count {
            self.turn()?;
            if let Some(v) = self.element(from, at + i)? {
                self.create_item(to, n + i, v)?;
            }
            self.sweep_to(mark);
            i += 1.0;
        }
        Ok(())
    }
    /// A part of the elements as a new plain array, if those can be read as they are.
    fn quick_part(&mut self, o: ObjId, to: ObjId, start: f64, count: f64) -> Res<bool> {
        let end = start + count;
        let ready = self.is_simple_array(o)
            && self.is_open_array(to)
            && self.heap.o(to).elems.is_empty()
            && end <= self.heap.o(o).elems.len() as f64;
        if ready {
            self.room(count as usize * 16)?;
            let values = self.heap.o(o).elems[start as usize..end as usize].to_vec();
            self.append(to, &values);
        }
        Ok(ready)
    }
    /// All elements with undefined for the holes, for a method that never makes holes. They
    /// stay in `temps`.
    fn whole_list(&mut self, o: ObjId, len: f64) -> Res<ObjId> {
        if len > f64::from(u32::MAX) {
            return self.range_error("an array cannot be this long");
        }
        let to = self.new_array(vec![]);
        if self.quick_part(o, to, 0.0, len)? {
            for v in &mut self.heap.m(to).elems {
                if v.is_empty() {
                    *v = Value::Undefined;
                }
            }
            return Ok(to);
        }
        let mark = self.mark();
        let mut i = 0.0;
        while i < len {
            self.turn()?;
            let v = self.item(o, i)?;
            self.push_elem(Value::Obj(to), v);
            self.sweep_to(mark);
            i += 1.0;
        }
        Ok(to)
    }
}
pub fn slice(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    let start = vm.relative(c.arg(vm, 0), len, 0.0)?;
    let end = vm.relative(c.arg(vm, 1), len, len)?;
    let count = (end - start).max(0.0);
    let to = vm.species(o, count)?;
    vm.hold_value(Value::Obj(to));
    let plain = vm.heap.proto(to) == vm.proto(P::Array);
    if plain {
        // It has its length already, which does not count while it has no elements.
        vm.fit_length(to);
        if vm.quick_part(o, to, start, count)? {
            return Ok(Value::Obj(to));
        }
    }
    vm.copy_items(o, start, to, 0.0, count)?;
    vm.put_length(to, count)?;
    Ok(Value::Obj(to))
}
/// How many elements `splice` takes away, and from where.
fn cut(vm: &mut Vm, c: &Call, len: f64) -> Res<(f64, f64, Vec<Value>)> {
    let start = vm.relative(c.arg(vm, 0), len, 0.0)?;
    let count = match c.argc {
        0 => 0.0,
        1 => len - start,
        _ => {
            let n = vm.to_integer(c.arg(vm, 1))?;
            n.clamp(0.0, len - start)
        }
    };
    let new = c.args(vm).split_off(c.argc.min(2));
    if len + new.len() as f64 - count > MOST_SAFE {
        return vm.type_error("the list cannot be this long");
    }
    Ok((start, count, new))
}
pub fn splice(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    let (start, count, new) = cut(vm, c, len)?;
    let to = vm.species(o, count)?;
    vm.hold_value(Value::Obj(to));
    let plain = vm.heap.proto(to) == vm.proto(P::Array) && to != o;
    if plain && vm.is_open_array(o) && vm.heap.o(o).elems.len() as f64 == len {
        vm.fit_length(to);
        if vm.quick_part(o, to, start, count)? {
            let range = start as usize..(start + count) as usize;
            vm.heap.charge(new.len() * 16);
            vm.heap.m(o).elems.splice(range, new);
            vm.fit_length(o);
            return Ok(Value::Obj(to));
        }
    }
    vm.copy_items(o, start, to, 0.0, count)?;
    vm.put_length(to, count)?;
    let added = new.len() as f64;
    if added != count {
        vm.move_items(o, start + count, start + added, len - start - count)?;
        let mut i = len;
        while i > len - count + added {
            vm.turn()?;
            i -= 1.0;
            vm.delete_item(o, i)?;
        }
    }
    for (i, v) in new.into_iter().enumerate() {
        vm.put_item(o, start + i as f64, v)?;
    }
    vm.put_length(o, len - count + added)?;
    Ok(Value::Obj(to))
}
pub fn to_spliced(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    let (start, count, new) = cut(vm, c, len)?;
    let total = len + new.len() as f64 - count;
    if total > f64::from(u32::MAX) {
        return vm.range_error("an array cannot be this long");
    }
    let to = Value::Obj(vm.new_array(vec![]));
    let mark = vm.mark();
    let mut i = 0.0;
    while i < len {
        vm.turn()?;
        if i == start {
            for v in &new {
                vm.push_elem(to, *v);
            }
            i += count;
            if i >= len {
                break;
            }
        }
        let v = vm.item(o, i)?;
        vm.push_elem(to, v);
        vm.sweep_to(mark);
        i += 1.0;
    }
    if start >= len {
        for v in &new {
            vm.push_elem(to, *v);
        }
    }
    Ok(to)
}
pub fn to_reversed(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    if len > f64::from(u32::MAX) {
        return vm.range_error("an array cannot be this long");
    }
    let to = Value::Obj(vm.new_array(vec![]));
    let mark = vm.mark();
    let mut i = len;
    while i > 0.0 {
        vm.turn()?;
        i -= 1.0;
        let v = vm.item(o, i)?;
        vm.push_elem(to, v);
        vm.sweep_to(mark);
    }
    Ok(to)
}
pub fn with(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    let n = vm.to_integer(c.arg(vm, 0))?;
    let at = if n < 0.0 { len + n } else { n };
    if at < 0.0 || at >= len {
        return vm.range_error("the index is out of range");
    }
    if len > f64::from(u32::MAX) {
        return vm.range_error("an array cannot be this long");
    }
    let to = Value::Obj(vm.new_array(vec![]));
    let mark = vm.mark();
    let mut i = 0.0;
    while i < len {
        vm.turn()?;
        let v = if i == at {
            c.arg(vm, 1)
        } else {
            vm.item(o, i)?
        };
        vm.push_elem(to, v);
        vm.sweep_to(mark);
        i += 1.0;
    }
    Ok(to)
}

/// Put the elements of arrays inside arrays into one, as deep as `depth` says.
fn flatten(vm: &mut Vm, to: ObjId, from: ObjId, len: f64, depth: f64, n: &mut f64) -> Res<()> {
    if vm.depth >= vm.limits.nested {
        return vm.range_error("too many arrays inside arrays");
    }
    let mark = vm.mark();
    let mut i = 0.0;
    while i < len {
        vm.turn()?;
        if let Some(v) = vm.element(from, i)? {
            vm.hold_value(v);
            flat_one(vm, to, v, depth, n)?;
        }
        vm.sweep_to(mark);
        i += 1.0;
    }
    Ok(())
}
fn flat_one(vm: &mut Vm, to: ObjId, v: Value, depth: f64, n: &mut f64) -> Res<()> {
    if let Value::Obj(o) = v {
        if depth > 0.0 && vm.is_array(v)? {
            let len = vm.length_of(o)?;
            vm.depth += 1;
            let r = flatten(vm, to, o, len, depth - 1.0, n);
            vm.depth -= 1;
            return r;
        }
    }
    if *n >= MOST_SAFE {
        return vm.type_error("the list cannot be this long");
    }
    vm.create_item(to, *n, v)?;
    *n += 1.0;
    Ok(())
}
pub fn flat(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    let depth = match c.arg(vm, 0) {
        Value::Undefined => 1.0,
        v => vm.to_integer(v)?,
    };
    let to = vm.species(o, 0.0)?;
    vm.hold_value(Value::Obj(to));
    flatten(vm, to, o, len, depth, &mut 0.0)?;
    Ok(Value::Obj(to))
}
pub fn flat_map(vm: &mut Vm, c: &Call) -> Res {
    let (o, len) = this_list(vm, c)?;
    let (f, this) = (c.arg(vm, 0), c.arg(vm, 1));
    if !vm.is_callable(f) {
        return vm.type_error("the argument is no function");
    }
    let to = vm.species(o, 0.0)?;
    vm.hold_value(Value::Obj(to));
    let mark = vm.mark();
    let (mut i, mut n) = (0.0, 0.0);
    while i < len {
        vm.turn()?;
        if let Some(v) = vm.element(o, i)? {
            let r = vm.call(f, this, &[v, Value::Num(i), Value::Obj(o)])?;
            flat_one(vm, to, r, 1.0, &mut n)?;
        }
        vm.sweep_to(mark);
        i += 1.0;
    }
    Ok(Value::Obj(to))
}

// Sorting.

/// The function to compare with, or undefined.
pub fn comparator(vm: &mut Vm, c: &Call) -> Res {
    let f = c.arg(vm, 0);
    if !f.is_undefined() && !vm.is_callable(f) {
        return vm.type_error("the function to compare with is no function");
    }
    Ok(f)
}
/// Whether `b` comes before `a`.
fn is_after(vm: &mut Vm, f: Value, a: Value, b: Value) -> Res<bool> {
    let mark = vm.mark();
    let r = vm.call(f, Value::Undefined, &[a, b])?;
    let n = match r {
        Value::Num(n) => n,
        _ => vm.to_number(r)?,
    };
    vm.sweep_to(mark);
    Ok(n > 0.0)
}
/// Sort values that something else keeps alive, and keep the order of equal ones. The merge
/// sort asks a function of the program as seldom as it can.
pub fn sort_values(vm: &mut Vm, values: Vec<Value>, f: Value) -> Res<Vec<Value>> {
    let mut values = values;
    if f.is_undefined() {
        return sort_texts(vm, values);
    }
    const RUN: usize = 8;
    let len = values.len();
    for start in (0..len).step_by(RUN) {
        for i in start + 1..(start + RUN).min(len) {
            let v = values[i];
            if !is_after(vm, f, values[i - 1], v)? {
                continue;
            }
            let (mut low, mut high) = (start, i - 1);
            while low < high {
                let middle = (low + high) / 2;
                if is_after(vm, f, values[middle], v)? {
                    high = middle;
                } else {
                    low = middle + 1;
                }
            }
            values[low..=i].rotate_right(1);
        }
    }
    let mut out = Vec::with_capacity(len);
    let mut width = RUN;
    while width < len {
        vm.turn()?;
        out.clear();
        for start in (0..len).step_by(width * 2) {
            let middle = (start + width).min(len);
            let end = (middle + width).min(len);
            let (mut i, mut j) = (start, middle);
            // Two runs in order need no more questions.
            if j < end && !is_after(vm, f, values[middle - 1], values[middle])? {
                out.extend_from_slice(&values[start..end]);
                continue;
            }
            while i < middle && j < end {
                if is_after(vm, f, values[i], values[j])? {
                    out.push(values[j]);
                    j += 1;
                } else {
                    out.push(values[i]);
                    i += 1;
                }
            }
            out.extend_from_slice(&values[i..middle]);
            out.extend_from_slice(&values[j..end]);
        }
        std::mem::swap(&mut values, &mut out);
        width *= 2;
    }
    Ok(values)
}
fn sort_texts(vm: &mut Vm, values: Vec<Value>) -> Res<Vec<Value>> {
    let mark = vm.mark();
    let mut keyed: Vec<(JsStr, Value)> = Vec::with_capacity(values.len());
    for v in values {
        keyed.push((vm.to_str(v)?, v));
        vm.sweep_to(mark);
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(keyed.into_iter().map(|(_, v)| v).collect())
}
/// Sort what is not undefined, and put that at the end.
fn sort_all(vm: &mut Vm, values: Vec<Value>, f: Value) -> Res<Vec<Value>> {
    let count = values.len();
    // The values stay in an array of their own while the program compares them.
    vm.new_array(values.clone());
    let defined = values.into_iter().filter(|v| !v.is_undefined()).collect();
    let mut sorted = sort_values(vm, defined, f)?;
    sorted.resize(count, Value::Undefined);
    Ok(sorted)
}
pub fn sort(vm: &mut Vm, c: &Call) -> Res {
    let f = comparator(vm, c)?;
    let (o, len) = this_list(vm, c)?;
    let mut values = vec![];
    if vm.is_simple_array(o) {
        values = vm.heap.o(o).elems.clone();
        values.retain(|v| !v.is_empty());
    } else {
        let mut i = 0.0;
        while i < len {
            vm.turn()?;
            if let Some(v) = vm.element(o, i)? {
                vm.hold_value(v);
                values.push(v);
            }
            i += 1.0;
        }
    }
    let sorted = sort_all(vm, values, f)?;
    if vm.is_open_array(o) && vm.heap.o(o).elems.len() as f64 == len {
        let object = vm.heap.m(o);
        let count = object.elems.len();
        object.elems = sorted;
        object.elems.resize(count, Value::Empty);
        return Ok(Value::Obj(o));
    }
    let mut i = 0.0;
    for v in sorted {
        vm.put_item(o, i, v)?;
        i += 1.0;
    }
    while i < len {
        vm.turn()?;
        if vm.element(o, i)?.is_some() {
            vm.delete_item(o, i)?;
        }
        i += 1.0;
    }
    Ok(Value::Obj(o))
}
pub fn to_sorted(vm: &mut Vm, c: &Call) -> Res {
    let f = comparator(vm, c)?;
    let (o, len) = this_list(vm, c)?;
    let list = vm.whole_list(o, len)?;
    let values = vm.heap.o(list).elems.clone();
    let sorted = sort_all(vm, values, f)?;
    vm.heap.m(list).elems = sorted;
    Ok(Value::Obj(list))
}
/// The order of two numbers where -0 is before 0, and NaN is last.
pub fn number_order(a: f64, b: f64) -> Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => a.total_cmp(&b),
    }
}
