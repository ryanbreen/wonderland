//! `Symbol` and `Boolean` (sections 20.3 and 20.4).
use super::*;
use crate::string::Builder;

pub fn install(vm: &mut Vm) {
    let f = vm.global_class(
        P::Symbol,
        ctor!("Symbol", 0, new_symbol),
        defs![def("for", 1, symbol_for), def("keyFor", 1, key_for)],
        defs![
            def("get description", 0, description),
            def("toString", 0, to_string),
            def("valueOf", 0, value_of),
        ],
    );
    for (i, name) in SYMBOLS.iter().enumerate() {
        let v = Value::Sym(vm.sym(i));
        vm.constant(f, name.trim_start_matches("r#"), v, 0);
    }
    let proto = vm.proto(P::Symbol);
    let f = Value::Obj(vm.native(&TO_PRIMITIVE));
    vm.constant(proto, "@@toPrimitive", f, C);
    vm.tag(proto, "Symbol");
    vm.global_class(
        P::Boolean,
        ctor!("Boolean", 1, new_boolean),
        &[],
        defs![
            def("toString", 0, boolean_text),
            def("valueOf", 0, boolean_value),
        ],
    );
}
static TO_PRIMITIVE: Def = def("@@toPrimitive", 1, value_of);

fn new_symbol(vm: &mut Vm, c: &Call) -> Res {
    if c.is_new() {
        return vm.type_error("Symbol is not a constructor");
    }
    let text = match c.arg(vm, 0) {
        Value::Undefined => None,
        v => Some(vm.to_string(v)?),
    };
    Ok(Value::Sym(vm.heap.symbol(text, false)))
}
fn symbol_for(vm: &mut Vm, c: &Call) -> Res {
    let s = vm.to_string(c.arg(vm, 0))?;
    let text = vm.heap.str(s);
    if let Some(old) = vm.registered.get(&text) {
        return Ok(Value::Sym(*old));
    }
    let new = vm.heap.symbol(Some(s), false);
    vm.heap.syms[new.at()].registered = true;
    vm.registered.insert(text, new);
    Ok(Value::Sym(new))
}
fn key_for(vm: &mut Vm, c: &Call) -> Res {
    let Value::Sym(s) = c.arg(vm, 0) else {
        return vm.type_error("Symbol.keyFor needs a symbol");
    };
    let s = &vm.heap.syms[s.at()];
    Ok(match s.description {
        Some(d) if s.registered => Value::Str(d),
        _ => Value::Undefined,
    })
}
fn this_symbol(vm: &mut Vm, c: &Call) -> Res<SymId> {
    match c.this {
        Value::Sym(s) => return Ok(s),
        Value::Obj(o) => {
            if let Kind::Symbol(s) = vm.heap.o(o).kind {
                return Ok(s);
            }
        }
        _ => {}
    }
    vm.type_error("this is no symbol")
}
fn description(vm: &mut Vm, c: &Call) -> Res {
    let s = this_symbol(vm, c)?;
    let d = vm.heap.syms[s.at()].description;
    Ok(d.map_or(Value::Undefined, Value::Str))
}
fn to_string(vm: &mut Vm, c: &Call) -> Res {
    let s = this_symbol(vm, c)?;
    let mut out = Builder::new();
    out.text("Symbol(");
    if let Some(d) = vm.heap.syms[s.at()].description {
        out.push(&vm.heap.str(d));
    }
    out.text(")");
    Ok(vm.text(out.finish()))
}
fn value_of(vm: &mut Vm, c: &Call) -> Res {
    this_symbol(vm, c).map(Value::Sym)
}

fn new_boolean(vm: &mut Vm, c: &Call) -> Res {
    let b = vm.truthy(c.arg(vm, 0));
    if !c.is_new() {
        return Ok(Value::Bool(b));
    }
    let proto = vm.proto_for(c, P::Boolean)?;
    Ok(Value::Obj(vm.alloc_with(proto, Kind::Boolean(b))))
}
fn this_boolean(vm: &mut Vm, c: &Call) -> Res<bool> {
    match c.this {
        Value::Bool(b) => return Ok(b),
        Value::Obj(o) => {
            if let Kind::Boolean(b) = vm.heap.o(o).kind {
                return Ok(b);
            }
        }
        _ => {}
    }
    vm.type_error("this is no boolean")
}
fn boolean_text(vm: &mut Vm, c: &Call) -> Res {
    let b = this_boolean(vm, c)?;
    vm.to_string(Value::Bool(b)).map(Value::Str)
}
fn boolean_value(vm: &mut Vm, c: &Call) -> Res {
    this_boolean(vm, c).map(Value::Bool)
}
