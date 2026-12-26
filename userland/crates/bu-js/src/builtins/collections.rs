//! `Map`, `Set`, and those that do not keep what they hold alive (sections 24 and 26).
use super::*;
use crate::convert::to_integer;

pub fn install(vm: &mut Vm) {
    vm.global_class(
        P::Map,
        ctor!("Map", 0, new_map),
        defs![def("groupBy", 2, group_by), SPECIES],
        defs![
            def("clear", 0, map_clear),
            def("delete", 1, map_delete),
            def("entries", 0, map_entries),
            def("forEach", 1, map_for_each),
            def("get", 1, map_get),
            def("getOrInsert", 2, map_get_or_insert),
            def("getOrInsertComputed", 2, map_get_or_compute),
            def("has", 1, map_has),
            def("keys", 0, map_keys),
            def("set", 2, map_set),
            def("get size", 0, map_size),
            def("values", 0, map_values),
        ],
    );
    vm.global_class(
        P::Set,
        ctor!("Set", 0, new_set),
        defs![SPECIES],
        defs![
            def("add", 1, set_add),
            def("clear", 0, set_clear),
            def("delete", 1, set_delete),
            def("difference", 1, difference),
            def("entries", 0, set_entries),
            def("forEach", 1, set_for_each),
            def("has", 1, set_has),
            def("intersection", 1, intersection),
            def("isDisjointFrom", 1, is_disjoint),
            def("isSubsetOf", 1, is_subset),
            def("isSupersetOf", 1, is_superset),
            def("get size", 0, set_size),
            def("symmetricDifference", 1, symmetric_difference),
            def("union", 1, union),
            def("values", 0, set_values),
        ],
    );
    vm.global_class(
        P::WeakMap,
        ctor!("WeakMap", 0, new_weak_map),
        &[],
        defs![
            def("delete", 1, weak_map_delete),
            def("get", 1, weak_map_get),
            def("getOrInsert", 2, weak_map_get_or_insert),
            def("getOrInsertComputed", 2, weak_map_get_or_compute),
            def("has", 1, weak_map_has),
            def("set", 2, weak_map_set),
        ],
    );
    vm.global_class(
        P::WeakSet,
        ctor!("WeakSet", 0, new_weak_set),
        &[],
        defs![
            def("add", 1, weak_set_add),
            def("delete", 1, weak_set_delete),
            def("has", 1, weak_set_has),
        ],
    );
    vm.global_class(
        P::WeakRef,
        ctor!("WeakRef", 1, new_weak_ref),
        &[],
        defs![def("deref", 0, deref)],
    );
    vm.global_class(
        P::FinalizationRegistry,
        ctor!("FinalizationRegistry", 1, new_registry),
        &[],
        defs![
            def("register", 2, register),
            def("unregister", 1, unregister),
        ],
    );
    // One function with two or three names.
    for (p, from, names) in [
        (P::Map, "entries", &["@@iterator"][..]),
        (P::Set, "values", &["keys", "@@iterator"][..]),
    ] {
        let proto = vm.proto(p);
        let key = vm.key(from);
        if let Some((f, _)) = vm.own_raw(proto, key) {
            for name in names {
                vm.constant(proto, name, f, WC);
            }
        }
    }
    for p in [
        P::Map,
        P::Set,
        P::WeakMap,
        P::WeakSet,
        P::WeakRef,
        P::FinalizationRegistry,
    ] {
        let proto = vm.proto(p);
        vm.tag(proto, p.name());
    }
}

type Pick = fn(&mut Kind) -> Option<&mut Table>;
macro_rules! pick {
    ($name:ident $kind:ident) => {
        fn $name(kind: &mut Kind) -> Option<&mut Table> {
            match kind {
                Kind::$kind(t) => Some(t),
                _ => None,
            }
        }
    };
}
pick!(map Map);
pick!(set Set);
pick!(weak_map WeakMap);
pick!(weak_set WeakSet);

