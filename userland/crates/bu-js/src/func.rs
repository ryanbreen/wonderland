//! Functions, classes, private names, and `arguments`, as the interpreter makes them.
use crate::{
    builtins::{sym, P},
    code::{Code, Ic, Template},
    heap::*,
    kinds::*,
    names,
    object::Desc,
    value::*,
    vm::Vm,
};
use std::rc::Rc;

impl Vm {
    pub(crate) fn new_function(&mut self, code: &Rc<Code>, env: EnvId) -> ObjId {
        let p = match (code.is_async, code.generator) {
            (false, false) => P::Function,
            (true, false) => P::AsyncFunction,
            (false, true) => P::GeneratorFunction,
            (true, true) => P::AsyncGeneratorFunction,
        };
        let kind = Kind::Func {
            env,
            code: code.clone(),
        };
        let o = self.alloc(p, kind);
        let realm = self.realm;
        let object = self.heap.m(o);
        object.realm = realm;
        object.flags |= LAZY
            | if code.is_constructor() {
                CONSTRUCTOR
            } else {
                0
            };
        o
    }
    pub(crate) fn set_home(&mut self, f: ObjId, home: ObjId) {
        let object = self.heap.m(f);
        match &mut object.kind {
            Kind::Method(m) => m.home = home,
            Kind::Func { env, code } => {
                object.kind = Kind::Method(Box::new(Method {
                    env: *env,
                    code: code.clone(),
                    home,
                    fields: ObjId::NONE,
                }));
            }
            _ => {}
        }
    }
    /// Name a function after the property that it goes to.
    pub(crate) fn set_function_name(&mut self, f: ObjId, key: Key, part: u16) {
        // A class can have a static member of this name, which stays.
        let name = Key::Str(names::name);
        if let Some((v, attrs)) = self.own_plain(f, name) {
            if attrs != C || !matches!(v, Value::Str(names::empty)) {
                return;
            }
        }
        let text = match key {
            Key::Sym(s) => match self.heap.syms[s.at()].description {
                Some(d) if self.heap.syms[s.at()].private => self.heap.str(d).to_text(),
                Some(d) => format!("[{}]", self.heap.str(d).to_text()),
                None => String::new(),
            },
            _ => {
                let v = self.key_value(key);
                let Value::Str(s) = v else { return };
                if part == 0 {
                    self.set_plain(f, name, v);
                    return;
                }
                self.heap.str(s).to_text()
            }
        };
        let prefix = match part {
            1 => "get ",
            2 => "set ",
            _ => "",
        };
        let v = self.text(format!("{prefix}{text}"));
        self.set_plain(f, name, v);
    }
    /// Change the value of a property that is there, whatever its attributes are.
    fn set_plain(&mut self, o: ObjId, key: Key, v: Value) {
        if let Some((at, _)) = self.heap.find(self.heap.o(o).shape, key) {
            self.heap.m(o).slots[at as usize] = v;
        }
    }
    /// A class and its prototype.
    pub(crate) fn new_class(
        &mut self,
        parent: Option<Value>,
        code: &Rc<Code>,
        env: EnvId,
    ) -> Res<(ObjId, ObjId)> {
        let (above, up) = match parent {
            None => (Some(self.proto(P::Object)), self.proto(P::Function)),
            Some(Value::Null) => (None, self.proto(P::Function)),
            Some(v) => {
                if !self.is_constructor(v) {
                    return self.type_error("a class can only extend a constructor or null");
                }
                let Value::Obj(p) = v else {
                    return self.type_error("a class can only extend a constructor or null");
                };
                match self.get(p, Key::Str(names::prototype))? {
                    Value::Obj(o) => (Some(o), p),
                    Value::Null => (None, p),
                    _ => return self.type_error("the parent has a prototype that is no object"),
                }
            }
        };
        let proto = self.alloc_with(above.unwrap_or(ObjId::NONE), Kind::Ordinary);
        let method = Method {
            env,
            code: code.clone(),
            home: proto,
            fields: ObjId::NONE,
        };
        let class = self.alloc_with(up, Kind::Method(Box::new(method)));
        let realm = self.realm;
        let object = self.heap.m(class);
        object.realm = realm;
        object.flags |= CONSTRUCTOR;
        let len = Value::from(u32::from(code.length));
        self.heap.add_prop(class, Key::Str(names::length), len, C);
        self.heap
            .add_prop(class, Key::Str(names::name), Value::Str(code.name), C);
        self.heap
            .add_prop(class, Key::Str(names::prototype), Value::Obj(proto), 0);
        self.heap
            .add_prop(proto, Key::Str(names::constructor), Value::Obj(class), WC);
        Ok((class, proto))
    }
    /// A method, a getter (1), or a setter (2) of an object, which 4 makes one that a loop
    /// over the properties finds.
    pub(crate) fn define_member(&mut self, o: ObjId, key: Key, f: Value, part: u8) -> Res<()> {
        let mut desc = Desc {
            enumerable: Some(part & 4 != 0),
            configurable: Some(true),
            ..Desc::default()
        };
        match part & 3 {
            1 => desc.get = Some(f),
            2 => desc.set = Some(f),
            _ => {
                desc.value = Some(f);
                desc.writable = Some(true);
            }
        }
        self.define_or_throw(o, key, &desc)
    }
    /// Copy what can be enumerated, except for some names.
    pub(crate) fn copy_props(&mut self, to: ObjId, from: Value, skip: &[Key]) -> Res<()> {
        if from.is_nullish() {
            return Ok(());
        }
        let from = self.to_object(from)?;
        for key in self.own_keys(from)? {
            self.turn()?;
            if skip.contains(&key) {
                continue;
            }
            if let Some(p) = self.get_own(from, key)? {
                if p.attrs & E != 0 {
                    let v = self.get(from, key)?;
                    self.create(to, key, v)?;
                }
            }
        }
        Ok(())
    }
    pub(crate) fn push_all(&mut self, to: Value, from: Value) -> Res<()> {
        if let Some(o) = self.plain_iterable(from) {
            let len = self.heap.o(o).elems.len();
            self.room(len * size_of::<Value>())?;
            for i in 0..len {
                self.turn()?;
                let v = self.heap.o(o).elems[i];
                self.push_elem(to, if v.is_empty() { Value::Undefined } else { v });
            }
            return Ok(());
        }
        self.iterate(from, |vm, v| {
            vm.push_more(to, v)?;
            Ok(true)
        })
    }
    /// The object that a tag gets, which is the same each time.
    pub(crate) fn template_object(&mut self, t: &Template) -> Value {
        if !t.object.get().is_empty() {
            return t.object.get();
        }
        let raw = t.texts.iter().map(|t| Value::Str(t.1)).collect();
        let cooked = t
            .texts
            .iter()
            .map(|t| t.0.map_or(Value::Undefined, Value::Str));
        let cooked = cooked.collect();
        let (raw, o) = (self.new_array(raw), self.new_array(cooked));
        self.heap
            .add_prop(o, Key::Str(names::raw), Value::Obj(raw), 0);
        for o in [raw, o] {
            // Two new arrays refuse nothing.
            let _ = self.set_integrity(o, true);
        }
        t.object.set(Value::Obj(o));
        Value::Obj(o)
    }
    pub(crate) fn new_arguments(&mut self, mapped: bool, env: EnvId) -> Value {
        let Some(frame) = self.frames.last() else {
            return Value::Undefined;
        };
        let (mut args, func, code) = (frame.args.clone(), frame.func, frame.code.clone());
        let len = args.len();
        let kind = if mapped && !code.mapped.is_empty() {
            let mut slots = code.mapped[..len.min(code.mapped.len())].to_vec();
            for (slot, v) in slots.iter_mut().zip(&mut args) {
                if *slot != u32::MAX {
                    *v = Value::Empty;
                }
            }
            slots.resize(len, u32::MAX);
            Kind::Mapped(Box::new(Mapped { env, slots }))
        } else {
            Kind::Arguments
        };
        let o = self.alloc(P::Object, kind);
        self.heap.charge(16 * len);
        self.heap.m(o).elems = args;
        self.heap
            .add_prop(o, Key::Str(names::length), Value::from(len), WC);
        let values = self.here().array_values;
        let iterator = Key::Sym(self.sym(sym::iterator));
        if mapped {
            self.heap
                .add_prop(o, Key::Str(names::callee), Value::Obj(func), WC);
        }
        self.heap.add_prop(o, iterator, Value::Obj(values), WC);
        if !mapped {
            let f = Some(Value::Obj(self.here().thrower));
            let desc = Desc {
                get: f,
                set: f,
                enumerable: Some(false),
                configurable: Some(false),
                ..Desc::default()
            };
            // The object is new and takes it.
            let _ = self.define_own(o, Key::Str(names::callee), &desc);
        }
        Value::Obj(o)
    }

