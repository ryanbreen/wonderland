//! Errors (section 20.5).
use super::*;
use crate::string::Builder;

pub fn install(vm: &mut Vm) {
    vm.global_class(
        P::Error,
        ctor!("Error", 1, new_error),
        defs![def("isError", 1, is_error)],
        defs![def("toString", 0, to_string)],
    );
    static NATIVE: [Def; 6] = [
        constructor("EvalError", 1, new_eval),
        constructor("RangeError", 1, new_range),
        constructor("ReferenceError", 1, new_reference),
        constructor("SyntaxError", 1, new_syntax),
        constructor("TypeError", 1, new_type),
        constructor("URIError", 1, new_uri),
    ];
    static AGGREGATE: Def = constructor("AggregateError", 2, new_aggregate);
    let kinds = [
        P::EvalError,
        P::RangeError,
        P::ReferenceError,
        P::SyntaxError,
        P::TypeError,
        P::URIError,
    ];
    for (p, def) in kinds.into_iter().zip(&NATIVE) {
        vm.global_class(p, def, &[], &[]);
    }
    vm.global_class(P::AggregateError, &AGGREGATE, &[], &[]);
    for p in kinds.into_iter().chain([P::Error, P::AggregateError]) {
        let proto = vm.proto(p);
        let name = vm.text(p.name());
        vm.constant(proto, "name", name, WC);
        vm.constant(proto, "message", Value::Str(names::empty), WC);
    }
}

fn make(vm: &mut Vm, c: &Call, p: P, first: usize) -> Res<ObjId> {
    let proto = vm.proto_for(c, p)?;
    let o = vm.alloc_with(proto, Kind::Error);
    let message = c.arg(vm, first);
    let mut text = String::new();
    if !message.is_undefined() {
        let s = vm.to_string(message)?;
        text = vm.heap.str(s).to_text();
        vm.heap
            .add_prop(o, Key::Str(names::message), Value::Str(s), WC);
    }
    if let Value::Obj(options) = c.arg(vm, first + 1) {
        let cause = Key::Str(names::cause);
        if vm.has(options, cause)? {
            let v = vm.get(options, cause)?;
            vm.heap.add_prop(o, cause, v, WC);
        }
    }
    let name = match vm.get(o, Key::Str(names::name)) {
        Ok(Value::Str(s)) => vm.heap.str(s).to_text(),
        _ => p.name().to_owned(),
    };
    // The place is that of the code that made the error, and not of the constructor.
    vm.add_stack(o, &name, &text, None);
    Ok(o)
}
fn new_error(vm: &mut Vm, c: &Call) -> Res {
    make(vm, c, P::Error, 0).map(Value::Obj)
}
fn new_eval(vm: &mut Vm, c: &Call) -> Res {
    make(vm, c, P::EvalError, 0).map(Value::Obj)
}
fn new_range(vm: &mut Vm, c: &Call) -> Res {
    make(vm, c, P::RangeError, 0).map(Value::Obj)
}
fn new_reference(vm: &mut Vm, c: &Call) -> Res {
    make(vm, c, P::ReferenceError, 0).map(Value::Obj)
}
fn new_syntax(vm: &mut Vm, c: &Call) -> Res {
    make(vm, c, P::SyntaxError, 0).map(Value::Obj)
}
fn new_type(vm: &mut Vm, c: &Call) -> Res {
    make(vm, c, P::TypeError, 0).map(Value::Obj)
}
fn new_uri(vm: &mut Vm, c: &Call) -> Res {
    make(vm, c, P::URIError, 0).map(Value::Obj)
}
fn new_aggregate(vm: &mut Vm, c: &Call) -> Res {
    let o = make(vm, c, P::AggregateError, 1)?;
    let list = vm.collect_values(c.arg(vm, 0))?;
    let list = Value::Obj(vm.new_array(list));
    vm.heap.add_prop(o, Key::Str(names::errors), list, WC);
    Ok(Value::Obj(o))
}
fn is_error(vm: &mut Vm, c: &Call) -> Res {
    let kind = c.arg(vm, 0).obj().map(|o| &vm.heap.o(o).kind);
    Ok(Value::Bool(matches!(kind, Some(Kind::Error))))
}
fn to_string(vm: &mut Vm, c: &Call) -> Res {
    let Value::Obj(o) = c.this else {
        return vm.type_error("this is no object");
    };
    let name = match vm.get(o, Key::Str(names::name))? {
        Value::Undefined => "Error".into(),
        v => vm.to_str(v)?,
    };
    let message = match vm.get(o, Key::Str(names::message))? {
        Value::Undefined => "".into(),
        v => vm.to_str(v)?,
    };
    let mut out = Builder::new();
    out.push(&name);
    if !name.is_empty() && !message.is_empty() {
        out.text(": ");
    }
    out.push(&message);
    Ok(vm.text(out.finish()))
}