impl Vm {
    /// The key that a value is: 0 and -0 are one, and so are strings that read the same.
    pub(crate) fn map_key(&mut self, v: Value) -> MapKey {
        match v {
            Value::Num(n) if n.is_nan() => MapKey::Num(f64::NAN.to_bits()),
            Value::Num(n) => MapKey::Num((n + 0.0).to_bits()),
            Value::Str(s) => match self.heap.key_of(s) {
                Key::Idx(i) => MapKey::Idx(i),
                Key::Str(s) => MapKey::Str(s),
                Key::Sym(s) => MapKey::Sym(s),
            },
            Value::Obj(o) => MapKey::Obj(o),
            Value::Bool(b) => MapKey::Bool(b),
            Value::Null => MapKey::Null,
            Value::Sym(s) => MapKey::Sym(s),
            Value::Big(n) => {
                let n = self.heap.big_value(n);
                MapKey::Big(n.is_negative(), n.magnitude().limbs().into())
            }
            _ => MapKey::Undefined,
        }
    }
    /// Whether nothing but an object or a symbol of its own is that value.
    fn can_be_weak(&self, v: Value) -> bool {
        match v {
            Value::Obj(_) => true,
            Value::Sym(s) => !self.heap.syms[s.at()].registered,
            _ => false,
        }
    }
    fn table_set(&mut self, o: ObjId, pick: Pick, k: Value, v: Value) {
        let k = plus_zero(k);
        let key = self.map_key(k);
        self.heap.charge(96);
        if let Some(t) = pick(&mut self.heap.m(o).kind) {
            t.set(key, k, v);
        }
    }
    fn table(&mut self, o: ObjId, pick: Pick) -> Option<&mut Table> {
        pick(&mut self.heap.m(o).kind)
    }
    fn table_get(&mut self, o: ObjId, pick: Pick, k: Value) -> Option<Value> {
        let key = self.map_key(k);
        self.table(o, pick)?.get(&key)
    }
    fn table_has(&mut self, o: ObjId, pick: Pick, k: Value) -> bool {
        let key = self.map_key(k);
        self.table(o, pick).is_some_and(|t| t.has(&key))
    }
}
fn plus_zero(v: Value) -> Value {
    match v {
        Value::Num(n) => Value::Num(n + 0.0),
        v => v,
    }
}
/// The map or set that a method was called on.
fn this(vm: &mut Vm, c: &Call, pick: Pick, name: &str) -> Res<ObjId> {
    match c.this.obj() {
        Some(o) if vm.table(o, pick).is_some() => Ok(o),
        _ => vm.type_error(format_args!("this is no {name}")),
    }
}

/// Make one, and fill it through its method `add` or `set`, which a program can change.
fn make(vm: &mut Vm, c: &Call, p: P, kind: Kind, pick: Pick) -> Res {
    if !c.is_new() {
        let name = p.name();
        return vm.type_error(format_args!("{name}() needs new: write new {name}()"));
    }
    let proto = vm.proto_for(c, p)?;
    let o = vm.alloc_with(proto, kind);
    let from = c.arg(vm, 0);
    if from.is_nullish() {
        return Ok(Value::Obj(o));
    }
    let pairs = matches!(p, P::Map | P::WeakMap);
    let key = Key::Str(if pairs { names::set } else { names::add });
    let f = vm.get(o, key)?;
    if !vm.is_callable(f) {
        return vm.type_error("the method that adds an entry is no function");
    }
    // The library's own method needs no call.
    let own = match p {
        P::Map => map_set as NativeFn,
        _ => set_add as NativeFn,
    };
    let plain = matches!(p, P::Map | P::Set)
        && matches!(f.obj().map(|o| &vm.heap.o(o).kind),
            Some(Kind::Native(d)) if std::ptr::fn_addr_eq(d.f, own));
    vm.iterate(from, |vm, v| {
        vm.turn()?;
        if !pairs {
            if plain {
                vm.table_set(o, pick, v, v);
            } else {
                vm.call(f, Value::Obj(o), &[v])?;
            }
            return Ok(true);
        }
        let Value::Obj(entry) = v else {
            return vm.type_error("an entry is an object with a key and a value");
        };
        let k = vm.get(entry, Key::Idx(0))?;
        vm.hold_value(k);
        let v = vm.get(entry, Key::Idx(1))?;
        if plain {
            vm.table_set(o, pick, k, v);
        } else {
            vm.call(f, Value::Obj(o), &[k, v])?;
        }
        Ok(true)
    })?;
    Ok(Value::Obj(o))
}
fn new_map(vm: &mut Vm, c: &Call) -> Res {
    make(vm, c, P::Map, Kind::Map(Box::default()), map)
}
fn new_set(vm: &mut Vm, c: &Call) -> Res {
    make(vm, c, P::Set, Kind::Set(Box::default()), set)
}
fn new_weak_map(vm: &mut Vm, c: &Call) -> Res {
    make(vm, c, P::WeakMap, Kind::WeakMap(Box::default()), weak_map)
}
fn new_weak_set(vm: &mut Vm, c: &Call) -> Res {
    make(vm, c, P::WeakSet, Kind::WeakSet(Box::default()), weak_set)
}
fn group_by(vm: &mut Vm, c: &Call) -> Res {
    let (from, f) = (c.arg(vm, 0), c.arg(vm, 1));
    if from.is_nullish() {
        return vm.type_error("Map.groupBy needs something to iterate over");
    }
    if !vm.is_callable(f) {
        return vm.type_error("Map.groupBy needs a function");
    }
    let o = vm.alloc(P::Map, Kind::Map(Box::default()));
    let mut i = 0.0;
    vm.iterate(from, |vm, v| {
        let k = vm.call(f, Value::Undefined, &[v, Value::Num(i)])?;
        i += 1.0;
        let group = match vm.table_get(o, map, k) {
            Some(group) => group,
            None => {
                let group = Value::Obj(vm.new_array(vec![]));
                vm.table_set(o, map, k, group);
                group
            }
        };
        vm.push_elem(group, v);
        Ok(true)
    })?;
    Ok(Value::Obj(o))
}

