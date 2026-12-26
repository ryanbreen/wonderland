//! `Reflect` and `Proxy` (sections 28.1 and 28.2). What a proxy does is in `crate::proxy`.
use super::*;

pub fn install(vm: &mut Vm) {
    vm.namespace_object(
        "Reflect",
        defs![
            def("apply", 3, apply),
            def("construct", 2, construct),
            def("defineProperty", 3, define_property),
            def("deleteProperty", 2, delete_property),
            def("get", 2, get),
            def("getOwnPropertyDescriptor", 2, get_descriptor),
            def("getPrototypeOf", 1, get_prototype),
            def("has", 2, has),
            def("isExtensible", 1, is_extensible),
            def("ownKeys", 1, own_keys),
            def("preventExtensions", 1, prevent_extensions),
            def("set", 3, set),
            def("setPrototypeOf", 2, set_prototype),
        ],
    );
    // It is a constructor, but its objects have no prototype of their own.
    static PROXY: Def = constructor("Proxy", 2, new_proxy);
    let f = vm.native(&PROXY);
    vm.functions(f, defs![def("revocable", 2, revocable)]);
    let global = vm.global();
    vm.constant(global, "Proxy", Value::Obj(f), WC);
}

fn target(vm: &mut Vm, c: &Call) -> Res<ObjId> {
    match c.arg(vm, 0) {
        Value::Obj(o) => Ok(o),
        _ => vm.type_error("the functions of Reflect need an object"),
    }
}
fn with_key(vm: &mut Vm, c: &Call) -> Res<(ObjId, Key)> {
    let o = target(vm, c)?;
    Ok((o, vm.to_key(c.arg(vm, 1))?))
}
fn apply(vm: &mut Vm, c: &Call) -> Res {
    let f = c.arg(vm, 0);
    if !vm.is_callable(f) {
        return vm.type_error("Reflect.apply needs a function");
    }
    let args = vm.list_from(c.arg(vm, 2))?;
    vm.call(f, c.arg(vm, 1), &args)
}
fn construct(vm: &mut Vm, c: &Call) -> Res {
    let f = c.arg(vm, 0);
    let new_target = if c.argc > 2 { c.arg(vm, 2) } else { f };
    let (Value::Obj(o), Value::Obj(new)) = (f, new_target) else {
        return vm.type_error("Reflect.construct needs a constructor");
    };
    if !vm.is_constructor(f) || !vm.is_constructor(new_target) {
        return vm.type_error("Reflect.construct needs a constructor");
    }
    let args = vm.list_from(c.arg(vm, 1))?;
    vm.construct(o, &args, new).map(Value::Obj)
}
fn define_property(vm: &mut Vm, c: &Call) -> Res {
    let (o, key) = with_key(vm, c)?;
    let d = vm.to_desc(c.arg(vm, 2))?;
    vm.define_own(o, key, &d).map(Value::Bool)
}
fn delete_property(vm: &mut Vm, c: &Call) -> Res {
    let (o, key) = with_key(vm, c)?;
    vm.delete(o, key).map(Value::Bool)
}
fn get(vm: &mut Vm, c: &Call) -> Res {
    let (o, key) = with_key(vm, c)?;
    let receiver = if c.argc > 2 {
        c.arg(vm, 2)
    } else {
        Value::Obj(o)
    };
    vm.get_with(o, key, receiver)
}
fn set(vm: &mut Vm, c: &Call) -> Res {
    let (o, key) = with_key(vm, c)?;
    let receiver = if c.argc > 3 {
        c.arg(vm, 3)
    } else {
        Value::Obj(o)
    };
    vm.set_with(o, key, c.arg(vm, 2), receiver).map(Value::Bool)
}
fn get_descriptor(vm: &mut Vm, c: &Call) -> Res {
    let (o, key) = with_key(vm, c)?;
    Ok(match vm.get_own(o, key)? {
        Some(p) => vm.from_desc(&p.desc()),
        None => Value::Undefined,
    })
}
fn get_prototype(vm: &mut Vm, c: &Call) -> Res {
    let o = target(vm, c)?;
    Ok(vm.get_proto(o)?.map_or(Value::Null, Value::Obj))
}
fn set_prototype(vm: &mut Vm, c: &Call) -> Res {
    let o = target(vm, c)?;
    let proto = match c.arg(vm, 1) {
        Value::Obj(o) => Some(o),
        Value::Null => None,
        _ => return vm.type_error("a prototype is an object or null"),
    };
    vm.set_proto(o, proto).map(Value::Bool)
}
fn has(vm: &mut Vm, c: &Call) -> Res {
    let (o, key) = with_key(vm, c)?;
    vm.has(o, key).map(Value::Bool)
}
fn is_extensible(vm: &mut Vm, c: &Call) -> Res {
    let o = target(vm, c)?;
    vm.is_extensible(o).map(Value::Bool)
}
fn prevent_extensions(vm: &mut Vm, c: &Call) -> Res {
    let o = target(vm, c)?;
    vm.prevent_extensions(o).map(Value::Bool)
}
fn own_keys(vm: &mut Vm, c: &Call) -> Res {
    let o = target(vm, c)?;
    let keys = vm.own_keys(o)?;
    vm.list_of_keys(keys)
}

fn make_proxy(vm: &mut Vm, c: &Call) -> Res<ObjId> {
    let (target, handler) = (c.arg(vm, 0), c.arg(vm, 1));
    if !target.is_object() || !handler.is_object() {
        return vm.type_error("a proxy needs an object and a handler");
    }
    let p = Proxy {
        target,
        handler,
        callable: vm.is_callable(target),
        constructor: vm.is_constructor(target),
    };
    let o = vm.alloc_with(ObjId::NONE, Kind::Proxy(Box::new(p)));
    // What a place in the program remembers of plain objects must not fit a proxy.
    vm.heap.own_shape(o);
    Ok(o)
}
fn new_proxy(vm: &mut Vm, c: &Call) -> Res {
    if !c.is_new() {
        return vm.type_error("Proxy needs new");
    }
    make_proxy(vm, c).map(Value::Obj)
}
fn revocable(vm: &mut Vm, c: &Call) -> Res {
    let p = Value::Obj(make_proxy(vm, c)?);
    let f = Value::Obj(vm.closure(revoke, 0, vec![p]));
    let o = vm.new_object();
    vm.create(o, Key::Str(names::proxy), p)?;
    vm.create(o, Key::Str(names::revoke), f)?;
    Ok(Value::Obj(o))
}
fn revoke(vm: &mut Vm, c: &Call) -> Res {
    if let Value::Obj(p) = vm.held(c, 0) {
        if let Kind::Proxy(p) = &mut vm.heap.m(p).kind {
            (p.target, p.handler) = (Value::Null, Value::Null);
        }
    }
    vm.hold(c, 0, Value::Undefined);
    Ok(Value::Undefined)
}