    // Private names.

    pub(crate) fn find_private(&mut self, o: ObjId, key: Value) -> Option<(u32, u8)> {
        let Value::Sym(s) = key else { return None };
        self.heap.find(self.heap.o(o).shape, Key::Sym(s))
    }
    fn private_error<T>(&mut self, key: Value, what: &str) -> Res<T> {
        let name = match key {
            Value::Sym(s) => self.key_text(Key::Sym(s)),
            _ => "a private name".into(),
        };
        self.type_error(format_args!("{name} {what}"))
    }
    pub(crate) fn get_private(&mut self, target: Value, key: Value) -> Res {
        let found = target
            .obj()
            .and_then(|o| Some((o, self.find_private(o, key)?)));
        let Some((o, (at, attrs))) = found else {
            return self.private_error(key, "is not in this object");
        };
        let raw = self.heap.o(o).slots[at as usize];
        if attrs & ACCESSOR != 0 {
            if let Some(Kind::Accessor { get, .. }) = raw.obj().map(|o| &self.heap.o(o).kind) {
                if *get == ObjId::NONE {
                    return self.private_error(key, "has no getter");
                }
                let get = Value::Obj(*get);
                return self.call(get, target, &[]);
            }
        }
        Ok(raw)
    }
    pub(crate) fn set_private(&mut self, target: Value, key: Value, v: Value) -> Res<()> {
        let found = target
            .obj()
            .and_then(|o| Some((o, self.find_private(o, key)?)));
        let Some((o, (at, attrs))) = found else {
            return self.private_error(key, "is not in this object");
        };
        if attrs & ACCESSOR != 0 {
            let raw = self.heap.o(o).slots[at as usize];
            if let Some(Kind::Accessor { set, .. }) = raw.obj().map(|o| &self.heap.o(o).kind) {
                if *set == ObjId::NONE {
                    return self.private_error(key, "has no setter");
                }
                let set = Value::Obj(*set);
                self.call(set, target, &[v])?;
                return Ok(());
            }
        }
        if attrs & W == 0 {
            return self.private_error(key, "is a method and cannot be written to");
        }
        self.heap.m(o).slots[at as usize] = v;
        Ok(())
    }
    /// Give an object a private method (0), getter (1), setter (2), or field (3).
    pub(crate) fn define_private(&mut self, o: Value, key: Value, v: Value, part: u8) -> Res<()> {
        let (Value::Obj(o), Value::Sym(s)) = (o, key) else {
            return self.type_error("only an object has private names");
        };
        let k = Key::Sym(s);
        if self.heap.o(o).flags & LAZY != 0 {
            self.settle(o);
        }
        let old = self.find_private(o, key);
        if part == 0 || part == 3 {
            if old.is_some() {
                return self.private_error(key, "is in this object already");
            }
            self.heap.add_prop(o, k, v, if part == 3 { W } else { 0 });
            return Ok(());
        }
        let f = v.obj().unwrap_or(ObjId::NONE);
        if let Some((at, attrs)) = old {
            let raw = self.heap.o(o).slots[at as usize];
            if let (true, Some(pair)) = (attrs & ACCESSOR != 0, raw.obj()) {
                if let Kind::Accessor { get, set } = &mut self.heap.m(pair).kind {
                    let place = if part == 1 { get } else { set };
                    if *place == ObjId::NONE {
                        *place = f;
                        return Ok(());
                    }
                }
            }
            return self.private_error(key, "is in this object already");
        }
        let (get, set) = if part == 1 {
            (f, ObjId::NONE)
        } else {
            (ObjId::NONE, f)
        };
        let pair = self.alloc(P::Object, Kind::Accessor { get, set });
        self.heap.add_prop(o, k, Value::Obj(pair), ACCESSOR);
        Ok(())
    }

