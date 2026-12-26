//! Iterators (section 7.4), and the names that `for` with `in` goes through.
use crate::{
    builtins::{sym, P},
    heap::*,
    kinds::*,
    names,
    value::*,
    vm::Vm,
};
use std::collections::HashSet;

impl Vm {
    /// An array whose iterator nobody changed, so that its elements can be read directly.
    pub(crate) fn plain_iterable(&mut self, v: Value) -> Option<ObjId> {
        let Value::Obj(o) = v else { return None };
        if !matches!(self.heap.o(o).kind, Kind::Array { .. }) {
            return None;
        }
        let iterator = Key::Sym(self.sym(sym::iterator));
        let array = self.proto(P::Array);
        if self.heap.proto(o) != array || self.heap.find(self.heap.o(o).shape, iterator).is_some() {
            return None;
        }
        let values = Value::Obj(self.here().array_values);
        let next = Value::Obj(self.here().nexts[0]);
        let same = |found: Option<(Value, u8)>, wanted: Value| {
            found.is_some_and(|(v, _)| v.obj() == wanted.obj())
        };
        let step = self.proto(P::ArrayIterator);
        let plain = same(self.own_raw(array, iterator), values)
            && same(self.own_raw(step, Key::Str(names::next)), next);
        (plain && self.is_simple_array(o)).then_some(o)
    }
    /// Get the iterator of a value into three places of the stack.
    pub(crate) fn open_iter(&mut self, at: usize, v: Value) -> Res<()> {
        if self.plain_iterable(v).is_some() {
            self.stack[at] = v;
            self.stack[at + 1] = Value::Empty;
            self.stack[at + 2] = Value::Num(0.0);
            return Ok(());
        }
        let i = self.iterator(v)?;
        self.stack[at] = i.object;
        self.stack[at + 1] = i.next;
        self.stack[at + 2] = Value::Bool(false);
        Ok(())
    }
    /// The next value of the iterator there, or None at its end.
    pub(crate) fn iter_next(&mut self, at: usize) -> Res<Option<Value>> {
        if let (Value::Empty, Value::Num(i), Value::Obj(o)) =
            (self.stack[at + 1], self.stack[at + 2], self.stack[at])
        {
            let object = self.heap.o(o);
            if let Some(v) = object.elems.get(i as usize).filter(|v| !v.is_empty()) {
                self.stack[at + 2] = Value::Num(i + 1.0);
                return Ok(Some(*v));
            }
            let len = match object.kind {
                Kind::Array { len, .. } => len,
                _ => 0,
            };
            if i >= f64::from(len) {
                self.stack[at + 2] = Value::Bool(true);
                return Ok(None);
            }
            self.stack[at + 2] = Value::Num(i + 1.0);
            return self.get(o, Key::Idx(i as u32)).map(Some);
        }
        let i = Iter {
            object: self.stack[at],
            next: self.stack[at + 1],
        };
        // An iterator that throws is done, and is not closed.
        self.stack[at + 2] = Value::Bool(true);
        let v = self.next_of(&i)?;
        if v.is_some() {
            self.stack[at + 2] = Value::Bool(false);
        }
        Ok(v)
    }
    /// Close the iterator there, unless it is done. If it is `quiet`, its own errors do not
    /// count.
    pub(crate) fn close_iter_at(&mut self, at: usize, quiet: bool) -> Res<()> {
        if self.stack[at + 1].is_empty() || matches!(self.stack[at + 2], Value::Bool(true)) {
            return Ok(());
        }
        self.stack[at + 2] = Value::Bool(true);
        let object = self.stack[at];
        match self.close(object) {
            Err(e) if quiet && !e.is_empty() => Ok(()),
            r => r,
        }
    }
    /// Call `return`, if there is one.
    pub(crate) fn close(&mut self, object: Value) -> Res<()> {
        if let Some(f) = self.method(object, Key::Str(names::r#return))? {
            let r = self.call(f, object, &[])?;
            if !r.is_object() {
                return self.type_error("the result of return is no object");
            }
        }
        Ok(())
    }
    /// Close an iterator because of an error, and hand the error on.
    pub(crate) fn close_with<T>(&mut self, object: Value, e: Value) -> Res<T> {
        let mark = self.heap.temps.len();
        self.heap.temps.push(e);
        if !e.is_empty() {
            if let Err(Value::Empty) = self.close(object) {
                return Err(Value::Empty);
            }
        }
        self.heap.temps.truncate(mark + 1);
        Err(e)
    }
    pub(crate) fn iterator(&mut self, v: Value) -> Res<Iter> {
        let key = Key::Sym(self.sym(sym::iterator));
        match self.method(v, key)? {
            Some(f) => self.iterator_from(v, f),
            None => self.type_error("this cannot be iterated over"),
        }
    }
    pub(crate) fn iterator_from(&mut self, v: Value, method: Value) -> Res<Iter> {
        let object = self.call(method, v, &[])?;
        if !object.is_object() {
            return self.type_error("the iterator is no object");
        }
        self.direct_iterator(object)
    }
    /// An object that is an iterator itself.
    pub(crate) fn direct_iterator(&mut self, object: Value) -> Res<Iter> {
        let next = self.get_of(object, Key::Str(names::next))?;
        Ok(Iter { object, next })
    }
    pub(crate) fn async_iterator(&mut self, v: Value) -> Res<Iter> {
        let key = Key::Sym(self.sym(sym::asyncIterator));
        if let Some(f) = self.method(v, key)? {
            return self.iterator_from(v, f);
        }
        let from = self.iterator(v)?;
        Ok(self.async_from_sync(from))
    }
    pub(crate) fn async_from_sync(&mut self, from: Iter) -> Iter {
        let o = self.alloc(P::AsyncFromSync, Kind::AsyncFromSync(Box::new(from)));
        let next = self
            .own_plain(self.proto(P::AsyncFromSync), Key::Str(names::next))
            .map_or(Value::Undefined, |v| v.0);
        Iter {
            object: Value::Obj(o),
            next,
        }
    }
    /// The next value, or None at the end.
    pub(crate) fn next_of(&mut self, i: &Iter) -> Res<Option<Value>> {
        if let (Value::Obj(next), Value::Obj(o)) = (i.next, i.object) {
            // The library's own iterators need no object for each result.
            if let Some(r) = self.quick_step(next, o) {
                return r;
            }
        }
        let r = self.call(i.next, i.object, &[])?;
        self.open_result(r)
    }
    /// Go one step on without a look at the value. The result says whether there was one.
    pub(crate) fn skip_of(&mut self, i: &Iter) -> Res<bool> {
        if let (Value::Obj(next), Value::Obj(o)) = (i.next, i.object) {
            if let Some(r) = self.quick_step(next, o) {
                return r.map(|v| v.is_some());
            }
        }
        let Value::Obj(r) = self.call(i.next, i.object, &[])? else {
            return self.type_error("the result of an iterator is no object");
        };
        let done = self.get(r, Key::Str(names::done))?;
        Ok(!self.truthy(done))
    }
    /// The value in a result, or None if it says that the iterator is done.
    pub(crate) fn open_result(&mut self, r: Value) -> Res<Option<Value>> {
        let Value::Obj(o) = r else {
            return self.type_error("the result of an iterator is no object");
        };
        let done = self.get(o, Key::Str(names::done))?;
        if self.truthy(done) {
            return Ok(None);
        }
        self.get(o, Key::Str(names::value)).map(Some)
    }
    pub(crate) fn result(&mut self, value: Value, done: bool) -> Value {
        let o = self.new_object();
        self.heap.add_prop(o, Key::Str(names::value), value, WEC);
        self.heap
            .add_prop(o, Key::Str(names::done), Value::Bool(done), WEC);
        Value::Obj(o)
    }
    /// Go through a value. The function says whether to go on, and the iterator is closed if
    /// it stops or fails.
    pub(crate) fn iterate(
        &mut self,
        v: Value,
        mut f: impl FnMut(&mut Vm, Value) -> Res<bool>,
    ) -> Res<()> {
        let i = self.iterator(v)?;
        self.iterate_from(&i, &mut f)
    }
    pub(crate) fn iterate_from(
        &mut self,
        i: &Iter,
        f: &mut dyn FnMut(&mut Vm, Value) -> Res<bool>,
    ) -> Res<()> {
        self.heap.temps.extend([i.object, i.next]);
        let mark = self.heap.temps.len();
        while let Some(v) = self.next_of(i)? {
            self.heap.temps.push(v);
            // An iterator of the library may never end, and call nothing.
            match self.turn().and_then(|()| f(self, v)) {
                Ok(true) => {}
                Ok(false) => return self.close(i.object),
                Err(e) => return self.close_with(i.object, e),
            }
            self.heap.temps.truncate(mark);
        }
        Ok(())
    }
    /// All values, for which the collector may still run: they stay in `temps`.
    pub(crate) fn collect_values(&mut self, v: Value) -> Res<Vec<Value>> {
        let all = self.new_array(vec![]);
        self.push_all(Value::Obj(all), v)?;
        Ok(self.heap.o(all).elems.clone())
    }

    // The names of an object and its prototypes.

    pub(crate) fn new_for_in(&mut self, v: Value) -> Res {
        let mut state = ForIn {
            object: ObjId::NONE,
            keys: vec![],
            at: 0,
            seen: HashSet::new(),
        };
        if !v.is_nullish() {
            state.object = self.to_object(v)?;
            state.keys = self.own_keys(state.object)?;
        }
        Ok(Value::Obj(
            self.alloc(P::Object, Kind::ForIn(Box::new(state))),
        ))
    }
    pub(crate) fn for_in_next(&mut self, it: Value) -> Res<Option<Value>> {
        let Value::Obj(it) = it else { return Ok(None) };
        loop {
            let Kind::ForIn(state) = &mut self.heap.m(it).kind else {
                return Ok(None);
            };
            if state.object == ObjId::NONE {
                return Ok(None);
            }
            let object = state.object;
            if let Some(key) = state.keys.get(state.at).copied() {
                state.at += 1;
                if matches!(key, Key::Sym(_)) || state.seen.contains(&key) {
                    continue;
                }
                match self.get_own(object, key)? {
                    Some(p) if p.attrs & E != 0 => return Ok(Some(self.key_value(key))),
                    _ => continue,
                }
            }
            // The names so far hide those of the prototype, if any of those would show.
            let next = self.get_proto(object)?;
            let mut keys = vec![];
            if let Some(next) = next {
                keys = self.own_keys(next)?;
                let mut shows = false;
                for key in &keys {
                    shows |= self.own_plain(next, *key).is_none_or(|p| p.1 & E != 0);
                }
                if !shows {
                    // Its names could still hide those further up.
                    let further = self.heap.proto(next) != ObjId::NONE;
                    if !further {
                        keys.clear();
                    }
                }
            }
            let Kind::ForIn(state) = &mut self.heap.m(it).kind else {
                return Ok(None);
            };
            let old = std::mem::replace(&mut state.keys, keys);
            if !state.keys.is_empty() {
                state.seen.extend(old);
            }
            state.object = next.unwrap_or(ObjId::NONE);
            state.at = 0;
        }
    }
}
