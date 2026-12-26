//! Iterators, their helpers, and generators (sections 27.1, 27.5, and 27.6).
use super::*;
use crate::{
    generator::{NEXT, RETURN, THROW},
    object::Desc,
};

pub fn install(vm: &mut Vm) {
    vm.global_class(
        P::Iterator,
        ctor!("Iterator", 0, new_iterator),
        defs![def("concat", 0, concat), def("from", 1, from)],
        defs![
            def("drop", 1, drop),
            def("every", 1, every),
            def("filter", 1, filter),
            def("find", 1, find),
            def("flatMap", 1, flat_map),
            def("forEach", 1, for_each),
            def("map", 1, map),
            def("reduce", 1, reduce),
            def("some", 1, some),
            def("take", 1, take),
            def("toArray", 0, to_array),
            def("@@iterator", 0, itself),
            def("get @@toStringTag", 0, get_tag),
            def("set @@toStringTag", 1, set_tag),
        ],
    );
    // The constructor is an accessor too, so that a program can write to an object below.
    let proto = vm.proto(P::Iterator);
    let get = Value::Obj(vm.native(&GET_CTOR));
    let set = Value::Obj(vm.native(&SET_CTOR));
    vm.heap.remove_prop(proto, Key::Str(names::constructor));
    let desc = Desc {
        get: Some(get),
        set: Some(set),
        enumerable: Some(false),
        configurable: Some(true),
        ..Desc::default()
    };
    let _ = vm.define_own(proto, Key::Str(names::constructor), &desc);

    let list: [(P, &str, &'static [Def]); 6] = [
        (
            P::ArrayIterator,
            "Array Iterator",
            defs![def("next", 0, array_next)],
        ),
        (
            P::MapIterator,
            "Map Iterator",
            defs![def("next", 0, map_next)],
        ),
        (
            P::SetIterator,
            "Set Iterator",
            defs![def("next", 0, set_next)],
        ),
        (
            P::StringIterator,
            "String Iterator",
            defs![def("next", 0, string_next)],
        ),
        (
            P::Generator,
            "Generator",
            defs![
                def("next", 1, gen_next),
                def("return", 1, gen_return),
                def("throw", 1, gen_throw),
            ],
        ),
        (
            P::IteratorHelper,
            "Iterator Helper",
            defs![def("next", 0, helper_next), def("return", 0, helper_return)],
        ),
    ];
    let realm = vm.realm as usize;
    for (i, (p, name, functions)) in list.into_iter().enumerate() {
        let proto = vm.proto(p);
        vm.functions(proto, functions);
        vm.tag(proto, name);
        if i < 5 {
            let next = vm.own_raw(proto, Key::Str(names::next));
            let next = next.and_then(|n| n.0.obj()).unwrap_or(ObjId::NONE);
            vm.realms[realm].nexts[i] = next;
        }
    }
    let proto = vm.proto(P::WrapForValidIterator);
    vm.functions(
        proto,
        defs![def("next", 0, wrap_next), def("return", 0, wrap_return)],
    );
    let proto = vm.proto(P::AsyncIterator);
    vm.functions(proto, defs![def("@@asyncIterator", 0, itself)]);
    let proto = vm.proto(P::AsyncFromSync);
    vm.functions(
        proto,
        defs![
            def("next", 1, sync_next),
            def("return", 1, sync_return),
            def("throw", 1, sync_throw),
        ],
    );
    let proto = vm.proto(P::AsyncGenerator);
    vm.functions(
        proto,
        defs![
            def("next", 1, async_next),
            def("return", 1, async_return),
            def("throw", 1, async_throw),
        ],
    );
    vm.tag(proto, "AsyncGenerator");
}
static GET_CTOR: Def = def("get constructor", 0, get_ctor);
static SET_CTOR: Def = def("set constructor", 1, set_ctor);

fn itself(_: &mut Vm, c: &Call) -> Res {
    Ok(c.this)
}
fn new_iterator(vm: &mut Vm, c: &Call) -> Res {
    if !c.is_new() || c.new_target.obj() == Some(c.func) {
        return vm.type_error("Iterator only makes objects of the classes that extend it");
    }
    let proto = vm.proto_for(c, P::Iterator)?;
    Ok(Value::Obj(vm.alloc_with(proto, Kind::Ordinary)))
}
/// Write to an object below the prototype as if the prototype had no accessor.
fn set_below(vm: &mut Vm, c: &Call, key: Key) -> Res {
    let Value::Obj(o) = c.this else {
        return vm.type_error("this is no object");
    };
    if o == vm.proto(P::Iterator) {
        return vm.cannot_write(key);
    }
    let v = c.arg(vm, 0);
    if vm.get_own(o, key)?.is_none() {
        vm.create(o, key, v)?;
    } else {
        vm.put(o, key, v)?;
    }
    Ok(Value::Undefined)
}
fn get_tag(vm: &mut Vm, _: &Call) -> Res {
    Ok(vm.text("Iterator"))
}
fn set_tag(vm: &mut Vm, c: &Call) -> Res {
    let key = Key::Sym(vm.sym(sym::toStringTag));
    set_below(vm, c, key)
}
fn get_ctor(vm: &mut Vm, _: &Call) -> Res {
    Ok(Value::Obj(vm.ctor(P::Iterator)))
}
fn set_ctor(vm: &mut Vm, c: &Call) -> Res {
    set_below(vm, c, Key::Str(names::constructor))
}

// The iterators of the library.

impl Vm {
    pub(crate) fn array_iterator(&mut self, target: Value, what: What) -> Value {
        let i = ArrayIter {
            target,
            at: 0,
            what,
        };
        Value::Obj(self.alloc(P::ArrayIterator, Kind::ArrayIter(Box::new(i))))
    }
    /// The next value of an iterator of the library, if this is one that nobody changed.
    pub(crate) fn quick_step(&mut self, next: ObjId, o: ObjId) -> Option<Res<Option<Value>>> {
        let which = self.here().nexts.iter().position(|n| *n == next)?;
        match (which, &self.heap.o(o).kind) {
            (0, Kind::ArrayIter(_)) => Some(array_step(self, o)),
            (1, Kind::MapIter(_)) | (2, Kind::SetIter(_)) => Some(Ok(table_step(self, o))),
            (3, Kind::StringIter(_)) => Some(Ok(string_step(self, o))),
            (4, Kind::Generator(g)) if g.kind == GenKind::Sync => {
                let v = Value::Obj(o);
                Some(match self.generator_value(v, NEXT, Value::Undefined) {
                    Ok((v, Some(done))) => Ok((!done).then_some(v)),
                    Ok((v, None)) => self.open_result(v),
                    Err(e) => Err(e),
                })
            }
            _ => None,
        }
    }
    fn step_result(&mut self, v: Option<Value>) -> Res {
        Ok(self.result(v.unwrap_or(Value::Undefined), v.is_none()))
    }
}
fn array_step(vm: &mut Vm, o: ObjId) -> Res<Option<Value>> {
    let Kind::ArrayIter(i) = &vm.heap.o(o).kind else {
        return vm.type_error("this is no iterator of an array");
    };
    let (at, what) = (i.at, i.what);
    let Value::Obj(target) = i.target else {
        return Ok(None);
    };
    let len = if let Kind::Typed(_) = vm.heap.o(target).kind {
        match vm.typed_length(target) {
            Some(len) => len as f64,
            None => return vm.type_error("the buffer of the typed array is gone"),
        }
    } else {
        vm.length_of(target)?
    };
    let done = at as f64 >= len;
    if let Kind::ArrayIter(i) = &mut vm.heap.m(o).kind {
        i.at = at + 1;
        if done {
            i.target = Value::Undefined;
        }
    }
    if done {
        return Ok(None);
    }
    let key = vm.key_from(at as f64);
    Ok(Some(match what {
        What::Keys => Value::from(at),
        What::Values => vm.get(target, key)?,
        What::Entries => {
            let v = vm.get(target, key)?;
            Value::Obj(vm.new_array(vec![Value::from(at), v]))
        }
    }))
}
fn array_next(vm: &mut Vm, c: &Call) -> Res {
    let kind = c.this.obj().map(|o| (o, &vm.heap.o(o).kind));
    let Some((o, Kind::ArrayIter(_))) = kind else {
        return vm.type_error("this is no iterator of an array");
    };
    let v = array_step(vm, o)?;
    vm.step_result(v)
}
fn table_step(vm: &mut Vm, o: ObjId) -> Option<Value> {
    let (Kind::MapIter(i) | Kind::SetIter(i)) = &vm.heap.o(o).kind else {
        return None;
    };
    let (seq, what) = (i.seq, i.what);
    let target = i.target.obj()?;
    let found = match &vm.heap.o(target).kind {
        Kind::Map(t) | Kind::Set(t) => t.from(seq),
        _ => None,
    };
    if let Kind::MapIter(i) | Kind::SetIter(i) = &mut vm.heap.m(o).kind {
        match found {
            Some((_, _, next)) => i.seq = next,
            None => i.target = Value::Undefined,
        }
    }
    let (k, v, _) = found?;
    Some(match what {
        What::Keys => k,
        What::Values => v,
        What::Entries => Value::Obj(vm.new_array(vec![k, v])),
    })
}
fn map_next(vm: &mut Vm, c: &Call) -> Res {
    let kind = c.this.obj().map(|o| (o, &vm.heap.o(o).kind));
    let Some((o, Kind::MapIter(_))) = kind else {
        return vm.type_error("this is no iterator of a map");
    };
    let v = table_step(vm, o);
    vm.step_result(v)
}
fn set_next(vm: &mut Vm, c: &Call) -> Res {
    let kind = c.this.obj().map(|o| (o, &vm.heap.o(o).kind));
    let Some((o, Kind::SetIter(_))) = kind else {
        return vm.type_error("this is no iterator of a set");
    };
    let v = table_step(vm, o);
    vm.step_result(v)
}
fn string_step(vm: &mut Vm, o: ObjId) -> Option<Value> {
    let Kind::StringIter(i) = &vm.heap.o(o).kind else {
        return None;
    };
    let (s, at) = **i;
    let text = vm.heap.str(s);
    if at >= text.len() {
        return None;
    }
    let (_, n) = text.code_point(at);
    if let Kind::StringIter(i) = &mut vm.heap.m(o).kind {
        i.1 += n;
    }
    Some(if n == 1 {
        Value::Str(vm.heap.unit(text.at(at)))
    } else {
        vm.text(text.slice(at..at + n))
    })
}
fn string_next(vm: &mut Vm, c: &Call) -> Res {
    let kind = c.this.obj().map(|o| (o, &vm.heap.o(o).kind));
    let Some((o, Kind::StringIter(_))) = kind else {
        return vm.type_error("this is no iterator of a string");
    };
    let v = string_step(vm, o);
    vm.step_result(v)
}

// Generators.

fn gen_next(vm: &mut Vm, c: &Call) -> Res {
    vm.generator_step(c.this, NEXT, c.arg(vm, 0))
}
fn gen_return(vm: &mut Vm, c: &Call) -> Res {
    vm.generator_step(c.this, RETURN, c.arg(vm, 0))
}
fn gen_throw(vm: &mut Vm, c: &Call) -> Res {
    vm.generator_step(c.this, THROW, c.arg(vm, 0))
}
fn async_next(vm: &mut Vm, c: &Call) -> Res {
    vm.async_generator_step(c.this, NEXT, c.arg(vm, 0))
}
fn async_return(vm: &mut Vm, c: &Call) -> Res {
    vm.async_generator_step(c.this, RETURN, c.arg(vm, 0))
}
fn async_throw(vm: &mut Vm, c: &Call) -> Res {
    vm.async_generator_step(c.this, THROW, c.arg(vm, 0))
}

// A plain iterator that an async function goes through (section 27.1.6).

fn sync_of(vm: &mut Vm, c: &Call) -> Res<Iter> {
    match c.this.obj().map(|o| &vm.heap.o(o).kind) {
        Some(Kind::AsyncFromSync(i)) => Ok(**i),
        _ => vm.type_error("this is no such iterator"),
    }
}
fn sync_next(vm: &mut Vm, c: &Call) -> Res {
    let i = sync_of(vm, c)?;
    let args = c.args(vm);
    let r = vm.call(i.next, i.object, &args);
    go_on(vm, r, &i, true)
}
fn sync_return(vm: &mut Vm, c: &Call) -> Res {
    let i = sync_of(vm, c)?;
    let args = c.args(vm);
    let f = match vm.method(i.object, Key::Str(names::r#return)) {
        Ok(Some(f)) => f,
        Ok(None) => {
            let r = vm.result(c.arg(vm, 0), true);
            return Ok(settled(vm, Ok(r)));
        }
        Err(e) => return Ok(settled(vm, Err(e))),
    };
    let r = vm.call(f, i.object, &args);
    go_on(vm, r, &i, false)
}
fn sync_throw(vm: &mut Vm, c: &Call) -> Res {
    let i = sync_of(vm, c)?;
    let args = c.args(vm);
    let f = match vm.method(i.object, Key::Str(names::throw)) {
        Ok(Some(f)) => f,
        Ok(None) => {
            let r = vm.close(i.object);
            let r = r.and_then(|()| vm.type_error("the iterator has no method throw"));
            return Ok(settled(vm, r));
        }
        Err(e) => return Ok(settled(vm, Err(e))),
    };
    let r = vm.call(f, i.object, &args);
    go_on(vm, r, &i, true)
}
fn settled(vm: &mut Vm, r: Res) -> Value {
    let p = vm.new_promise();
    vm.settle_promise(p, r);
    Value::Obj(p)
}
/// Wait for the value of a result, which may be a promise.
fn go_on(vm: &mut Vm, r: Res, i: &Iter, closes: bool) -> Res {
    let opened = r.and_then(|r| {
        let Value::Obj(o) = r else {
            return vm.type_error("the result of an iterator is no object");
        };
        let done = vm.get(o, Key::Str(names::done))?;
        let done = vm.truthy(done);
        Ok((vm.get(o, Key::Str(names::value))?, done))
    });
    let (v, done) = match opened {
        Ok(found) => found,
        Err(e) => return Ok(settled(vm, Err(e))),
    };
    let p = match vm.promise_resolve(v) {
        Ok(p) => p,
        Err(e) => {
            let e = if !done && closes {
                vm.close_with::<Value>(i.object, e)
            } else {
                Err(e)
            };
            return Ok(settled(vm, e));
        }
    };
    let out = vm.new_promise();
    let f = vm.closure(unwrap, 1, vec![Value::Bool(done)]);
    let failed = if done || !closes {
        Value::Undefined
    } else {
        Value::Obj(vm.closure(close_after, 1, vec![i.object]))
    };
    let reaction = Reaction::Then {
        promise: Value::Obj(out),
        resolve: Value::Empty,
        reject: Value::Empty,
        done: Value::Obj(f),
        failed,
    };
    vm.when_settled(p, reaction);
    Ok(Value::Obj(out))
}
fn unwrap(vm: &mut Vm, c: &Call) -> Res {
    let done = matches!(vm.held(c, 0), Value::Bool(true));
    Ok(vm.result(c.arg(vm, 0), done))
}
fn close_after(vm: &mut Vm, c: &Call) -> Res {
    vm.close_with(vm.held(c, 0), c.arg(vm, 0))
}

// Helpers.

fn this_object(vm: &mut Vm, c: &Call) -> Res<Value> {
    if !c.this.is_object() {
        return vm.type_error("this is no object");
    }
    Ok(c.this)
}
/// The first argument, which has to be a function.
fn function_arg(vm: &mut Vm, c: &Call) -> Res<(Iter, Value)> {
    let this = this_object(vm, c)?;
    let f = c.arg(vm, 0);
    if !vm.is_callable(f) {
        let e = vm.type_error::<()>("a helper of an iterator needs a function");
        return vm.close_with(this, e.err().unwrap_or(Value::Undefined));
    }
    Ok((vm.direct_iterator(this)?, f))
}
fn new_helper(vm: &mut Vm, kind: HelperKind, from: Iter, f: Value, count: f64) -> Res {
    let h = Helper {
        kind,
        from,
        f,
        count,
        index: 0.0,
        inner: None,
        started: false,
        running: false,
        done: false,
        rest: vec![],
    };
    Ok(Value::Obj(
        vm.alloc(P::IteratorHelper, Kind::Helper(Box::new(h))),
    ))
}
fn map(vm: &mut Vm, c: &Call) -> Res {
    let (i, f) = function_arg(vm, c)?;
    new_helper(vm, HelperKind::Map, i, f, 0.0)
}
fn filter(vm: &mut Vm, c: &Call) -> Res {
    let (i, f) = function_arg(vm, c)?;
    new_helper(vm, HelperKind::Filter, i, f, 0.0)
}
fn flat_map(vm: &mut Vm, c: &Call) -> Res {
    let (i, f) = function_arg(vm, c)?;
    new_helper(vm, HelperKind::FlatMap, i, f, 0.0)
}
fn count_arg(vm: &mut Vm, c: &Call) -> Res<(Iter, f64)> {
    let this = this_object(vm, c)?;
    let count = vm.to_number(c.arg(vm, 0)).and_then(|n| {
        let whole = crate::convert::to_integer(n);
        if n.is_nan() || whole < 0.0 {
            return vm.range_error("a count is a number from 0 on");
        }
        Ok(whole)
    });
    match count {
        Ok(count) => Ok((vm.direct_iterator(this)?, count)),
        Err(e) => vm.close_with(this, e),
    }
}
fn take(vm: &mut Vm, c: &Call) -> Res {
    let (i, count) = count_arg(vm, c)?;
    new_helper(vm, HelperKind::Take, i, Value::Undefined, count)
}
fn drop(vm: &mut Vm, c: &Call) -> Res {
    let (i, count) = count_arg(vm, c)?;
    new_helper(vm, HelperKind::Drop, i, Value::Undefined, count)
}
fn concat(vm: &mut Vm, c: &Call) -> Res {
    let mut rest = vec![];
    let key = Key::Sym(vm.sym(sym::iterator));
    for v in c.args(vm) {
        if !v.is_object() {
            return vm.type_error("Iterator.concat needs objects to iterate over");
        }
        let Some(f) = vm.method(v, key)? else {
            return vm.type_error("this cannot be iterated over");
        };
        vm.hold_value(f);
        rest.push((v, f));
    }
    let none = Iter {
        object: Value::Undefined,
        next: Value::Undefined,
    };
    let h = new_helper(vm, HelperKind::Concat, none, Value::Undefined, 0.0)?;
    if let Some(Kind::Helper(h)) = h.obj().map(|o| &mut vm.heap.m(o).kind) {
        h.rest = rest;
    }
    Ok(h)
}
/// An iterator from an object that is one or has one. A string counts only with `strings`.
fn flattenable(vm: &mut Vm, v: Value, strings: bool) -> Res<Iter> {
    if !(v.is_object() || strings && matches!(v, Value::Str(_))) {
        return vm.type_error("this cannot be iterated over");
    }
    let key = Key::Sym(vm.sym(sym::iterator));
    let object = match vm.method(v, key)? {
        Some(f) => vm.call(f, v, &[])?,
        None => v,
    };
    if !object.is_object() {
        return vm.type_error("the iterator is no object");
    }
    vm.direct_iterator(object)
}
fn from(vm: &mut Vm, c: &Call) -> Res {
    let i = flattenable(vm, c.arg(vm, 0), true)?;
    let ctor = Value::Obj(vm.ctor(P::Iterator));
    if vm.has_instance(ctor, i.object)? {
        return Ok(i.object);
    }
    let kind = Kind::Wrap(Box::new(i));
    Ok(Value::Obj(vm.alloc(P::WrapForValidIterator, kind)))
}
fn wrapped(vm: &mut Vm, c: &Call) -> Res<Iter> {
    match c.this.obj().map(|o| &vm.heap.o(o).kind) {
        Some(Kind::Wrap(i)) => Ok(**i),
        _ => vm.type_error("this did not come from Iterator.from"),
    }
}
fn wrap_next(vm: &mut Vm, c: &Call) -> Res {
    let i = wrapped(vm, c)?;
    vm.call(i.next, i.object, &[])
}
fn wrap_return(vm: &mut Vm, c: &Call) -> Res {
    let i = wrapped(vm, c)?;
    match vm.method(i.object, Key::Str(names::r#return))? {
        Some(f) => vm.call(f, i.object, &[]),
        None => Ok(vm.result(Value::Undefined, true)),
    }
}

fn helper(vm: &mut Vm, o: ObjId) -> Option<&mut Helper> {
    match &mut vm.heap.m(o).kind {
        Kind::Helper(h) => Some(h),
        _ => None,
    }
}
/// The helper that a method was called on, which cannot be running.
fn idle_helper(vm: &mut Vm, c: &Call) -> Res<ObjId> {
    let o = c.this.obj().filter(|o| helper(vm, *o).is_some());
    let Some(o) = o else {
        return vm.type_error("this is no helper of an iterator");
    };
    if helper(vm, o).is_some_and(|h| h.running) {
        return vm.type_error("the iterator is running already");
    }
    Ok(o)
}
fn helper_next(vm: &mut Vm, c: &Call) -> Res {
    let o = idle_helper(vm, c)?;
    let done = helper(vm, o).is_none_or(|h| h.done);
    if done {
        return Ok(vm.result(Value::Undefined, true));
    }
    if let Some(h) = helper(vm, o) {
        (h.running, h.started) = (true, true);
    }
    let r = helper_step(vm, o);
    if let Some(h) = helper(vm, o) {
        h.running = false;
        h.done = !matches!(r, Ok(Some(_)));
    }
    let v = r?;
    vm.step_result(v)
}
fn helper_step(vm: &mut Vm, o: ObjId) -> Res<Option<Value>> {
    let mark = vm.mark();
    loop {
        vm.sweep_to(mark);
        let Some(h) = helper(vm, o) else {
            return Ok(None);
        };
        let (kind, from, f, inner) = (h.kind, h.from, h.f, h.inner);
        if let Err(e) = vm.turn() {
            return if kind == HelperKind::Concat {
                Err(e)
            } else {
                vm.close_with(from.object, e)
            };
        }
        if let Some(inner) = inner {
            match vm.next_of(&inner) {
                Ok(Some(v)) => return Ok(Some(v)),
                Ok(None) => {
                    if let Some(h) = helper(vm, o) {
                        h.inner = None;
                    }
                    continue;
                }
                Err(e) if kind == HelperKind::Concat => return Err(e),
                Err(e) => return vm.close_with(from.object, e),
            }
        }
        match kind {
            HelperKind::Concat => {
                let next = helper(vm, o).filter(|h| !h.rest.is_empty());
                let Some((v, f)) = next.map(|h| h.rest.remove(0)) else {
                    return Ok(None);
                };
                let i = vm.iterator_from(v, f)?;
                if let Some(h) = helper(vm, o) {
                    h.inner = Some(i);
                }
                continue;
            }
            HelperKind::Take => {
                let left = helper(vm, o).map_or(0.0, |h| {
                    h.count -= 1.0;
                    h.count
                });
                if left < 0.0 {
                    vm.close(from.object)?;
                    return Ok(None);
                }
                return vm.next_of(&from);
            }
            HelperKind::Drop => {
                loop {
                    let left = helper(vm, o).map_or(0.0, |h| {
                        let left = h.count;
                        h.count = (left - 1.0).max(0.0);
                        left
                    });
                    if left <= 0.0 {
                        break;
                    }
                    if !vm.skip_of(&from)? {
                        return Ok(None);
                    }
                    if let Err(e) = vm.turn() {
                        return vm.close_with(from.object, e);
                    }
                    vm.sweep_to(mark);
                }
                return vm.next_of(&from);
            }
            _ => {}
        }
        let Some(v) = vm.next_of(&from)? else {
            return Ok(None);
        };
        let index = helper(vm, o).map_or(0.0, |h| {
            h.index += 1.0;
            h.index - 1.0
        });
        let r = match vm.call(f, Value::Undefined, &[v, Value::Num(index)]) {
            Ok(r) => r,
            Err(e) => return vm.close_with(from.object, e),
        };
        match kind {
            HelperKind::Map => return Ok(Some(r)),
            HelperKind::Filter => {
                if vm.truthy(r) {
                    return Ok(Some(v));
                }
            }
            _ => match flattenable(vm, r, false) {
                Ok(i) => {
                    if let Some(h) = helper(vm, o) {
                        h.inner = Some(i);
                    }
                }
                Err(e) => return vm.close_with(from.object, e),
            },
        }
    }
}
fn helper_return(vm: &mut Vm, c: &Call) -> Res {
    let o = idle_helper(vm, c)?;
    let Some(h) = helper(vm, o) else {
        return Ok(Value::Undefined);
    };
    if !std::mem::replace(&mut h.done, true) {
        let (kind, from, inner) = (h.kind, h.from, h.inner.take());
        // One that never ran is done before the other iterator hears of it.
        h.running = h.started;
        let mut r = Ok(());
        if let Some(inner) = inner {
            r = vm.close(inner.object);
        }
        if kind != HelperKind::Concat {
            r = match r {
                Ok(()) => vm.close(from.object),
                Err(e) => vm.close_with(from.object, e),
            };
        }
        if let Some(h) = helper(vm, o) {
            h.running = false;
        }
        r?;
    }
    Ok(vm.result(Value::Undefined, true))
}

/// Go through the values with a function that may end it with a result.
fn go_through(
    vm: &mut Vm,
    c: &Call,
    mut f: impl FnMut(&mut Vm, Value, Value) -> Option<Value>,
) -> Res<Option<Value>> {
    let (i, g) = function_arg(vm, c)?;
    let mut index = 0.0;
    let mut out = None;
    vm.iterate_from(&i, &mut |vm, v| {
        let r = vm.call(g, Value::Undefined, &[v, Value::Num(index)])?;
        index += 1.0;
        out = f(vm, v, r);
        Ok(out.is_none())
    })?;
    Ok(out)
}
fn every(vm: &mut Vm, c: &Call) -> Res {
    let r = go_through(vm, c, |vm, _, r| {
        (!vm.truthy(r)).then_some(Value::Undefined)
    })?;
    Ok(Value::Bool(r.is_none()))
}
fn some(vm: &mut Vm, c: &Call) -> Res {
    let r = go_through(vm, c, |vm, _, r| vm.truthy(r).then_some(Value::Undefined))?;
    Ok(Value::Bool(r.is_some()))
}
fn find(vm: &mut Vm, c: &Call) -> Res {
    let r = go_through(vm, c, |vm, v, r| vm.truthy(r).then_some(v))?;
    Ok(r.unwrap_or(Value::Undefined))
}
fn for_each(vm: &mut Vm, c: &Call) -> Res {
    let mut failed = Ok(());
    go_through(vm, c, |vm, _, r| {
        failed = vm.drop_value(r);
        failed.is_err().then_some(Value::Undefined)
    })?;
    failed.map(|()| Value::Undefined)
}
fn reduce(vm: &mut Vm, c: &Call) -> Res {
    let (i, f) = function_arg(vm, c)?;
    // The value so far stays in an array, where the collector finds it.
    let place = vm.new_array(vec![]);
    let mut index = 0.0;
    let mut now = if c.argc > 1 {
        c.arg(vm, 1)
    } else {
        index = 1.0;
        match vm.next_of(&i)? {
            Some(v) => v,
            None => return vm.type_error("an iterator without values has no first one"),
        }
    };
    vm.push_elem(Value::Obj(place), now);
    vm.iterate_from(&i, &mut |vm, v| {
        now = vm.call(f, Value::Undefined, &[now, v, Value::Num(index)])?;
        vm.heap.m(place).elems[0] = now;
        index += 1.0;
        Ok(true)
    })?;
    Ok(now)
}
fn to_array(vm: &mut Vm, c: &Call) -> Res {
    let this = this_object(vm, c)?;
    let i = vm.direct_iterator(this)?;
    let out = Value::Obj(vm.new_array(vec![]));
    vm.iterate_from(&i, &mut |vm, v| {
        vm.push_elem(out, v);
        Ok(true)
    })?;
    Ok(out)
}
