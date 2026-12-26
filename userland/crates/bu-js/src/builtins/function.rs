//! `Function`, and the constructors of the other kinds of functions (sections 20.2, 27.3,
//! 27.4, and 27.7).
use super::*;
use crate::{
    object::Desc,
    string::{Builder, JsStr},
};

pub fn install(vm: &mut Vm) {
    vm.global_class(
        P::Function,
        ctor!("Function", 1, new_function),
        &[],
        defs![
            def("apply", 2, apply),
            def("bind", 1, bind),
            def("call", 1, call),
            def("toString", 0, to_string),
        ],
    );
    let proto = vm.proto(P::Function);
    let f = Value::Obj(vm.native(&HAS_INSTANCE));
    vm.constant(proto, "@@hasInstance", f, 0);

    let thrower = vm.native(&THROWER);
    vm.settle(thrower);
    let done = vm.set_integrity(thrower, true);
    debug_assert!(done.is_ok());
    let realm = vm.realm as usize;
    vm.realms[realm].thrower = thrower;
    let desc = Desc {
        get: Some(Value::Obj(thrower)),
        set: Some(Value::Obj(thrower)),
        enumerable: Some(false),
        configurable: Some(true),
        ..Desc::default()
    };
    for name in ["caller", "arguments"] {
        let key = vm.heap.key(name);
        let _ = vm.define_own(proto, key, &desc);
    }

    vm.class(
        P::GeneratorFunction,
        ctor!("GeneratorFunction", 1, new_generator),
        &[],
        &[],
    );
    vm.class(
        P::AsyncFunction,
        ctor!("AsyncFunction", 1, new_async),
        &[],
        &[],
    );
    vm.class(
        P::AsyncGeneratorFunction,
        ctor!("AsyncGeneratorFunction", 1, new_async_generator),
        &[],
        &[],
    );
    // What these make are no constructors, and their prototypes know so.
    let function = Value::Obj(vm.ctor(P::Function));
    let _ = function;
    for (p, made) in [
        (P::GeneratorFunction, Some(P::Generator)),
        (P::AsyncFunction, None),
        (P::AsyncGeneratorFunction, Some(P::AsyncGenerator)),
    ] {
        let proto = vm.proto(p);
        vm.heap.set_attrs(proto, Key::Str(names::constructor), C);
        vm.tag(proto, p.name());
        if let Some(made) = made {
            let object = vm.proto(made);
            vm.heap
                .add_prop(proto, Key::Str(names::prototype), Value::Obj(object), C);
            vm.heap
                .add_prop(object, Key::Str(names::constructor), Value::Obj(proto), C);
        }
    }
}

static HAS_INSTANCE: Def = def("@@hasInstance", 1, has_instance);
static THROWER: Def = def("", 0, thrower);
fn thrower(vm: &mut Vm, _: &Call) -> Res {
    vm.type_error("strict functions do not have caller, callee, or arguments")
}

fn new_function(vm: &mut Vm, c: &Call) -> Res {
    vm.function_from(c, false, false)
}
fn new_generator(vm: &mut Vm, c: &Call) -> Res {
    vm.function_from(c, false, true)
}
fn new_async(vm: &mut Vm, c: &Call) -> Res {
    vm.function_from(c, true, false)
}
fn new_async_generator(vm: &mut Vm, c: &Call) -> Res {
    vm.function_from(c, true, true)
}

impl Vm {
    /// The elements of an object that is like an array.
    pub(crate) fn list_from(&mut self, v: Value) -> Res<Vec<Value>> {
        let Value::Obj(o) = v else {
            return self.type_error("a list of arguments is an object");
        };
        if self.is_simple_array(o) {
            let fill = |v: &Value| if v.is_empty() { Value::Undefined } else { *v };
            let list: Vec<_> = self.heap.o(o).elems.iter().map(fill).collect();
            self.heap.temps.extend_from_slice(&list);
            return Ok(list);
        }
        let len = self.length_of(o)?;
        if len > 500_000.0 {
            return self.range_error("a call has too many arguments");
        }
        let mut list = Vec::with_capacity(len as usize);
        for i in 0..len as u32 {
            let v = self.get(o, Key::Idx(i))?;
            self.hold_value(v);
            list.push(v);
        }
        Ok(list)
    }
}
fn needs_function(vm: &mut Vm, v: Value) -> Res<ObjId> {
    match v {
        Value::Obj(o) if vm.is_callable(v) => Ok(o),
        _ => vm.type_error("this is no function"),
    }
}
fn apply(vm: &mut Vm, c: &Call) -> Res {
    needs_function(vm, c.this)?;
    let list = c.arg(vm, 1);
    let args = if list.is_nullish() {
        vec![]
    } else {
        vm.list_from(list)?
    };
    vm.call(c.this, c.arg(vm, 0), &args)
}
fn call(vm: &mut Vm, c: &Call) -> Res {
    needs_function(vm, c.this)?;
    let args = c.args(vm);
    vm.call(c.this, c.arg(vm, 0), args.get(1..).unwrap_or_default())
}
fn bind(vm: &mut Vm, c: &Call) -> Res {
    let target = needs_function(vm, c.this)?;
    let args = c.args(vm);
    let bound = args.get(1..).unwrap_or_default().to_vec();
    let count = bound.len() as f64;
    let proto = vm.get_proto(target)?.unwrap_or(ObjId::NONE);
    let kind = Kind::Bound(Box::new(Bound {
        target,
        this: c.arg(vm, 0),
        args: bound,
    }));
    let f = vm.alloc_with(proto, kind);
    let is_ctor = vm.is_constructor(c.this);
    let realm = vm.heap.o(target).realm;
    let object = vm.heap.m(f);
    object.realm = realm;
    if is_ctor {
        object.flags |= CONSTRUCTOR;
    }
    let mut len = 0.0;
    if vm.get_own(target, Key::Str(names::length))?.is_some() {
        if let Value::Num(n) = vm.get(target, Key::Str(names::length))? {
            len = if n.is_infinite() {
                n.max(0.0)
            } else {
                (crate::convert::to_integer(n) - count).max(0.0)
            };
        }
    }
    let name = vm.get(target, Key::Str(names::name))?;
    let mut text = Builder::new();
    text.text("bound ");
    if let Value::Str(s) = name {
        text.push(&vm.heap.str(s));
    }
    let name = vm.text(text.finish());
    vm.heap
        .add_prop(f, Key::Str(names::length), Value::Num(len), C);
    vm.heap.add_prop(f, Key::Str(names::name), name, C);
    Ok(Value::Obj(f))
}
fn to_string(vm: &mut Vm, c: &Call) -> Res {
    let o = needs_function(vm, c.this)?;
    let name: String = match &vm.heap.o(o).kind {
        Kind::Func { code, .. } => {
            let text = code.text();
            return Ok(vm.text(text));
        }
        Kind::Method(m) => {
            let text = m.code.text();
            return Ok(vm.text(text));
        }
        Kind::Native(def) => native_name(def.name),
        Kind::Host(f) => vm.heap.peek(f.name),
        _ => String::new(),
    };
    Ok(vm.text(JsStr::from(format!(
        "function {name}() {{ [native code] }}"
    ))))
}
/// The name as the grammar of `NativeFunction` has it.
fn native_name(name: &str) -> String {
    match name.split_once("@@") {
        Some((before, symbol)) => format!("{before}[Symbol.{symbol}]"),
        None => name.to_owned(),
    }
}
fn has_instance(vm: &mut Vm, c: &Call) -> Res {
    vm.has_instance(c.this, c.arg(vm, 0)).map(Value::Bool)
}