// What maps and sets have in common.

fn clear(vm: &mut Vm, c: &Call, pick: Pick, name: &str) -> Res {
    let o = this(vm, c, pick, name)?;
    if let Some(t) = vm.table(o, pick) {
        t.clear();
    }
    Ok(Value::Undefined)
}
fn delete(vm: &mut Vm, c: &Call, pick: Pick, name: &str) -> Res {
    let o = this(vm, c, pick, name)?;
    let key = vm.map_key(c.arg(vm, 0));
    Ok(Value::Bool(
        vm.table(o, pick).is_some_and(|t| t.delete(&key)),
    ))
}
fn has(vm: &mut Vm, c: &Call, pick: Pick, name: &str) -> Res {
    let o = this(vm, c, pick, name)?;
    Ok(Value::Bool(vm.table_has(o, pick, c.arg(vm, 0))))
}
fn get(vm: &mut Vm, c: &Call, pick: Pick, name: &str) -> Res {
    let o = this(vm, c, pick, name)?;
    let v = vm.table_get(o, pick, c.arg(vm, 0));
    Ok(v.unwrap_or(Value::Undefined))
}
fn size(vm: &mut Vm, c: &Call, pick: Pick, name: &str) -> Res {
    let o = this(vm, c, pick, name)?;
    Ok(Value::from(vm.table(o, pick).map_or(0, |t| t.len())))
}
fn for_each(vm: &mut Vm, c: &Call, pick: Pick, name: &str) -> Res {
    let o = this(vm, c, pick, name)?;
    let (f, that) = (c.arg(vm, 0), c.arg(vm, 1));
    if !vm.is_callable(f) {
        return vm.type_error("the argument is no function");
    }
    let mark = vm.mark();
    let mut seq = 0;
    while let Some((k, v, next)) = vm.table(o, pick).and_then(|t| t.from(seq)) {
        let r = vm.call(f, that, &[v, k, Value::Obj(o)])?;
        vm.drop_value(r)?;
        vm.sweep_to(mark);
        seq = next;
    }
    Ok(Value::Undefined)
}
fn iterator(vm: &mut Vm, c: &Call, pick: Pick, name: &str, what: What) -> Res {
    let target = Value::Obj(this(vm, c, pick, name)?);
    let i = Box::new(TableIter {
        target,
        seq: 0,
        what,
    });
    Ok(Value::Obj(if name == "Map" {
        vm.alloc(P::MapIterator, Kind::MapIter(i))
    } else {
        vm.alloc(P::SetIterator, Kind::SetIter(i))
    }))
}
/// Give the value that is there, or put one there.
fn get_or(vm: &mut Vm, c: &Call, pick: Pick, name: &str, computes: bool) -> Res {
    let o = this(vm, c, pick, name)?;
    let (k, v) = (c.arg(vm, 0), c.arg(vm, 1));
    if name == "WeakMap" && !vm.can_be_weak(k) {
        return vm.type_error("the key is no object and no symbol of its own");
    }
    if computes && !vm.is_callable(v) {
        return vm.type_error("the argument is no function");
    }
    if let Some(old) = vm.table_get(o, pick, k) {
        return Ok(old);
    }
    let v = if computes {
        vm.call(v, Value::Undefined, &[plus_zero(k)])?
    } else {
        v
    };
    vm.table_set(o, pick, k, v);
    Ok(v)
}

