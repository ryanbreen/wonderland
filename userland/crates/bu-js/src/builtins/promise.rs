//! `Promise` (section 27.2). The promises themselves are in `crate::promise`.
use super::*;
use crate::{code::ErrorKind, promise::Capability};

pub fn install(vm: &mut Vm) {
    vm.global_class(
        P::Promise,
        ctor!("Promise", 1, new_promise),
        defs![
            def("all", 1, all),
            def("allSettled", 1, all_settled),
            def("any", 1, any),
            def("race", 1, race),
            def("reject", 1, reject),
            def("resolve", 1, resolve),
            def("try", 1, r#try),
            def("withResolvers", 0, with_resolvers),
            SPECIES,
        ],
        defs![
            def("catch", 1, catch),
            def("finally", 1, finally),
            def("then", 2, then),
        ],
    );
    let proto = vm.proto(P::Promise);
    vm.tag(proto, "Promise");
}

impl Vm {
    /// The constructor for objects that come from this one (section 7.3.22).
    pub(crate) fn species_ctor(&mut self, o: ObjId, or: P) -> Res {
        let default = Value::Obj(self.ctor(or));
        let c = match self.get(o, Key::Str(names::constructor))? {
            Value::Undefined => return Ok(default),
            Value::Obj(c) => c,
            _ => return self.type_error("the constructor of the object is no object"),
        };
        match self.get(c, Key::Sym(self.sym(sym::species)))? {
            Value::Undefined | Value::Null => Ok(default),
            s if self.is_constructor(s) => Ok(s),
            _ => self.type_error("the species of the object is no constructor"),
        }
    }
}

fn new_promise(vm: &mut Vm, c: &Call) -> Res {
    if !c.is_new() {
        return vm.type_error("Promise() needs new: write new Promise()");
    }
    let f = c.arg(vm, 0);
    if !vm.is_callable(f) {
        return vm.type_error("a promise needs a function");
    }
    let proto = vm.proto_for(c, P::Promise)?;
    let p = vm.promise_with(proto);
    let r = vm.resolving(p);
    match vm.call(f, Value::Undefined, &[r.resolve, r.reject]) {
        Err(e) if !e.is_empty() => vm.call(r.reject, Value::Undefined, &[e])?,
        r => r?,
    };
    Ok(Value::Obj(p))
}
fn needs_object(vm: &mut Vm, c: &Call) -> Res<Value> {
    if !c.this.is_object() {
        return vm.type_error("this is no constructor of promises");
    }
    Ok(c.this)
}
fn resolve(vm: &mut Vm, c: &Call) -> Res {
    let ctor = needs_object(vm, c)?;
    vm.promise_of(ctor, c.arg(vm, 0))
}
fn reject(vm: &mut Vm, c: &Call) -> Res {
    let r = vm.capability(c.this)?;
    vm.finish(&r, Err(c.arg(vm, 0)))?;
    Ok(r.promise)
}
fn r#try(vm: &mut Vm, c: &Call) -> Res {
    let ctor = needs_object(vm, c)?;
    let cap = vm.capability(ctor)?;
    let args = c.args(vm);
    let r = vm.call(
        c.arg(vm, 0),
        Value::Undefined,
        args.get(1..).unwrap_or_default(),
    );
    vm.finish(&cap, r)?;
    Ok(cap.promise)
}
fn with_resolvers(vm: &mut Vm, c: &Call) -> Res {
    let r = vm.open_capability(c.this)?;
    let o = vm.new_object();
    vm.create(o, Key::Str(names::promise), r.promise)?;
    vm.create(o, Key::Str(names::resolve), r.resolve)?;
    vm.create(o, Key::Str(names::reject), r.reject)?;
    Ok(Value::Obj(o))
}

