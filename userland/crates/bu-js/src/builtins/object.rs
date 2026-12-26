//! `Object` (section 20.1).
use super::*;
use crate::object::Desc;

pub fn install(vm: &mut Vm) {
    let global = vm.global();
    let proto = vm.proto(P::Object);
    vm.heap.set_proto(global, proto);
    vm.global_class(
        P::Object,
        ctor!("Object", 1, new_object),
        defs![
            def("assign", 2, assign),
            def("create", 2, create),
            def("defineProperties", 2, define_properties),
            def("defineProperty", 3, define_property),
            def("entries", 1, entries),
            def("freeze", 1, freeze),
            def("fromEntries", 1, from_entries),
            def("getOwnPropertyDescriptor", 2, get_descriptor),
            def("getOwnPropertyDescriptors", 1, get_descriptors),
            def("getOwnPropertyNames", 1, get_names),
            def("getOwnPropertySymbols", 1, get_symbols),
            def("getPrototypeOf", 1, get_prototype),
            def("groupBy", 2, group_by),
            def("hasOwn", 2, has_own),
            def("is", 2, is),
            def("isExtensible", 1, is_extensible),
            def("isFrozen", 1, is_frozen),
            def("isSealed", 1, is_sealed),
            def("keys", 1, keys),
            def("preventExtensions", 1, prevent_extensions),
            def("seal", 1, seal),
            def("setPrototypeOf", 2, set_prototype),
            def("values", 1, values),
        ],
        defs![
            def("hasOwnProperty", 1, has_own_property),
            def("isPrototypeOf", 1, is_prototype_of),
            def("propertyIsEnumerable", 1, is_enumerable),
            def("toLocaleString", 0, to_locale_string),
            def("toString", 0, to_string),
            def("valueOf", 0, value_of),
            def("get __proto__", 0, get_proto),
            def("set __proto__", 1, set_proto),
            def("__defineGetter__", 2, define_getter),
            def("__defineSetter__", 2, define_setter),
            def("__lookupGetter__", 1, lookup_getter),
            def("__lookupSetter__", 1, lookup_setter),
        ],
    );
}