macro_rules! methods {
    ($($name:ident $f:ident $pick:ident $kind:literal $($more:expr)?),* $(,)?) => {
        $(fn $name(vm: &mut Vm, c: &Call) -> Res {
            $f(vm, c, $pick, $kind $(, $more)?)
        })*
    };
}
methods! {
    map_clear clear map "Map", map_delete delete map "Map", map_has has map "Map",
    map_get get map "Map", map_size size map "Map", map_for_each for_each map "Map",
    map_entries iterator map "Map" What::Entries, map_keys iterator map "Map" What::Keys,
    map_values iterator map "Map" What::Values,
    map_get_or_insert get_or map "Map" false, map_get_or_compute get_or map "Map" true,
    set_clear clear set "Set", set_delete delete set "Set", set_has has set "Set",
    set_size size set "Set", set_for_each for_each set "Set",
    set_entries iterator set "Set" What::Entries, set_values iterator set "Set" What::Values,
    weak_map_delete delete weak_map "WeakMap", weak_map_has has weak_map "WeakMap",
    weak_map_get get weak_map "WeakMap", weak_map_get_or_insert get_or weak_map "WeakMap" false,
    weak_map_get_or_compute get_or weak_map "WeakMap" true,
    weak_set_delete delete weak_set "WeakSet", weak_set_has has weak_set "WeakSet",
}
fn map_set(vm: &mut Vm, c: &Call) -> Res {
    let o = this(vm, c, map, "Map")?;
    vm.table_set(o, map, c.arg(vm, 0), c.arg(vm, 1));
    Ok(c.this)
}
fn set_add(vm: &mut Vm, c: &Call) -> Res {
    let o = this(vm, c, set, "Set")?;
    let v = plus_zero(c.arg(vm, 0));
    vm.table_set(o, set, v, v);
    Ok(c.this)
}
fn weak_map_set(vm: &mut Vm, c: &Call) -> Res {
    let o = this(vm, c, weak_map, "WeakMap")?;
    let k = c.arg(vm, 0);
    if !vm.can_be_weak(k) {
        return vm.type_error("the key is no object and no symbol of its own");
    }
    vm.table_set(o, weak_map, k, c.arg(vm, 1));
    Ok(c.this)
}
fn weak_set_add(vm: &mut Vm, c: &Call) -> Res {
    let o = this(vm, c, weak_set, "WeakSet")?;
    let k = c.arg(vm, 0);
    if !vm.can_be_weak(k) {
        return vm.type_error("the value is no object and no symbol of its own");
    }
    vm.table_set(o, weak_set, k, Value::Undefined);
    Ok(c.this)
}

// Two sets.