fn then(vm: &mut Vm, c: &Call) -> Res {
    let Some(p) = vm.is_promise(c.this) else {
        return vm.type_error("this is no promise");
    };
    let ctor = vm.species_ctor(p, P::Promise)?;
    let r = vm.capability(ctor)?;
    let f = |vm: &Vm, i| Some(c.arg(vm, i)).filter(|f| vm.is_callable(*f));
    let reaction = Reaction::Then {
        promise: r.promise,
        resolve: r.resolve,
        reject: r.reject,
        done: f(vm, 0).unwrap_or(Value::Undefined),
        failed: f(vm, 1).unwrap_or(Value::Undefined),
    };
    vm.when_settled(p, reaction);
    Ok(r.promise)
}
fn catch(vm: &mut Vm, c: &Call) -> Res {
    call_then(vm, c.this, &[Value::Undefined, c.arg(vm, 0)])
}
fn call_then(vm: &mut Vm, p: Value, args: &[Value]) -> Res {
    let f = vm.get_of(p, Key::Str(names::then))?;
    vm.call(f, p, args)
}
fn finally(vm: &mut Vm, c: &Call) -> Res {
    let Value::Obj(p) = c.this else {
        return vm.type_error("this is no promise");
    };
    let ctor = vm.species_ctor(p, P::Promise)?;
    let f = c.arg(vm, 0);
    if !vm.is_callable(f) {
        return call_then(vm, c.this, &[f, f]);
    }
    let done = vm.closure(finally_done, 1, vec![f, ctor, Value::Bool(false)]);
    let failed = vm.closure(finally_done, 1, vec![f, ctor, Value::Bool(true)]);
    call_then(vm, c.this, &[Value::Obj(done), Value::Obj(failed)])
}
/// Call the function, wait for what it gives, and go on as before.
fn finally_done(vm: &mut Vm, c: &Call) -> Res {
    let r = vm.call(vm.held(c, 0), Value::Undefined, &[])?;
    let p = vm.promise_of(vm.held(c, 1), r)?;
    let f = if vm.truthy(vm.held(c, 2)) {
        throw_held
    } else {
        give_held
    };
    let f = vm.closure(f, 0, vec![c.arg(vm, 0)]);
    call_then(vm, p, &[Value::Obj(f)])
}
fn throw_held(vm: &mut Vm, c: &Call) -> Res {
    Err(vm.held(c, 0))
}
fn give_held(vm: &mut Vm, c: &Call) -> Res {
    Ok(vm.held(c, 0))
}

// Many promises at once.