fn new_object(vm: &mut Vm, c: &Call) -> Res {
    if c.is_new() && c.new_target.obj() != Some(c.func) {
        let proto = vm.proto_for(c, P::Object)?;
        return Ok(Value::Obj(vm.alloc_with(proto, Kind::Ordinary)));
    }
    let v = c.arg(vm, 0);
    if v.is_nullish() {
        return Ok(Value::Obj(vm.new_object()));
    }
    vm.to_object(v).map(Value::Obj)
}
fn assign(vm: &mut Vm, c: &Call) -> Res {
    let to = vm.to_object(c.arg(vm, 0))?;
    vm.hold_value(Value::Obj(to));
    for i in 1..c.argc {
        let from = c.arg(vm, i);
        if from.is_nullish() {
            continue;
        }
        let from = vm.to_object(from)?;
        for key in vm.own_keys(from)? {
            vm.turn()?;
            if vm.get_own(from, key)?.is_some_and(|p| p.attrs & E != 0) {
                let v = vm.get(from, key)?;
                vm.put(to, key, v)?;
            }
        }
    }
    Ok(Value::Obj(to))
}
fn create(vm: &mut Vm, c: &Call) -> Res {
    let proto = match c.arg(vm, 0) {
        Value::Obj(o) => o,
        Value::Null => ObjId::NONE,
        _ => return vm.type_error("a prototype is an object or null"),
    };
    let o = vm.alloc_with(proto, Kind::Ordinary);
    let list = c.arg(vm, 1);
    if !list.is_undefined() {
        define_all(vm, o, list)?;
    }
    Ok(Value::Obj(o))
}
fn define_all(vm: &mut Vm, o: ObjId, list: Value) -> Res<()> {
    let list = vm.to_object(list)?;
    let mut found = vec![];
    for key in vm.own_keys(list)? {
        vm.turn()?;
        if vm.get_own(list, key)?.is_some_and(|p| p.attrs & E != 0) {
            let v = vm.get(list, key)?;
            let d = vm.to_desc(v)?;
            for v in [d.value, d.get, d.set].into_iter().flatten() {
                vm.hold_value(v);
            }
            found.push((key, d));
        }
    }
    for (key, d) in found {
        vm.define_or_throw(o, key, &d)?;
    }
    Ok(())
}
fn object_arg(vm: &mut Vm, c: &Call, name: &str) -> Res<ObjId> {
    match c.arg(vm, 0) {
        Value::Obj(o) => Ok(o),
        _ => vm.type_error(format_args!("{name} needs an object")),
    }
}
fn define_properties(vm: &mut Vm, c: &Call) -> Res {
    let o = object_arg(vm, c, "Object.defineProperties")?;
    define_all(vm, o, c.arg(vm, 1))?;
    Ok(Value::Obj(o))
}
fn define_property(vm: &mut Vm, c: &Call) -> Res {
    let o = object_arg(vm, c, "Object.defineProperty")?;
    let key = vm.to_key(c.arg(vm, 1))?;
    let d = vm.to_desc(c.arg(vm, 2))?;
    vm.define_or_throw(o, key, &d)?;
    Ok(Value::Obj(o))
}
impl Vm {
    /// The names of what can be enumerated, without symbols.
    pub(crate) fn visible_keys(&mut self, o: ObjId) -> Res<Vec<Key>> {
        let mut keys = self.own_keys(o)?;
        keys.retain(|k| !matches!(k, Key::Sym(_)));
        let mark = self.mark();
        let mut seen = vec![];
        for key in keys {
            self.turn()?;
            if self.get_own(o, key)?.is_some_and(|p| p.attrs & E != 0) {
                seen.push(key);
            }
            self.sweep_to(mark);
        }
        Ok(seen)
    }
    pub(crate) fn list_of_keys(&mut self, keys: Vec<Key>) -> Res {
        let list = Value::Obj(self.new_array(vec![]));
        let mark = self.mark();
        for key in keys {
            self.turn()?;
            let v = self.key_value(key);
            self.push_more(list, v)?;
            self.sweep_to(mark);
        }
        Ok(list)
    }
}
/// The names, the values, or both, of what can be enumerated.
fn list(vm: &mut Vm, o: ObjId, what: What) -> Res {
    let out = vm.new_array(vec![]);
    for key in vm.own_keys(o)? {
        vm.turn()?;
        if let Key::Sym(_) = key {
            continue;
        }
        if vm.get_own(o, key)?.is_none_or(|p| p.attrs & E == 0) {
            continue;
        }
        let mark = vm.mark();
        let v = match what {
            What::Keys => vm.key_value(key),
            What::Values => vm.get(o, key)?,
            What::Entries => {
                let v = vm.get(o, key)?;
                let k = vm.key_value(key);
                Value::Obj(vm.new_array(vec![k, v]))
            }
        };
        vm.push_more(Value::Obj(out), v)?;
        vm.sweep_to(mark);
    }
    Ok(Value::Obj(out))
}
fn entries(vm: &mut Vm, c: &Call) -> Res {
    let o = vm.to_object(c.arg(vm, 0))?;
    list(vm, o, What::Entries)
}
fn keys(vm: &mut Vm, c: &Call) -> Res {
    let o = vm.to_object(c.arg(vm, 0))?;
    let keys = vm.visible_keys(o)?;
    vm.list_of_keys(keys)
}
fn values(vm: &mut Vm, c: &Call) -> Res {
    let o = vm.to_object(c.arg(vm, 0))?;
    list(vm, o, What::Values)
}
fn from_entries(vm: &mut Vm, c: &Call) -> Res {
    let from = c.arg(vm, 0);
    if from.is_nullish() {
        return vm.type_error("Object.fromEntries needs something to iterate over");
    }
    let out = vm.new_object();
    vm.iterate(from, |vm, entry| {
        let Value::Obj(e) = entry else {
            return vm.type_error("an entry is an object with a key and a value");
        };
        let k = vm.get(e, Key::Idx(0))?;
        let v = vm.get(e, Key::Idx(1))?;
        let k = vm.to_key(k)?;
        vm.create(out, k, v)?;
        Ok(true)
    })?;
    Ok(Value::Obj(out))
}
fn get_descriptor(vm: &mut Vm, c: &Call) -> Res {
    let o = vm.to_object(c.arg(vm, 0))?;
    let key = vm.to_key(c.arg(vm, 1))?;
    Ok(match vm.get_own(o, key)? {
        Some(p) => vm.from_desc(&p.desc()),
        None => Value::Undefined,
    })
}
fn get_descriptors(vm: &mut Vm, c: &Call) -> Res {
    let o = vm.to_object(c.arg(vm, 0))?;
    let out = vm.new_object();
    for key in vm.own_keys(o)? {
        vm.turn()?;
        if let Some(p) = vm.get_own(o, key)? {
            let d = vm.from_desc(&p.desc());
            vm.create(out, key, d)?;
        }
    }
    Ok(Value::Obj(out))
}
fn own_names(vm: &mut Vm, c: &Call, symbols: bool) -> Res {
    let o = vm.to_object(c.arg(vm, 0))?;
    let mut keys = vm.own_keys(o)?;
    keys.retain(|k| matches!(k, Key::Sym(_)) == symbols);
    vm.list_of_keys(keys)
}
fn get_names(vm: &mut Vm, c: &Call) -> Res {
    own_names(vm, c, false)
}
fn get_symbols(vm: &mut Vm, c: &Call) -> Res {
    own_names(vm, c, true)
}
fn get_prototype(vm: &mut Vm, c: &Call) -> Res {
    let o = vm.to_object(c.arg(vm, 0))?;
    Ok(vm.get_proto(o)?.map_or(Value::Null, Value::Obj))
}
fn group_by(vm: &mut Vm, c: &Call) -> Res {
    let (from, f) = (c.arg(vm, 0), c.arg(vm, 1));
    if from.is_nullish() {
        return vm.type_error("Object.groupBy needs something to iterate over");
    }
    if !vm.is_callable(f) {
        return vm.type_error("Object.groupBy needs a function");
    }
    let mut groups: Vec<(Key, ObjId)> = vec![];
    let mut index = std::collections::HashMap::new();
    let all = vm.new_array(vec![]);
    let mut i = 0.0;
    vm.iterate(from, |vm, v| {
        let k = vm.call(f, Value::Undefined, &[v, Value::Num(i)])?;
        let k = vm.to_key(k)?;
        i += 1.0;
        let at = *index.entry(k).or_insert(groups.len());
        if at == groups.len() {
            let group = vm.new_array(vec![]);
            let name = vm.key_value(k);
            vm.push_elem(Value::Obj(all), Value::Obj(group));
            vm.push_elem(Value::Obj(all), name);
            groups.push((k, group));
        }
        vm.push_elem(Value::Obj(groups[at].1), v);
        Ok(true)
    })?;
    let out = vm.alloc_with(ObjId::NONE, Kind::Ordinary);
    for (k, group) in groups {
        vm.create(out, k, Value::Obj(group))?;
    }
    Ok(Value::Obj(out))
}
fn has_own(vm: &mut Vm, c: &Call) -> Res {
    let o = vm.to_object(c.arg(vm, 0))?;
    let key = vm.to_key(c.arg(vm, 1))?;
    Ok(Value::Bool(vm.get_own(o, key)?.is_some()))
}
fn is(vm: &mut Vm, c: &Call) -> Res {
    let (a, b) = (c.arg(vm, 0), c.arg(vm, 1));
    Ok(Value::Bool(vm.same(a, b, true)))
}
fn is_extensible(vm: &mut Vm, c: &Call) -> Res {
    match c.arg(vm, 0) {
        Value::Obj(o) => vm.is_extensible(o).map(Value::Bool),
        _ => Ok(Value::Bool(false)),
    }
}
fn is_frozen(vm: &mut Vm, c: &Call) -> Res {
    match c.arg(vm, 0) {
        Value::Obj(o) => vm.has_integrity(o, true).map(Value::Bool),
        _ => Ok(Value::Bool(true)),
    }
}
fn is_sealed(vm: &mut Vm, c: &Call) -> Res {
    match c.arg(vm, 0) {
        Value::Obj(o) => vm.has_integrity(o, false).map(Value::Bool),
        _ => Ok(Value::Bool(true)),
    }
}
fn freeze(vm: &mut Vm, c: &Call) -> Res {
    let v = c.arg(vm, 0);
    if let Value::Obj(o) = v {
        if !vm.set_integrity(o, true)? {
            return vm.type_error("the object cannot be frozen");
        }
    }
    Ok(v)
}
fn seal(vm: &mut Vm, c: &Call) -> Res {
    let v = c.arg(vm, 0);
    if let Value::Obj(o) = v {
        if !vm.set_integrity(o, false)? {
            return vm.type_error("the object cannot be sealed");
        }
    }
    Ok(v)
}
fn prevent_extensions(vm: &mut Vm, c: &Call) -> Res {
    let v = c.arg(vm, 0);
    if let Value::Obj(o) = v {
        if !vm.prevent_extensions(o)? {
            return vm.type_error("the object can still get new properties");
        }
    }
    Ok(v)
}
fn proto_arg(vm: &mut Vm, v: Value) -> Res<Option<ObjId>> {
    match v {
        Value::Obj(o) => Ok(Some(o)),
        Value::Null => Ok(None),
        _ => vm.type_error("a prototype is an object or null"),
    }
}
fn set_prototype(vm: &mut Vm, c: &Call) -> Res {
    let v = c.arg(vm, 0);
    if v.is_nullish() {
        return vm.type_error("undefined and null have no prototype");
    }
    let proto = proto_arg(vm, c.arg(vm, 1))?;
    if let Value::Obj(o) = v {
        if !vm.set_proto(o, proto)? {
            return vm.type_error("the object cannot have this prototype");
        }
    }
    Ok(v)
}