    // Global variables.

    pub(crate) fn get_global(&mut self, ic: &Ic) -> Res {
        let Key::Str(name) = ic.key else {
            return Ok(Value::Undefined);
        };
        let realm = self.here();
        if let Some((at, _)) = realm.lexical.get(&name) {
            let v = realm.values[*at as usize];
            if v.is_empty() {
                return self.no_value_yet(name);
            }
            ic.seen.set(crate::code::Seen {
                holder: crate::interp::LEXICAL,
                slot: *at,
                ..crate::code::Seen::NOTHING
            });
            return Ok(v);
        }
        let global = realm.global;
        if !self.has(global, ic.key)? {
            return self.not_defined(name);
        }
        self.get_prop(Value::Obj(global), ic)
    }
    pub(crate) fn not_defined<T>(&mut self, name: StrId) -> Res<T> {
        let name = self.heap.peek(name);
        self.throw(
            crate::code::ErrorKind::Reference,
            format_args!("{name} is not defined"),
        )
    }
    pub(crate) fn typeof_global(&mut self, key: Key) -> Res {
        if let Key::Str(name) = key {
            let realm = self.here();
            if let Some((at, _)) = realm.lexical.get(&name) {
                let v = realm.values[*at as usize];
                if v.is_empty() {
                    return self.no_value_yet(name);
                }
                return Ok(Value::Str(self.type_of(v)));
            }
        }
        let global = self.global();
        let v = self.get(global, key)?;
        Ok(Value::Str(self.type_of(v)))
    }
    pub(crate) fn set_global(&mut self, ic: &Ic, v: Value, strict: bool) -> Res<()> {
        let Key::Str(name) = ic.key else {
            return Ok(());
        };
        let realm = self.realm as usize;
        if let Some((at, constant)) = self.realms[realm].lexical.get(&name).copied() {
            let place = &mut self.realms[realm].values[at as usize];
            if place.is_empty() {
                return self.no_value_yet(name);
            }
            if constant {
                let name = self.heap.peek(name);
                return self.type_error(format_args!("{name} is constant"));
            }
            *place = v;
            return Ok(());
        }
        let global = self.global();
        if strict && !self.has(global, ic.key)? {
            return self.not_defined(name);
        }
        // Only a plain write is remembered: `SetGlobal` knows no other.
        self.set_prop(Value::Obj(global), v, ic, strict)?;
        if ic.seen.get().holder != u32::MAX {
            ic.seen.set(crate::code::Seen::NOTHING);
        }
        Ok(())
    }
    pub(crate) fn init_global(&mut self, name: StrId, v: Value) {
        let realm = &mut self.realms[self.realm as usize];
        if let Some((at, _)) = realm.lexical.get(&name) {
            realm.values[*at as usize] = v;
        }
    }
}