#[derive(Clone, Copy, PartialEq)]
enum How {
    All,
    Settled,
    Any,
}
/// Call `then` of the promise for each value, with functions that `part` makes.
fn each(vm: &mut Vm, c: &Call, mut part: impl FnMut(&mut Vm, usize) -> [Value; 2]) -> Res<usize> {
    let Value::Obj(ctor) = c.this else {
        return vm.type_error("this is no constructor of promises");
    };
    let f = vm.get(ctor, Key::Str(names::resolve))?;
    if !vm.is_callable(f) {
        return vm.type_error("the constructor of promises has no function resolve");
    }
    vm.hold_value(f);

    let mut i = 0;
    vm.iterate(c.arg(vm, 0), |vm, v| {
        let p = vm.call(f, Value::Obj(ctor), &[v])?;
        let parts = part(vm, i);
        i += 1;
        call_then(vm, p, &parts)?;
        Ok(true)
    })?;
    Ok(i)
}
/// Reject the promise if its making failed.
fn end(vm: &mut Vm, cap: &Capability, r: Res) -> Res {
    if let Err(e) = r {
        if e.is_empty() {
            return Err(e);
        }
        vm.call(cap.reject, Value::Undefined, &[e])?;
    }
    Ok(cap.promise)
}
fn race(vm: &mut Vm, c: &Call) -> Res {
    let cap = vm.open_capability(c.this)?;
    let r = each(vm, c, |_, _| [cap.resolve, cap.reject]);
    end(vm, &cap, r.map(|_| Value::Undefined))
}
fn all(vm: &mut Vm, c: &Call) -> Res {
    gather(vm, c, How::All)
}
fn all_settled(vm: &mut Vm, c: &Call) -> Res {
    gather(vm, c, How::Settled)
}
fn any(vm: &mut Vm, c: &Call) -> Res {
    gather(vm, c, How::Any)
}
fn gather(vm: &mut Vm, c: &Call, how: How) -> Res {
    let cap = vm.open_capability(c.this)?;
    // The results, how many are not there yet, and the function for the end.
    let list = vm.new_array(vec![]);
    let last = if how == How::Any {
        cap.reject
    } else {
        cap.resolve
    };
    let state = Value::Obj(vm.new_array(vec![Value::Obj(list), Value::Num(1.0), last]));
    let r = each(vm, c, |vm, i| {
        vm.push_elem(Value::Obj(list), Value::Undefined);
        count(vm, state, 1.0);
        // The first call of either function is the one that counts.
        let flag = Value::Obj(vm.alloc(P::Object, Kind::Boolean(false)));
        let data = vec![state, Value::from(i), flag];
        let mut closure = |f| Value::Obj(vm.closure(f, 1, data.clone()));
        match how {
            How::All => [closure(all_done), cap.reject],
            How::Settled => [closure(settled_done), closure(settled_failed)],
            How::Any => [cap.resolve, closure(any_failed)],
        }
    });
    let r = match r {
        Ok(_) => finish_one(vm, state, how),
        Err(e) => Err(e),
    };
    end(vm, &cap, r)
}
fn count(vm: &mut Vm, state: Value, by: f64) -> f64 {
    let place = state.obj().and_then(|o| vm.heap.m(o).elems.get_mut(1));
    match place {
        Some(Value::Num(n)) => {
            *n += by;
            *n
        }
        _ => f64::NAN,
    }
}
/// One is done. If it was the last, so is the whole.
fn finish_one(vm: &mut Vm, state: Value, how: How) -> Res {
    if count(vm, state, -1.0) != 0.0 {
        return Ok(Value::Undefined);
    }
    let Value::Obj(o) = state else {
        return Ok(Value::Undefined);
    };
    let (list, f) = (vm.heap.o(o).elems[0], vm.heap.o(o).elems[2]);
    // The program gets an array that nothing here changes any more.
    let mut v = list;
    if how == How::Any {
        v = vm.error(ErrorKind::Aggregate, "every promise was rejected");
        if let Value::Obj(e) = v {
            vm.heap.add_prop(e, Key::Str(names::errors), list, WC);
        }
    }
    vm.call(f, Value::Undefined, &[v])
}
fn one_done(vm: &mut Vm, c: &Call, how: How, make: fn(&mut Vm, Value) -> Value) -> Res {
    if let Value::Obj(flag) = vm.held(c, 2) {
        if let Kind::Boolean(called) = &mut vm.heap.m(flag).kind {
            if std::mem::replace(called, true) {
                return Ok(Value::Undefined);
            }
        }
    }
    let (state, i) = (vm.held(c, 0), vm.held(c, 1));
    let v = make(vm, c.arg(vm, 0));
    if let (Value::Obj(state), Value::Num(i)) = (state, i) {
        if let Value::Obj(list) = vm.heap.o(state).elems[0] {
            vm.heap.m(list).elems[i as usize] = v;
        }
    }
    finish_one(vm, state, how)
}
fn all_done(vm: &mut Vm, c: &Call) -> Res {
    one_done(vm, c, How::All, |_, v| v)
}
fn any_failed(vm: &mut Vm, c: &Call) -> Res {
    one_done(vm, c, How::Any, |_, v| v)
}
fn report(vm: &mut Vm, status: StrId, name: StrId, v: Value) -> Value {
    let o = vm.new_object();
    vm.heap
        .add_prop(o, Key::Str(names::status), Value::Str(status), WEC);
    vm.heap.add_prop(o, Key::Str(name), v, WEC);
    Value::Obj(o)
}
fn settled_done(vm: &mut Vm, c: &Call) -> Res {
    one_done(vm, c, How::Settled, |vm, v| {
        report(vm, names::fulfilled, names::value, v)
    })
}
fn settled_failed(vm: &mut Vm, c: &Call) -> Res {
    one_done(vm, c, How::Settled, |vm, v| {
        report(vm, names::rejected, names::reason, v)
    })
}