/// Anything that says how large it is, whether it has a value, and what its values are.
struct Other {
    object: Value,
    size: f64,
    has: Value,
    keys: Value,
}
fn other(vm: &mut Vm, c: &Call) -> Res<Other> {
    let object = c.arg(vm, 0);
    let Value::Obj(o) = object else {
        return vm.type_error("the argument is no set");
    };
    let size = vm.get(o, Key::Str(names::size))?;
    let size = vm.to_number(size)?;
    if size.is_nan() {
        return vm.type_error("the size of the set is no number");
    }
    let size = to_integer(size);
    if size < 0.0 {
        return vm.range_error("the size of the set is negative");
    }
    let has = vm.get(o, Key::Str(names::has))?;
    if !vm.is_callable(has) {
        return vm.type_error("the method has of the set is no function");
    }
    vm.hold_value(has);
    let keys = vm.get(o, Key::Str(names::keys))?;
    if !vm.is_callable(keys) {
        return vm.type_error("the method keys of the set is no function");
    }
    vm.hold_value(keys);
    Ok(Other {
        object,
        size,
        has,
        keys,
    })
}
impl Other {
    /// Ask about each value of a set, until the function says that it is enough.
    fn ask(
        &self,
        vm: &mut Vm,
        o: ObjId,
        mut f: impl FnMut(&mut Vm, Value, bool) -> bool,
    ) -> Res<()> {
        let mark = vm.mark();
        let mut seq = 0;
        while let Some((v, _, next)) = vm.table(o, set).and_then(|t| t.from(seq)) {
            vm.hold_value(v);
            let r = vm.call(self.has, self.object, &[v])?;
            let has = vm.truthy(r);
            if !f(vm, v, has) {
                return Ok(());
            }
            vm.sweep_to(mark);
            seq = next;
        }
        Ok(())
    }
    /// Go through its values, until the function says that it is enough.
    fn each(&self, vm: &mut Vm, mut f: impl FnMut(&mut Vm, Value) -> bool) -> Res<()> {
        let i = vm.iterator_from(self.object, self.keys)?;
        vm.iterate_from(&i, &mut |vm, v| {
            vm.turn()?;
            Ok(f(vm, plus_zero(v)))
        })
    }
}
fn both(vm: &mut Vm, c: &Call) -> Res<(ObjId, Other, f64)> {
    let o = this(vm, c, set, "Set")?;
    let other = other(vm, c)?;
    let size = vm.table(o, set).map_or(0, |t| t.len());
    Ok((o, other, size as f64))
}
/// A new set with the values of this one, or none.
fn copy(vm: &mut Vm, from: Option<ObjId>) -> ObjId {
    let to = vm.alloc(P::Set, Kind::Set(Box::default()));
    let mut seq = 0;
    while let Some(o) = from {
        let Some((v, _, next)) = vm.table(o, set).and_then(|t| t.from(seq)) else {
            break;
        };
        vm.table_set(to, set, v, v);
        seq = next;
    }
    to
}
fn remove(vm: &mut Vm, o: ObjId, v: Value) {
    let key = vm.map_key(v);
    if let Some(t) = vm.table(o, set) {
        t.delete(&key);
    }
}
fn union(vm: &mut Vm, c: &Call) -> Res {
    let (o, other, _) = both(vm, c)?;
    let i = vm.iterator_from(other.object, other.keys)?;
    let to = copy(vm, Some(o));
    vm.iterate_from(&i, &mut |vm, v| {
        vm.turn()?;
        let v = plus_zero(v);
        vm.table_set(to, set, v, v);
        Ok(true)
    })?;
    Ok(Value::Obj(to))
}
fn intersection(vm: &mut Vm, c: &Call) -> Res {
    let (o, other, size) = both(vm, c)?;
    let to = copy(vm, None);
    if size <= other.size {
        other.ask(vm, o, |vm, v, has| {
            if has {
                vm.table_set(to, set, v, v);
            }
            true
        })?;
    } else {
        other.each(vm, |vm, v| {
            if vm.table_has(o, set, v) {
                vm.table_set(to, set, v, v);
            }
            true
        })?;
    }
    Ok(Value::Obj(to))
}
fn difference(vm: &mut Vm, c: &Call) -> Res {
    let (o, other, size) = both(vm, c)?;
    if size <= other.size {
        // The values of the set may change while it asks, but those of the result do not.
        let to = copy(vm, Some(o));
        let from = copy(vm, Some(o));
        other.ask(vm, from, |vm, v, has| {
            if has {
                remove(vm, to, v);
            }
            true
        })?;
        return Ok(Value::Obj(to));
    }
    let to = copy(vm, Some(o));
    other.each(vm, |vm, v| {
        remove(vm, to, v);
        true
    })?;
    Ok(Value::Obj(to))
}
fn symmetric_difference(vm: &mut Vm, c: &Call) -> Res {
    let (o, other, _) = both(vm, c)?;
    let i = vm.iterator_from(other.object, other.keys)?;
    let to = copy(vm, Some(o));
    vm.iterate_from(&i, &mut |vm, v| {
        vm.turn()?;
        let v = plus_zero(v);
        if vm.table_has(o, set, v) {
            remove(vm, to, v);
        } else {
            vm.table_set(to, set, v, v);
        }
        Ok(true)
    })?;
    Ok(Value::Obj(to))
}
fn is_disjoint(vm: &mut Vm, c: &Call) -> Res {
    let (o, other, size) = both(vm, c)?;
    let mut apart = true;
    if size <= other.size {
        other.ask(vm, o, |_, _, has| {
            apart = !has;
            apart
        })?;
    } else {
        other.each(vm, |vm, v| {
            apart = !vm.table_has(o, set, v);
            apart
        })?;
    }
    Ok(Value::Bool(apart))
}
fn is_subset(vm: &mut Vm, c: &Call) -> Res {
    let (o, other, size) = both(vm, c)?;
    let mut inside = size <= other.size;
    if inside {
        other.ask(vm, o, |_, _, has| {
            inside = has;
            inside
        })?;
    }
    Ok(Value::Bool(inside))
}
fn is_superset(vm: &mut Vm, c: &Call) -> Res {
    let (o, other, size) = both(vm, c)?;
    let mut inside = size >= other.size;
    if inside {
        other.each(vm, |vm, v| {
            inside = vm.table_has(o, set, v);
            inside
        })?;
    }
    Ok(Value::Bool(inside))
}

