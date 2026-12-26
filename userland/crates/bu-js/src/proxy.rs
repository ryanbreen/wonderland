//! Proxies (section 10.5). Each operation asks the handler, and checks that the answer does
//! not contradict what the target cannot change.
use crate::{heap::*, kinds::*, names, object::*, value::*, vm::Vm};
use std::collections::HashSet;

impl Vm {
    /// The handler, the target, and the trap, if the handler has it.
    fn trap(&mut self, o: ObjId, name: StrId) -> Res<(Value, ObjId, Option<Value>)> {
        let (target, handler) = match &self.heap.o(o).kind {
            Kind::Proxy(p) => (p.target, p.handler),
            _ => (Value::Null, Value::Null),
        };
        let Value::Obj(target) = target else {
            return self.type_error("the proxy was revoked");
        };
        // A chain of proxies would go as deep as it is long.
        if self.depth >= self.limits.nested {
            return self.range_error("too many calls inside calls");
        }
        let f = self.method(handler, Key::Str(name))?;
        Ok((handler, target, f))
    }
    fn broken<T>(&mut self, name: StrId, why: &str) -> Res<T> {
        let name = self.heap.peek(name);
        self.type_error(format_args!("the trap {name} of a proxy {why}"))
    }
    /// Run something one level deeper.
    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> Res<T>) -> Res<T> {
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    pub(crate) fn proxy_get_proto(&mut self, o: ObjId) -> Res<Option<ObjId>> {
        let name = names::getPrototypeOf;
        let (handler, target, f) = self.trap(o, name)?;
        let Some(f) = f else {
            return self.deeper(|vm| vm.get_proto(target));
        };
        let proto = match self.call(f, handler, &[Value::Obj(target)])? {
            Value::Obj(o) => Some(o),
            Value::Null => None,
            _ => return self.broken(name, "gave neither an object nor null"),
        };
        if !self.is_extensible(target)? && self.get_proto(target)? != proto {
            return self.broken(name, "hides the fixed prototype of the target");
        }
        Ok(proto)
    }
    pub(crate) fn proxy_set_proto(&mut self, o: ObjId, proto: Option<ObjId>) -> Res<bool> {
        let name = names::setPrototypeOf;
        let (handler, target, f) = self.trap(o, name)?;
        let Some(f) = f else {
            return self.deeper(|vm| vm.set_proto(target, proto));
        };
        let v = proto.map_or(Value::Null, Value::Obj);
        let r = self.call(f, handler, &[Value::Obj(target), v])?;
        if !self.truthy(r) {
            return Ok(false);
        }
        if !self.is_extensible(target)? && self.get_proto(target)? != proto {
            return self.broken(name, "changed the fixed prototype of the target");
        }
        Ok(true)
    }
    pub(crate) fn proxy_is_extensible(&mut self, o: ObjId) -> Res<bool> {
        let name = names::isExtensible;
        let (handler, target, f) = self.trap(o, name)?;
        let Some(f) = f else {
            return self.deeper(|vm| vm.is_extensible(target));
        };
        let r = self.call(f, handler, &[Value::Obj(target)])?;
        let r = self.truthy(r);
        if r != self.is_extensible(target)? {
            return self.broken(name, "gave another answer than the target");
        }
        Ok(r)
    }
    pub(crate) fn proxy_prevent_extensions(&mut self, o: ObjId) -> Res<bool> {
        let name = names::preventExtensions;
        let (handler, target, f) = self.trap(o, name)?;
        let Some(f) = f else {
            return self.deeper(|vm| vm.prevent_extensions(target));
        };
        let r = self.call(f, handler, &[Value::Obj(target)])?;
        let r = self.truthy(r);
        if r && self.is_extensible(target)? {
            return self.broken(name, "says so of a target that can still grow");
        }
        Ok(r)
    }
    pub(crate) fn proxy_get_own(&mut self, o: ObjId, key: Key) -> Res<Option<Prop>> {
        let name = names::getOwnPropertyDescriptor;
        let (handler, target, f) = self.trap(o, name)?;
        let Some(f) = f else {
            return self.deeper(|vm| vm.get_own(target, key));
        };
        let k = self.key_value(key);
        let r = self.call(f, handler, &[Value::Obj(target), k])?;
        if !r.is_object() && !r.is_undefined() {
            return self.broken(name, "gave neither an object nor undefined");
        }
        let old = self.get_own(target, key)?;
        if r.is_undefined() {
            let Some(old) = old else { return Ok(None) };
            if old.attrs & C == 0 || !self.is_extensible(target)? {
                return self.broken(name, "hides a property that cannot go away");
            }
            return Ok(None);
        }
        let extensible = self.is_extensible(target)?;
        let d = self.to_desc(r)?;
        let on = |b: Option<bool>, bit: u8| if b == Some(true) { bit } else { 0 };
        let attrs = on(d.enumerable, E) | on(d.configurable, C);
        let prop = if d.is_accessor() {
            Prop {
                value: d.get.unwrap_or(Value::Undefined),
                set: d.set.unwrap_or(Value::Undefined),
                attrs: attrs | ACCESSOR,
            }
        } else {
            Prop {
                value: d.value.unwrap_or(Value::Undefined),
                set: Value::Undefined,
                attrs: attrs | on(d.writable, W),
            }
        };
        if !self.fits(extensible, &prop.desc(), old.as_ref()) {
            return self.broken(name, "describes a property that the target cannot have");
        }
        if prop.attrs & C == 0 {
            let fixed = old.is_some_and(|p| {
                p.attrs & C == 0 && (prop.is_accessor() || prop.attrs & W != 0 || p.attrs & W == 0)
            });
            if !fixed {
                return self.broken(name, "calls a property fixed that is not");
            }
        }
        Ok(Some(prop))
    }
    /// Whether a property could be described this way (section 10.1.6.3, without an object).
    fn fits(&mut self, extensible: bool, d: &Desc, old: Option<&Prop>) -> bool {
        let Some(old) = old else { return extensible };
        if old.attrs & C != 0 {
            return true;
        }
        if d.configurable == Some(true) || d.enumerable.is_some_and(|e| e != (old.attrs & E != 0)) {
            return false;
        }
        let is_data = d.value.is_some() || d.writable.is_some();
        if !is_data && !d.is_accessor() {
            return true;
        }
        if d.is_accessor() != old.is_accessor() {
            return false;
        }
        if old.is_accessor() {
            return d.get.is_none_or(|f| self.same(f, old.value, true))
                && d.set.is_none_or(|f| self.same(f, old.set, true));
        }
        old.attrs & W != 0
            || d.writable != Some(true) && d.value.is_none_or(|v| self.same(v, old.value, true))
    }
    pub(crate) fn proxy_define(&mut self, o: ObjId, key: Key, d: &Desc) -> Res<bool> {
        let name = names::defineProperty;
        let (handler, target, f) = self.trap(o, name)?;
        let Some(f) = f else {
            return self.deeper(|vm| vm.define_own(target, key, d));
        };
        let k = self.key_value(key);
        let desc = self.from_desc(d);
        let r = self.call(f, handler, &[Value::Obj(target), k, desc])?;
        if !self.truthy(r) {
            return Ok(false);
        }
        let old = self.get_own(target, key)?;
        let extensible = self.is_extensible(target)?;
        let fixed = d.configurable == Some(false);
        let Some(old) = old else {
            if !extensible || fixed {
                return self.broken(name, "says that it defined what the target does not have");
            }
            return Ok(true);
        };
        if !self.fits(extensible, d, Some(&old)) || fixed && old.attrs & C != 0 {
            return self.broken(name, "says that it defined what the target cannot have");
        }
        if !old.is_accessor() && old.attrs & (C | W) == W && d.writable == Some(false) {
            return self.broken(name, "says that a property is constant that is not");
        }
        Ok(true)
    }
    pub(crate) fn proxy_has(&mut self, o: ObjId, key: Key) -> Res<bool> {
        let name = names::has;
        let (handler, target, f) = self.trap(o, name)?;
        let Some(f) = f else {
            return self.deeper(|vm| vm.has(target, key));
        };
        let k = self.key_value(key);
        let r = self.call(f, handler, &[Value::Obj(target), k])?;
        if self.truthy(r) {
            return Ok(true);
        }
        if let Some(old) = self.get_own(target, key)? {
            if old.attrs & C == 0 || !self.is_extensible(target)? {
                return self.broken(name, "hides a property that cannot go away");
            }
        }
        Ok(false)
    }
    pub(crate) fn proxy_get(&mut self, o: ObjId, key: Key, receiver: Value) -> Res {
        let name = names::get;
        let (handler, target, f) = self.trap(o, name)?;
        let Some(f) = f else {
            return self.deeper(|vm| vm.get_with(target, key, receiver));
        };
        let k = self.key_value(key);
        let v = self.call(f, handler, &[Value::Obj(target), k, receiver])?;
        if let Some(old) = self.get_own(target, key)? {
            if old.attrs & C == 0 {
                let wrong = if old.is_accessor() {
                    old.value.is_undefined() && !v.is_undefined()
                } else {
                    old.attrs & W == 0 && !self.same(v, old.value, true)
                };
                if wrong {
                    return self.broken(name, "gave another value than the constant one");
                }
            }
        }
        Ok(v)
    }
    pub(crate) fn proxy_set(&mut self, o: ObjId, key: Key, v: Value, receiver: Value) -> Res<bool> {
        let name = names::set;
        let (handler, target, f) = self.trap(o, name)?;
        let Some(f) = f else {
            return self.deeper(|vm| vm.set_with(target, key, v, receiver));
        };
        let k = self.key_value(key);
        let r = self.call(f, handler, &[Value::Obj(target), k, v, receiver])?;
        if !self.truthy(r) {
            return Ok(false);
        }
        if let Some(old) = self.get_own(target, key)? {
            if old.attrs & C == 0 {
                let wrong = if old.is_accessor() {
                    old.set.is_undefined()
                } else {
                    old.attrs & W == 0 && !self.same(v, old.value, true)
                };
                if wrong {
                    return self.broken(name, "says that it wrote to a constant property");
                }
            }
        }
        Ok(true)
    }
    pub(crate) fn proxy_delete(&mut self, o: ObjId, key: Key) -> Res<bool> {
        let name = names::deleteProperty;
        let (handler, target, f) = self.trap(o, name)?;
        let Some(f) = f else {
            return self.deeper(|vm| vm.delete(target, key));
        };
        let k = self.key_value(key);
        let r = self.call(f, handler, &[Value::Obj(target), k])?;
        if !self.truthy(r) {
            return Ok(false);
        }
        if let Some(old) = self.get_own(target, key)? {
            if old.attrs & C == 0 || !self.is_extensible(target)? {
                return self.broken(name, "says that it deleted what cannot go away");
            }
        }
        Ok(true)
    }
    pub(crate) fn proxy_keys(&mut self, o: ObjId) -> Res<Vec<Key>> {
        let name = names::ownKeys;
        let (handler, target, f) = self.trap(o, name)?;
        let Some(f) = f else {
            return self.deeper(|vm| vm.own_keys(target));
        };
        let r = self.call(f, handler, &[Value::Obj(target)])?;
        let Value::Obj(list) = r else {
            return self.broken(name, "gave no list");
        };
        let len = self.length_of(list)?;
        let mut keys = vec![];
        let mut seen = HashSet::new();
        let mut i = 0.0;
        while i < len {
            let k = self.key_from(i);
            let v = self.get(list, k)?;
            if !matches!(v, Value::Str(_) | Value::Sym(_)) {
                return self.broken(name, "gave something that is no name");
            }
            self.heap.temps.push(v);
            let k = self.to_key(v)?;
            if !seen.insert(k) {
                return self.broken(name, "gave a name twice");
            }
            keys.push(k);
            i += 1.0;
        }
        let extensible = self.is_extensible(target)?;
        let own = self.own_keys(target)?;
        let mut others = vec![];
        for k in own {
            let fixed = self.get_own(target, k)?.is_some_and(|p| p.attrs & C == 0);
            if fixed || !extensible {
                if !seen.remove(&k) {
                    return self.broken(name, "leaves out a name that cannot go away");
                }
            } else {
                others.push(k);
            }
        }
        if !extensible && !seen.is_empty() {
            return self.broken(name, "gave a name that the target does not have");
        }
        Ok(keys)
    }
    pub(crate) fn proxy_call(&mut self, o: ObjId, this: Value, args: Vec<Value>) -> Res {
        let (handler, target, f) = self.trap(o, names::apply)?;
        let Some(f) = f else {
            return self.call(Value::Obj(target), this, &args);
        };
        let list = Value::Obj(self.new_array(args));
        self.call(f, handler, &[Value::Obj(target), this, list])
    }
    pub(crate) fn proxy_construct(&mut self, o: ObjId, args: Vec<Value>, new_target: ObjId) -> Res {
        let (handler, target, f) = self.trap(o, names::construct)?;
        let Some(f) = f else {
            return self.construct(target, &args, new_target).map(Value::Obj);
        };
        let list = Value::Obj(self.new_array(args));
        let args = [Value::Obj(target), list, Value::Obj(new_target)];
        let r = self.call(f, handler, &args)?;
        if !r.is_object() {
            return self.broken(names::construct, "gave no object");
        }
        Ok(r)
    }
}