fn has_own_property(vm: &mut Vm, c: &Call) -> Res {
    let key = vm.to_key(c.arg(vm, 0))?;
    let o = vm.to_object(c.this)?;
    Ok(Value::Bool(vm.get_own(o, key)?.is_some()))
}
fn is_prototype_of(vm: &mut Vm, c: &Call) -> Res {
    let Value::Obj(mut v) = c.arg(vm, 0) else {
        return Ok(Value::Bool(false));
    };
    let o = vm.to_object(c.this)?;
    while let Some(up) = vm.get_proto(v)? {
        if up == o {
            return Ok(Value::Bool(true));
        }
        v = up;
    }
    Ok(Value::Bool(false))
}
fn is_enumerable(vm: &mut Vm, c: &Call) -> Res {
    let key = vm.to_key(c.arg(vm, 0))?;
    let o = vm.to_object(c.this)?;
    let p = vm.get_own(o, key)?;
    Ok(Value::Bool(p.is_some_and(|p| p.attrs & E != 0)))
}
fn to_locale_string(vm: &mut Vm, c: &Call) -> Res {
    let f = vm.get_of(c.this, Key::Str(names::toString))?;
    vm.call(f, c.this, &[])
}
pub fn to_string(vm: &mut Vm, c: &Call) -> Res {
    let o = match c.this {
        Value::Undefined => return Ok(vm.text("[object Undefined]")),
        Value::Null => return Ok(vm.text("[object Null]")),
        v => vm.to_object(v)?,
    };
    let is_array = vm.is_array(Value::Obj(o))?;
    let name = match &vm.heap.o(o).kind {
        _ if is_array => "Array",
        Kind::Arguments | Kind::Mapped(_) => "Arguments",
        Kind::Error => "Error",
        Kind::Boolean(_) => "Boolean",
        Kind::Number(_) => "Number",
        Kind::String(_) => "String",
        Kind::Date(_) => "Date",
        Kind::RegExp(_) => "RegExp",
        _ if vm.is_callable(Value::Obj(o)) => "Function",
        _ => "Object",
    };
    let tag = Key::Sym(vm.sym(sym::toStringTag));
    let v = vm.get(o, tag)?;
    let name = match v {
        Value::Str(s) => vm.heap.str(s),
        _ => name.into(),
    };
    let mut out = crate::string::Builder::new();
    out.text("[object ");
    out.push(&name);
    out.text("]");
    Ok(vm.text(out.finish()))
}
fn value_of(vm: &mut Vm, c: &Call) -> Res {
    vm.to_object(c.this).map(Value::Obj)
}
fn get_proto(vm: &mut Vm, c: &Call) -> Res {
    let o = vm.to_object(c.this)?;
    Ok(vm.get_proto(o)?.map_or(Value::Null, Value::Obj))
}
fn set_proto(vm: &mut Vm, c: &Call) -> Res {
    if c.this.is_nullish() {
        return vm.type_error("undefined and null have no prototype");
    }
    let proto = match c.arg(vm, 0) {
        Value::Obj(o) => Some(o),
        Value::Null => None,
        _ => return Ok(Value::Undefined),
    };
    if let Value::Obj(o) = c.this {
        if !vm.set_proto(o, proto)? {
            return vm.type_error("the object cannot have this prototype");
        }
    }
    Ok(Value::Undefined)
}
fn define_accessor(vm: &mut Vm, c: &Call, setter: bool) -> Res {
    let o = vm.to_object(c.this)?;
    let f = c.arg(vm, 1);
    if !vm.is_callable(f) {
        return vm.type_error("a getter or a setter is a function");
    }
    let mut d = Desc {
        enumerable: Some(true),
        configurable: Some(true),
        ..Desc::default()
    };
    if setter {
        d.set = Some(f);
    } else {
        d.get = Some(f);
    }
    let key = vm.to_key(c.arg(vm, 0))?;
    vm.define_or_throw(o, key, &d)?;
    Ok(Value::Undefined)
}
fn define_getter(vm: &mut Vm, c: &Call) -> Res {
    define_accessor(vm, c, false)
}
fn define_setter(vm: &mut Vm, c: &Call) -> Res {
    define_accessor(vm, c, true)
}
fn lookup_accessor(vm: &mut Vm, c: &Call, setter: bool) -> Res {
    let mut o = vm.to_object(c.this)?;
    let key = vm.to_key(c.arg(vm, 0))?;
    loop {
        if let Some(p) = vm.get_own(o, key)? {
            return Ok(match (p.is_accessor(), setter) {
                (false, _) => Value::Undefined,
                (true, true) => p.set,
                (true, false) => p.value,
            });
        }
        match vm.get_proto(o)? {
            Some(up) => o = up,
            None => return Ok(Value::Undefined),
        }
    }
}
fn lookup_getter(vm: &mut Vm, c: &Call) -> Res {
    lookup_accessor(vm, c, false)
}
fn lookup_setter(vm: &mut Vm, c: &Call) -> Res {
    lookup_accessor(vm, c, true)
}