// References that do not keep their object alive.

fn new_weak_ref(vm: &mut Vm, c: &Call) -> Res {
    if !c.is_new() {
        return vm.type_error("WeakRef needs new");
    }
    let v = c.arg(vm, 0);
    if !vm.can_be_weak(v) {
        return vm.type_error("the value is no object and no symbol of its own");
    }
    let proto = vm.proto_for(c, P::WeakRef)?;
    vm.kept.push(v);
    Ok(Value::Obj(vm.alloc_with(proto, Kind::WeakRef(Box::new(v)))))
}
fn deref(vm: &mut Vm, c: &Call) -> Res {
    let Some(Kind::WeakRef(v)) = c.this.obj().map(|o| &vm.heap.o(o).kind) else {
        return vm.type_error("this is no WeakRef");
    };
    let v = **v;
    if v.is_object() {
        vm.kept.push(v);
    }
    Ok(v)
}
fn new_registry(vm: &mut Vm, c: &Call) -> Res {
    if !c.is_new() {
        return vm.type_error("FinalizationRegistry needs new");
    }
    let callback = c.arg(vm, 0);
    if !vm.is_callable(callback) {
        return vm.type_error("a registry needs a function");
    }
    let proto = vm.proto_for(c, P::FinalizationRegistry)?;
    let registry = Box::new(Registry {
        callback,
        cells: vec![],
    });
    Ok(Value::Obj(vm.alloc_with(proto, Kind::Registry(registry))))
}
fn this_registry<'a>(vm: &'a mut Vm, c: &Call) -> Option<&'a mut Registry> {
    match c.this.obj().map(|o| &mut vm.heap.m(o).kind) {
        Some(Kind::Registry(r)) => Some(r),
        _ => None,
    }
}
fn register(vm: &mut Vm, c: &Call) -> Res {
    if this_registry(vm, c).is_none() {
        return vm.type_error("this is no FinalizationRegistry");
    }
    let (target, held, token) = (c.arg(vm, 0), c.arg(vm, 1), c.arg(vm, 2));
    if !vm.can_be_weak(target) {
        return vm.type_error("the target is no object and no symbol of its own");
    }
    if vm.same(target, held, true) {
        return vm.type_error("the target cannot be its own held value");
    }
    if !token.is_undefined() && !vm.can_be_weak(token) {
        return vm.type_error("the token is no object and no symbol of its own");
    }
    vm.heap.charge(64);
    if let Some(r) = this_registry(vm, c) {
        r.cells.push(Cell {
            target,
            held,
            token,
        });
    }
    Ok(Value::Undefined)
}
fn unregister(vm: &mut Vm, c: &Call) -> Res {
    let token = c.arg(vm, 0);
    if this_registry(vm, c).is_none() {
        return vm.type_error("this is no FinalizationRegistry");
    }
    if !vm.can_be_weak(token) {
        return vm.type_error("the token is no object and no symbol of its own");
    }
    let is_it = |v: Value| match (v, token) {
        (Value::Obj(a), Value::Obj(b)) => a == b,
        (Value::Sym(a), Value::Sym(b)) => a == b,
        _ => false,
    };
    let Some(r) = this_registry(vm, c) else {
        return Ok(Value::Undefined);
    };
    let count = r.cells.len();
    r.cells.retain(|cell| !is_it(cell.token));
    Ok(Value::Bool(r.cells.len() < count))
}
