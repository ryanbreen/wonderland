//! What can be done with an object (section 6.1.7.2), for ordinary and for exotic ones.
use crate::{
    builtins::P,
    code::{Ic, Seen},
    heap::*,
    kinds::*,
    names,
    value::*,
    vm::Vm,
};

/// A property as a program describes it, where parts can be missing.
#[derive(Clone, Copy, Default, Debug)]
pub struct Desc {
    pub value: Option<Value>,
    pub get: Option<Value>,
    pub set: Option<Value>,
    pub writable: Option<bool>,
    pub enumerable: Option<bool>,
    pub configurable: Option<bool>,
}
impl Desc {
    pub fn data(value: Value, attrs: u8) -> Self {
        Self {
            value: Some(value),
            writable: Some(attrs & W != 0),
            enumerable: Some(attrs & E != 0),
            configurable: Some(attrs & C != 0),
            ..Self::default()
        }
    }
    pub fn is_accessor(&self) -> bool {
        self.get.is_some() || self.set.is_some()
    }
    fn is_data(&self) -> bool {
        self.value.is_some() || self.writable.is_some()
    }
}
/// A property that is there. An accessor has its functions in `value` and `set`.
#[derive(Clone, Copy, Debug)]
pub struct Prop {
    pub value: Value,
    pub set: Value,
    pub attrs: u8,
}
impl Prop {
    pub fn is_accessor(&self) -> bool {
        self.attrs & ACCESSOR != 0
    }
    pub fn desc(&self) -> Desc {
        if self.is_accessor() {
            return Desc {
                get: Some(self.value),
                set: Some(self.set),
                enumerable: Some(self.attrs & E != 0),
                configurable: Some(self.attrs & C != 0),
                ..Desc::default()
            };
        }
        Desc::data(self.value, self.attrs)
    }
}

/// The bit of a remembered place that says that a getter is there.
pub const GETTER: u32 = 1 << 31;
/// The most elements that an array gets at once because one far away was written.
const GAP: u32 = 1 << 16;

impl Vm {
    /// Whether what a prototype has under this name can be remembered by the shape of the
    /// object that was asked. Some objects have these without a word about it in their shape,
    /// and to a typed array every number is one of its own.
    fn is_plain_key(&self, key: Key) -> bool {
        let special = Key::Str(names::length) == key
            || Key::Str(names::name) == key
            || Key::Str(names::prototype) == key;
        !special && !self.is_numeric(key)
    }
    pub(crate) fn key(&mut self, name: &str) -> Key {
        self.heap.key(name)
    }

    /// The raw place of a property: its value, or the pair of its functions.
    pub(crate) fn own_raw(&mut self, o: ObjId, key: Key) -> Option<(Value, u8)> {
        let object = self.heap.o(o);
        match key {
            Key::Idx(i) => {
                if let Some(v) = object.elems.get(i as usize) {
                    if !v.is_empty() {
                        return Some((*v, elems_attrs(object.flags)));
                    }
                }
                let row = if object.flags & SPARSE != 0 {
                    self.heap.sparse.get(&o).and_then(|s| s.get(&i)).copied()
                } else {
                    None
                };
                match &object.kind {
                    Kind::String(s) => {
                        let s = *s;
                        if let Some(u) = self.heap.unit_at(s, i as usize) {
                            return Some((Value::Str(self.heap.unit(u)), E));
                        }
                    }
                    Kind::Mapped(m) => {
                        if let Some(slot) = m.slots.get(i as usize).filter(|s| **s != u32::MAX) {
                            let v = self.heap.envs[m.env.at()].vars[*slot as usize];
                            return Some((v, row.map_or(WEC, |r| r.1)));
                        }
                    }
                    Kind::Typed(_) => return self.typed_get(o, i as usize).map(|v| (v, WEC)),
                    _ => {}
                }
                row
            }
            Key::Str(names::length) => match object.kind {
                Kind::Array { len, fixed } => Some((Value::from(len), if fixed { 0 } else { W })),
                Kind::String(s) => Some((Value::from(self.heap.len(s)), 0)),
                _ => self.own_named(o, key),
            },
            _ => self.own_named(o, key),
        }
    }
    fn own_named(&mut self, o: ObjId, key: Key) -> Option<(Value, u8)> {
        let object = self.heap.o(o);
        if object.flags & LAZY != 0
            && matches!(
                key,
                Key::Str(names::length | names::name | names::prototype)
            )
        {
            self.settle(o);
        }
        let (at, attrs) = self.heap.find(self.heap.o(o).shape, key)?;
        Some((self.heap.o(o).slots[at as usize], attrs))
    }
    /// The value and attributes of a property of an object that runs no code when asked.
    pub(crate) fn own_plain(&mut self, o: ObjId, key: Key) -> Option<(Value, u8)> {
        match self.heap.o(o).kind {
            Kind::Proxy(_) | Kind::Namespace(_) => None,
            _ => self.own_raw(o, key),
        }
    }
    /// Give a function the properties that nobody asked for until now.
    #[cold]
    pub(crate) fn settle(&mut self, o: ObjId) {
        self.heap.m(o).flags &= !LAZY;
        let realm = std::mem::replace(&mut self.realm, self.heap.o(o).realm);
        let (len, name, proto) = match &self.heap.o(o).kind {
            Kind::Native(def) => {
                let (len, name) = (def.len, def.name);
                let name = self.def_name(name);
                (len.into(), name, None)
            }
            Kind::Host(f) => (f.len.into(), f.name, None),
            Kind::Func { code, .. } => (code.length, code.name, Some(code.clone())),
            Kind::Method(m) => (m.code.length, m.code.name, Some(m.code.clone())),
            _ => (0, names::empty, None),
        };
        self.heap
            .add_prop(o, Key::Str(names::length), Value::from(u32::from(len)), C);
        self.heap
            .add_prop(o, Key::Str(names::name), Value::Str(name), C);
        if let Some(code) = proto {
            let made = if code.generator {
                let p = if code.is_async {
                    P::AsyncGenerator
                } else {
                    P::Generator
                };
                Some(self.alloc(p, Kind::Ordinary))
            } else if code.is_constructor() && !code.is_class() {
                let p = self.new_object();
                self.heap
                    .add_prop(p, Key::Str(names::constructor), Value::Obj(o), WC);
                Some(p)
            } else {
                None
            };
            if let Some(p) = made {
                self.heap
                    .add_prop(o, Key::Str(names::prototype), Value::Obj(p), W);
            }
        }
        self.realm = realm;
    }
    /// The function name of a library entry: `@@iterator` is `[Symbol.iterator]`.
    pub(crate) fn def_name(&mut self, name: &str) -> StrId {
        let text = match name.split_once("@@") {
            Some((before, symbol)) => format!("{before}[Symbol.{symbol}]"),
            None => name.to_owned(),
        };
        self.heap.intern(text.as_str())
    }
    pub(crate) fn open(&self, raw: Value, attrs: u8) -> Prop {
        if attrs & ACCESSOR != 0 {
            if let Some(Kind::Accessor { get, set }) = raw.obj().map(|o| &self.heap.o(o).kind) {
                let value = |o: ObjId| Value::from_obj((o != ObjId::NONE).then_some(o));
                return Prop {
                    value: value(*get),
                    set: value(*set),
                    attrs,
                };
            }
        }
        Prop {
            value: raw,
            set: Value::Undefined,
            attrs,
        }
    }
    pub(crate) fn get_own(&mut self, o: ObjId, key: Key) -> Res<Option<Prop>> {
        match &self.heap.o(o).kind {
            Kind::Proxy(_) => self.proxy_get_own(o, key),
            Kind::Namespace(n) => {
                if let Some(at) = self.export_at(n, key) {
                    let place = n.exports[at].1;
                    let name = match key {
                        Key::Str(name) => name,
                        _ => names::empty,
                    };
                    let value = self.read_ref(place, name)?;
                    return Ok(Some(Prop {
                        value,
                        set: Value::Undefined,
                        attrs: W | E,
                    }));
                }
                Ok(self.own_raw(o, key).map(|(v, attrs)| self.open(v, attrs)))
            }
            Kind::Outside(b) if b.exotic => {
                let first = self.answers_at(o) == Some(true);
                self.get_own_outside(o, key, first)
            }
            _ => Ok(self.own_raw(o, key).map(|(v, attrs)| self.open(v, attrs))),
        }
    }
    pub(crate) fn export_at(&self, n: &Namespace, key: Key) -> Option<usize> {
        n.exports.iter().position(|e| e.0 == key)
    }
    /// The value of a variable of a module.
    pub(crate) fn read_ref(&mut self, place: Value, name: StrId) -> Res {
        match place {
            Value::Ref(env, slot) => match self.heap.envs[env.at()].vars[slot as usize] {
                Value::Empty => self.no_value_yet(name),
                v @ Value::Ref(..) => self.read_ref(v, name),
                v => Ok(v),
            },
            v => Ok(v),
        }
    }

    // Reading.

    pub fn get(&mut self, o: ObjId, key: Key) -> Res {
        self.get_with(o, key, Value::Obj(o))
    }
    pub fn get_name(&mut self, o: ObjId, name: &str) -> Res {
        let key = self.heap.key(name);
        self.get(o, key)
    }
    pub(crate) fn get_with(&mut self, o: ObjId, key: Key, receiver: Value) -> Res {
        let mut at = o;
        // One that is asked when nothing else has the name.
        let mut last = None;
        loop {
            match &self.heap.o(at).kind {
                Kind::Proxy(_) => return self.proxy_get(at, key, receiver),
                Kind::Outside(b) if b.exotic => {
                    if self.answers_at(at) == Some(true) || matches!(key, Key::Idx(_)) {
                        if let Some(p) = self.ask(at, key)? {
                            return Ok(p.value);
                        }
                    } else {
                        last = last.or(Some(at));
                    }
                }
                Kind::Namespace(_) => {
                    let p = self.get_own(at, key)?;
                    return Ok(p.map_or(Value::Undefined, |p| p.value));
                }
                Kind::Typed(_) if self.is_numeric(key) => {
                    let v = self.own_raw(at, key);
                    return Ok(v.map_or(Value::Undefined, |v| v.0));
                }
                _ => {}
            }
            if let Some((raw, attrs)) = self.own_raw(at, key) {
                if attrs & ACCESSOR != 0 {
                    return self.call_getter(raw, receiver);
                }
                // It may leave the object while the caller still has it.
                if !matches!(raw, Value::Num(_) | Value::Bool(_) | Value::Undefined) {
                    self.heap.temps.push(raw);
                }
                return Ok(raw);
            }
            at = self.heap.proto(at);
            if at == ObjId::NONE {
                let found = match last {
                    Some(last) => self.ask(last, key)?,
                    None => None,
                };
                if found.is_none() && self.on_missing.is_some() {
                    self.tell_missing(o, key);
                }
                return Ok(found.map_or(Value::Undefined, |p| p.value));
            }
        }
    }
    pub(crate) fn call_getter(&mut self, pair: Value, receiver: Value) -> Res {
        let get = self.open(pair, ACCESSOR).value;
        if get.is_undefined() {
            return Ok(Value::Undefined);
        }
        self.call(get, receiver, &[])
    }
    /// Whether a typed array takes this for an index, though it may be none that it has.
    fn is_numeric(&self, key: Key) -> bool {
        match key {
            Key::Idx(_) => true,
            Key::Sym(_) => false,
            Key::Str(s) => {
                let Some(text) = self.heap.flat(s) else {
                    return false;
                };
                let starts = |u: u16| matches!(u, 45 | 48..=57 | 73 | 78);
                if !text.get(0).is_some_and(starts) {
                    return false;
                }
                text.is("-0") || {
                    let n = crate::number::parse(text);
                    text.is(&crate::number::to_text(n))
                }
            }
        }
    }
    /// Where a primitive value looks for its properties.
    pub(crate) fn proto_of(&self, v: Value) -> Option<ObjId> {
        Some(self.proto(match v {
            Value::Str(_) => P::String,
            Value::Num(_) => P::Number,
            Value::Bool(_) => P::Boolean,
            Value::Sym(_) => P::Symbol,
            Value::Big(_) => P::BigInt,
            _ => return None,
        }))
    }
    /// A property of any value.
    pub(crate) fn get_of(&mut self, v: Value, key: Key) -> Res {
        if let Value::Obj(o) = v {
            return self.get(o, key);
        }
        if let Value::Str(s) = v {
            match key {
                Key::Str(names::length) => return Ok(Value::from(self.heap.len(s))),
                Key::Idx(i) => {
                    if let Some(u) = self.heap.unit_at(s, i as usize) {
                        return Ok(Value::Str(self.heap.unit(u)));
                    }
                }
                _ => {}
            }
        }
        match self.proto_of(v) {
            Some(p) => self.get_with(p, key, v),
            None => {
                let what = if matches!(v, Value::Null) {
                    "null"
                } else {
                    "undefined"
                };
                let name = self.key_text(key);
                self.type_error(format_args!("cannot read property {name} of {what}"))
            }
        }
    }
    /// A method of a value, or None if there is none.
    pub(crate) fn method(&mut self, v: Value, key: Key) -> Res<Option<Value>> {
        let f = self.get_of(v, key)?;
        if f.is_nullish() {
            return Ok(None);
        }
        if !self.is_callable(f) {
            let name = self.key_text(key);
            return self.type_error(format_args!("{name} is not a function"));
        }
        Ok(Some(f))
    }
    /// The instruction that reads a property, when its place remembers nothing that fits.
    pub(crate) fn get_prop(&mut self, v: Value, ic: &Ic) -> Res {
        let key = ic.key;
        let first = match v {
            Value::Obj(o) => o,
            Value::Str(s) if key == Key::Str(names::length) => {
                return Ok(Value::from(self.heap.len(s)))
            }
            _ => match self.proto_of(v) {
                Some(p) => p,
                None => return self.get_of(v, key),
            },
        };
        let mut at = first;
        let mut last = None;
        loop {
            let object = self.heap.o(at);
            match object.kind {
                Kind::Proxy(_) | Kind::Namespace(_) | Kind::Typed(_) => {
                    return self.get_with(at, key, v)
                }
                // What it or its prototypes have goes first, so a place can remember that.
                Kind::Outside(ref b) if b.exotic => {
                    if self.answers_at(at) == Some(true) || matches!(key, Key::Idx(_)) {
                        return self.get_with(at, key, v);
                    }
                    last = last.or(Some(at));
                }
                Kind::Array { len, .. } if key == Key::Str(names::length) => {
                    return Ok(Value::from(len))
                }
                Kind::String(_) if key == Key::Str(names::length) => {
                    return self.get_with(at, key, v)
                }
                _ => {}
            }
            if object.flags & LAZY != 0 && !self.is_plain_key(key) {
                self.settle(at);
            }
            if let Some((slot, attrs)) = self.heap.find(self.heap.o(at).shape, key) {
                let raw = self.heap.o(at).slots[slot as usize];
                let flag = if attrs & ACCESSOR != 0 { GETTER } else { 0 };
                let shape = self.heap.o(first).shape;
                if at == first {
                    ic.seen.set(Seen {
                        shape,
                        holder: u32::MAX,
                        slot: slot | flag,
                        epoch: 0,
                    });
                } else if !self.heap.shapes[shape.at()].dict && self.is_plain_key(key) {
                    ic.seen.set(Seen {
                        shape,
                        holder: at.0,
                        slot: slot | flag,
                        epoch: self.heap.epoch,
                    });
                }
                if flag != 0 {
                    return self.call_getter(raw, v);
                }
                return Ok(raw);
            }
            at = self.heap.proto(at);
            if at == ObjId::NONE {
                let found = match last {
                    Some(last) => self.ask(last, key)?,
                    None => None,
                };
                if found.is_none() && self.on_missing.is_some() {
                    self.tell_missing(first, key);
                }
                return Ok(found.map_or(Value::Undefined, |p| p.value));
            }
        }
    }
    pub(crate) fn has(&mut self, o: ObjId, key: Key) -> Res<bool> {
        let mut at = o;
        let mut last = None;
        loop {
            match &self.heap.o(at).kind {
                Kind::Proxy(_) => return self.proxy_has(at, key),
                Kind::Outside(b) if b.exotic => {
                    if self.answers_at(at) == Some(true) || matches!(key, Key::Idx(_)) {
                        if self.ask(at, key)?.is_some() {
                            return Ok(true);
                        }
                    } else {
                        last = last.or(Some(at));
                    }
                }
                Kind::Namespace(n) => {
                    if !matches!(key, Key::Sym(_)) {
                        return Ok(self.export_at(n, key).is_some());
                    }
                }
                Kind::Typed(_) if self.is_numeric(key) => {
                    return Ok(self.own_raw(at, key).is_some())
                }
                _ => {}
            }
            if self.own_raw(at, key).is_some() {
                return Ok(true);
            }
            at = self.heap.proto(at);
            if at == ObjId::NONE {
                return match last {
                    Some(last) => Ok(self.ask(last, key)?.is_some()),
                    None => Ok(false),
                };
            }
        }
    }

    // Writing.

    /// Assign, and throw if that is not possible.
    pub fn put(&mut self, o: ObjId, key: Key, v: Value) -> Res<()> {
        if self.set_with(o, key, v, Value::Obj(o))? {
            return Ok(());
        }
        self.cannot_write(key)
    }
    pub(crate) fn cannot_write<T>(&mut self, key: Key) -> Res<T> {
        let name = self.key_text(key);
        self.type_error(format_args!("property {name} cannot be written to"))
    }
    pub(crate) fn set_with(&mut self, o: ObjId, key: Key, v: Value, receiver: Value) -> Res<bool> {
        let mut at = o;
        loop {
            match &self.heap.o(at).kind {
                Kind::Proxy(_) => return self.proxy_set(at, key, v, receiver),
                Kind::Outside(b) if b.exotic && receiver.obj() == Some(at) => {
                    if let Some(done) = self.tell(at, key, v)? {
                        return Ok(done);
                    }
                }
                Kind::Namespace(_) => return Ok(false),
                Kind::Typed(_) if self.is_numeric(key) => {
                    if receiver.obj() == Some(at) {
                        self.typed_set(at, key, v)?;
                        return Ok(true);
                    }
                    if self.own_raw(at, key).is_none() {
                        return Ok(true);
                    }
                }
                _ => {}
            }
            if let Some((raw, attrs)) = self.own_raw(at, key) {
                if attrs & ACCESSOR != 0 {
                    let set = self.open(raw, attrs).set;
                    if set.is_undefined() {
                        return Ok(false);
                    }
                    self.call(set, receiver, &[v])?;
                    return Ok(true);
                }
                if attrs & W == 0 {
                    return Ok(false);
                }
                if receiver.obj() == Some(at) {
                    return self.write_own(at, key, v);
                }
                break;
            }
            at = self.heap.proto(at);
            if at == ObjId::NONE {
                break;
            }
        }
        let Value::Obj(r) = receiver else {
            return Ok(false);
        };
        if r == o && at != r && !self.is_exotic(r) {
            return Ok(self.add_new(r, key, v));
        }
        match self.get_own(r, key)? {
            Some(p) => {
                if p.is_accessor() || p.attrs & W == 0 {
                    return Ok(false);
                }
                let desc = Desc {
                    value: Some(v),
                    ..Desc::default()
                };
                self.define_own(r, key, &desc)
            }
            None => self.define_own(r, key, &Desc::data(v, WEC)),
        }
    }
    fn is_exotic(&self, o: ObjId) -> bool {
        match &self.heap.o(o).kind {
            Kind::Proxy(_) | Kind::Namespace(_) | Kind::Typed(_) => true,
            Kind::Outside(b) => b.exotic,
            _ => false,
        }
    }
    /// Write to a property that is there, and writable, and no accessor.
    fn write_own(&mut self, o: ObjId, key: Key, v: Value) -> Res<bool> {
        if let Key::Idx(i) = key {
            if let Kind::Mapped(m) = &self.heap.o(o).kind {
                if let Some(slot) = m.slots.get(i as usize).filter(|s| **s != u32::MAX) {
                    let (env, slot) = (m.env, *slot);
                    self.heap.envs[env.at()].vars[slot as usize] = v;
                    return Ok(true);
                }
            }
            let object = self.heap.m(o);
            if let Some(place) = object.elems.get_mut(i as usize) {
                if !place.is_empty() {
                    *place = v;
                    return Ok(true);
                }
            }
            if let Some(row) = self.heap.sparse.get_mut(&o).and_then(|s| s.get_mut(&i)) {
                row.0 = v;
            }
            return Ok(true);
        }
        if key == Key::Str(names::length) && matches!(self.heap.o(o).kind, Kind::Array { .. }) {
            let desc = Desc {
                value: Some(v),
                ..Desc::default()
            };
            return self.define_length(o, &desc);
        }
        if let Some((at, _)) = self.heap.find(self.heap.o(o).shape, key) {
            self.heap.m(o).slots[at as usize] = v;
        }
        Ok(true)
    }
    /// Add a property that is not there to an object that is not exotic in how it does so.
    fn add_new(&mut self, o: ObjId, key: Key, v: Value) -> bool {
        if self.heap.o(o).flags & FROZEN_SHUT != 0 {
            return false;
        }
        match key {
            Key::Idx(i) => self.add_elem(o, i, v, WEC),
            _ => {
                if self.heap.o(o).flags & LAZY != 0 {
                    self.settle(o);
                    // It may be one of those that a function has.
                    if self.own_raw(o, key).is_some() {
                        return self.write_own(o, key, v).unwrap_or(false);
                    }
                }
                self.heap.add_prop(o, key, v, WEC);
                true
            }
        }
    }
    /// Add an element that is not there.
    fn add_elem(&mut self, o: ObjId, i: u32, v: Value, attrs: u8) -> bool {
        self.heap.touched(o);
        let mut wanted = 0;
        if let Kind::Array { len, fixed } = &mut self.heap.m(o).kind {
            if i >= *len {
                if *fixed {
                    return false;
                }
                *len = i + 1;
            }
            wanted = *len;
        }
        let object = self.heap.m(o);
        let count = object.elems.len() as u32;
        let near = i < GAP
            || i / 4 <= count && i < 1 << 21
            || i <= count.saturating_add(count / 4)
            || i < wanted && wanted <= 1 << 21 && object.flags & SPARSE == 0;
        if attrs == WEC && near && object.flags & (ELEMS_FROZEN | ELEMS_SEALED) == 0 {
            if i < count {
                object.elems[i as usize] = v;
                return true;
            }
            if i > count {
                object.elems.resize(i as usize, Value::Empty);
            }
            object.elems.push(v);
            self.heap.charge((i - count + 1) as usize * 16);
            return true;
        }
        if i < count {
            object.elems[i as usize] = Value::Empty;
        }
        object.flags |= SPARSE;
        self.heap.charge(48);
        self.heap.sparse.entry(o).or_default().insert(i, (v, attrs));
        true
    }
    /// The instruction that writes a property, when its place remembers nothing that fits.
    pub(crate) fn set_prop(&mut self, target: Value, v: Value, ic: &Ic, strict: bool) -> Res<()> {
        let key = ic.key;
        let Value::Obj(o) = target else {
            return self.set_of(target, key, v, strict);
        };
        let shape = self.heap.o(o).shape;
        if let Some((slot, attrs)) = self.heap.find(shape, key) {
            if attrs & (ACCESSOR | W) == W && !self.is_exotic(o) {
                self.heap.m(o).slots[slot as usize] = v;
                ic.seen.set(Seen {
                    shape,
                    holder: u32::MAX,
                    slot,
                    epoch: 0,
                });
                return Ok(());
            }
        }
        if self.set_with(o, key, v, target)? {
            let object = self.heap.o(o);
            let next = object.shape;
            // The new property is the last one of the new shape, if this added it.
            if next != shape
                && object.flags & (IS_PROTO | LAZY | FROZEN_SHUT) == 0
                && self.is_plain_key(key)
                && !self.heap.shapes[next.at()].dict
                && !self.heap.shapes[shape.at()].dict
                && self.heap.shapes[next.at()].count == self.heap.shapes[shape.at()].count + 1
                && self.heap.next_shape(shape, key, WEC) == Some(next)
                && !self.is_exotic(o)
                && self.protos_are_plain(o)
            {
                ic.seen.set(Seen {
                    shape,
                    holder: next.0,
                    slot: 0,
                    epoch: self.heap.epoch,
                });
            }
            return Ok(());
        }
        if strict {
            return self.cannot_write(key);
        }
        Ok(())
    }
    fn protos_are_plain(&self, o: ObjId) -> bool {
        let mut at = self.heap.proto(o);
        while at != ObjId::NONE {
            if self.is_exotic(at) {
                return false;
            }
            at = self.heap.proto(at);
        }
        true
    }
    /// Assign to a property of any value.
    pub(crate) fn set_of(&mut self, target: Value, key: Key, v: Value, strict: bool) -> Res<()> {
        let done = match target {
            Value::Obj(o) => self.set_with(o, key, v, target)?,
            _ => match self.proto_of(target) {
                Some(p) => {
                    let own = matches!(target, Value::Str(_))
                        && (key == Key::Str(names::length) || matches!(key, Key::Idx(_)))
                        && !self.get_of(target, key)?.is_undefined();
                    !own && self.set_with(p, key, v, target)?
                }
                None => {
                    let what = if matches!(target, Value::Null) {
                        "null"
                    } else {
                        "undefined"
                    };
                    let name = self.key_text(key);
                    return self.type_error(format_args!("cannot set property {name} of {what}"));
                }
            },
        };
        if !done && strict {
            return self.cannot_write(key);
        }
        Ok(())
    }

    // Defining.

    fn accessor(&mut self, get: Option<Value>, set: Option<Value>) -> Value {
        let id = |v: Option<Value>| v.and_then(Value::obj).unwrap_or(ObjId::NONE);
        let kind = Kind::Accessor {
            get: id(get),
            set: id(set),
        };
        Value::Obj(self.alloc(P::Object, kind))
    }
    /// Define an own property. The result says whether that was possible.
    pub(crate) fn define_own(&mut self, o: ObjId, key: Key, desc: &Desc) -> Res<bool> {
        match self.heap.o(o).kind {
            Kind::Proxy(_) => return self.proxy_define(o, key, desc),
            Kind::Outside(ref b) if b.exotic => {
                if let Some(done) = self.define_outside(o, key, desc)? {
                    return Ok(done);
                }
            }
            Kind::Namespace(_) => {
                let Some(old) = self.get_own(o, key)? else {
                    return Ok(false);
                };
                if let Key::Sym(_) = key {
                    return Ok(self.define_ordinary(o, key, desc));
                }
                return Ok(desc.configurable != Some(true)
                    && desc.enumerable != Some(false)
                    && !desc.is_accessor()
                    && desc.writable != Some(false)
                    && desc.value.is_none_or(|v| self.same(v, old.value, true)));
            }
            Kind::Array { .. } if key == Key::Str(names::length) => {
                return self.define_length(o, desc)
            }
            Kind::Typed(_) if self.is_numeric(key) => {
                if self.own_raw(o, key).is_none()
                    || desc.configurable == Some(false)
                    || desc.enumerable == Some(false)
                    || desc.writable == Some(false)
                    || desc.is_accessor()
                {
                    return Ok(false);
                }
                if let Some(v) = desc.value {
                    self.typed_set(o, key, v)?;
                }
                return Ok(true);
            }
            Kind::Mapped(_) => {
                if let Key::Idx(i) = key {
                    return Ok(self.define_mapped(o, i, desc));
                }
            }
            _ => {}
        }
        Ok(self.define_ordinary(o, key, desc))
    }
    /// An element of a sloppy `arguments`, which can be a parameter too.
    fn define_mapped(&mut self, o: ObjId, i: u32, desc: &Desc) -> bool {
        let slot = match &self.heap.o(o).kind {
            Kind::Mapped(m) => m.slots.get(i as usize).copied(),
            _ => None,
        };
        let Some(slot) = slot.filter(|s| *s != u32::MAX) else {
            return self.define_ordinary(o, Key::Idx(i), desc);
        };
        let Some((value, attrs)) = self.own_raw(o, Key::Idx(i)) else {
            return false;
        };
        // While this runs, it is an element like any other.
        let place = |vm: &mut Self, to: u32| {
            if let Kind::Mapped(m) = &mut vm.heap.m(o).kind {
                m.slots[i as usize] = to;
            }
        };
        place(self, u32::MAX);
        if let Some(rows) = self.heap.sparse.get_mut(&o) {
            rows.remove(&i);
        }
        self.add_elem(o, i, value, attrs);
        let done = self.define_ordinary(o, Key::Idx(i), desc);
        if done && !desc.is_accessor() {
            if let (Some(v), Kind::Mapped(m)) = (desc.value, &self.heap.o(o).kind) {
                let env = m.env;
                self.heap.envs[env.at()].vars[slot as usize] = v;
            }
        }
        if (!done || !desc.is_accessor()) && desc.writable != Some(false) {
            place(self, slot);
            if let Some(v) = self.heap.m(o).elems.get_mut(i as usize) {
                *v = Value::Empty;
            }
        }
        done
    }
    /// The general case (section 10.1.6.3).
    fn define_ordinary(&mut self, o: ObjId, key: Key, desc: &Desc) -> bool {
        if self.heap.o(o).flags & LAZY != 0 {
            self.settle(o);
        }
        let on = |b: Option<bool>, bit: u8| if b == Some(true) { bit } else { 0 };
        let Some((raw, attrs)) = self.own_raw(o, key) else {
            if self.heap.o(o).flags & FROZEN_SHUT != 0 {
                return false;
            }
            let base = on(desc.enumerable, E) | on(desc.configurable, C);
            let (value, attrs) = if desc.is_accessor() {
                (self.accessor(desc.get, desc.set), base | ACCESSOR)
            } else {
                let value = desc.value.unwrap_or(Value::Undefined);
                (value, base | on(desc.writable, W))
            };
            return match key {
                Key::Idx(i) => self.add_elem(o, i, value, attrs),
                _ => {
                    self.heap.add_prop(o, key, value, attrs);
                    true
                }
            };
        };
        let old = self.open(raw, attrs);
        if attrs & C == 0 {
            if desc.configurable == Some(true)
                || desc.enumerable.is_some_and(|e| e != (attrs & E != 0))
            {
                return false;
            }
            if old.is_accessor() {
                if desc.is_data() {
                    return false;
                }
                if desc.get.is_some_and(|f| !self.same(f, old.value, true))
                    || desc.set.is_some_and(|f| !self.same(f, old.set, true))
                {
                    return false;
                }
            } else {
                if desc.is_accessor() {
                    return false;
                }
                if attrs & W == 0
                    && (desc.writable == Some(true)
                        || desc.value.is_some_and(|v| !self.same(v, raw, true)))
                {
                    return false;
                }
            }
        }
        let keep = |b: Option<bool>, bit: u8| match b {
            Some(true) => bit,
            Some(false) => 0,
            None => attrs & bit,
        };
        let mut next = keep(desc.enumerable, E) | keep(desc.configurable, C);
        let value = if desc.is_accessor() {
            next |= ACCESSOR;
            let get = desc.get.or(old.is_accessor().then_some(old.value));
            let set = desc.set.or(old.is_accessor().then_some(old.set));
            self.accessor(get, set)
        } else if old.is_accessor() && !desc.is_data() {
            next |= ACCESSOR;
            raw
        } else if old.is_accessor() {
            next |= on(desc.writable, W);
            desc.value.unwrap_or(Value::Undefined)
        } else {
            next |= keep(desc.writable, W);
            desc.value.unwrap_or(raw)
        };
        match key {
            Key::Idx(i) => self.replace_elem(o, i, value, attrs, next),
            _ => {
                self.heap.set_attrs(o, key, next);
                if let Some((at, _)) = self.heap.find(self.heap.o(o).shape, key) {
                    self.heap.m(o).slots[at as usize] = value;
                }
            }
        }
        true
    }
    fn replace_elem(&mut self, o: ObjId, i: u32, v: Value, old: u8, attrs: u8) {
        self.heap.touched(o);
        let dense = self
            .heap
            .o(o)
            .elems
            .get(i as usize)
            .is_some_and(|v| !v.is_empty());
        if dense && old == attrs {
            self.heap.m(o).elems[i as usize] = v;
            return;
        }
        if dense {
            self.spread_elems(o);
            self.heap.m(o).elems[i as usize] = Value::Empty;
        }
        self.heap.m(o).flags |= SPARSE;
        self.heap.sparse.entry(o).or_default().insert(i, (v, attrs));
    }
    /// If the dense elements have attributes as a whole, give each its own.
    fn spread_elems(&mut self, o: ObjId) {
        let object = self.heap.m(o);
        let attrs = elems_attrs(object.flags);
        if attrs == WEC {
            return;
        }
        object.flags = object.flags & !(ELEMS_FROZEN | ELEMS_SEALED) | SPARSE;
        let count = object.elems.len();
        let elems = std::mem::replace(&mut object.elems, vec![Value::Empty; count]);
        let rows = self.heap.sparse.entry(o).or_default();
        for (i, v) in (0..).zip(elems) {
            if !v.is_empty() {
                rows.insert(i, (v, attrs));
            }
        }
    }
    /// The length of an array (section 10.4.2.4).
    fn define_length(&mut self, o: ObjId, desc: &Desc) -> Res<bool> {
        let mut wanted = None;
        if let Some(v) = desc.value {
            let n = to_u32(self.to_number(v)?);
            if f64::from(n) != self.to_number(v)? {
                return self.range_error("the length of an array is a whole number below 2^32");
            }
            wanted = Some(n);
        }
        let Kind::Array { len, fixed } = self.heap.o(o).kind else {
            return Ok(false);
        };
        if desc.configurable == Some(true) || desc.enumerable == Some(true) || desc.is_accessor() {
            return Ok(false);
        }
        if fixed && (desc.writable == Some(true) || wanted.is_some_and(|n| n != len)) {
            return Ok(false);
        }
        let done = wanted.is_none_or(|n| self.set_length(o, n));
        if desc.writable == Some(false) {
            if let Kind::Array { fixed, .. } = &mut self.heap.m(o).kind {
                *fixed = true;
            }
        }
        Ok(done)
    }
    /// Cut an array or make it longer. An element that cannot be deleted ends the cut.
    pub(crate) fn set_length(&mut self, o: ObjId, n: u32) -> bool {
        let mut n = n;
        let mut done = true;
        let object = self.heap.o(o);
        if (n as usize) < object.elems.len() && object.flags & (ELEMS_FROZEN | ELEMS_SEALED) != 0 {
            let last = object.elems.iter().rposition(|v| !v.is_empty());
            if let Some(last) = last.filter(|l| *l as u32 >= n) {
                n = last as u32 + 1;
                done = false;
            }
        }
        if object.flags & SPARSE != 0 {
            if let Some(rows) = self.heap.sparse.get_mut(&o) {
                while let Some((i, row)) = rows.last_key_value() {
                    if *i < n {
                        break;
                    }
                    if row.1 & C == 0 {
                        n = *i + 1;
                        done = false;
                        break;
                    }
                    rows.pop_last();
                }
            }
        }
        let object = self.heap.m(o);
        object.elems.truncate(n as usize);
        if let Kind::Array { len, .. } = &mut object.kind {
            *len = n;
        }
        done
    }
    /// Define a property of a plain object that takes everything.
    pub(crate) fn define_plain(&mut self, o: ObjId, key: Key, v: Value, attrs: u8) -> Res<bool> {
        self.define_own(o, key, &Desc::data(v, attrs))
    }
    /// Add a property that everyone sees, or throw.
    pub fn create(&mut self, o: ObjId, key: Key, v: Value) -> Res<()> {
        if let Key::Idx(i) = key {
            // The end of an array is the usual place.
            let object = self.heap.m(o);
            if let Kind::Array { len, fixed: false } = &mut object.kind {
                if *len == i && object.elems.len() as u32 == i && object.flags & FROZEN_SHUT == 0 {
                    *len += 1;
                    object.elems.push(v);
                    self.heap.charge(16);
                    return Ok(());
                }
            }
        }
        if self.define_own(o, key, &Desc::data(v, WEC))? {
            return Ok(());
        }
        let name = self.key_text(key);
        self.type_error(format_args!("property {name} cannot be defined"))
    }
    pub(crate) fn define_or_throw(&mut self, o: ObjId, key: Key, desc: &Desc) -> Res<()> {
        if self.define_own(o, key, desc)? {
            return Ok(());
        }
        let name = self.key_text(key);
        self.type_error(format_args!("property {name} cannot be defined"))
    }
    /// The instruction that gives an object literal or a field its property.
    pub(crate) fn define_field(&mut self, o: ObjId, v: Value, ic: &Ic) -> Res<()> {
        let object = self.heap.o(o);
        let shape = object.shape;
        let simple = matches!(object.kind, Kind::Ordinary) && object.flags & FROZEN_SHUT == 0;
        if simple && self.heap.find(shape, ic.key).is_none() {
            self.heap.add_prop(o, ic.key, v, WEC);
            let next = self.heap.o(o).shape;
            if next != shape && !self.heap.shapes[next.at()].dict {
                ic.seen.set(Seen {
                    shape,
                    holder: next.0,
                    slot: 0,
                    epoch: 0,
                });
            }
            return Ok(());
        }
        self.create(o, ic.key, v)
    }

    // Deleting, listing, and the rest.

    pub(crate) fn delete(&mut self, o: ObjId, key: Key) -> Res<bool> {
        match &self.heap.o(o).kind {
            Kind::Proxy(_) => return self.proxy_delete(o, key),
            Kind::Outside(b) if b.exotic => {
                let first = self.answers_at(o) == Some(true);
                if let Some(done) = self.delete_outside(o, key, first)? {
                    return Ok(done);
                }
            }
            Kind::Namespace(n) => {
                if !matches!(key, Key::Sym(_)) {
                    return Ok(self.export_at(n, key).is_none());
                }
            }
            Kind::Typed(_) if self.is_numeric(key) => return Ok(self.own_raw(o, key).is_none()),
            _ => {}
        }
        let Some((_, attrs)) = self.own_raw(o, key) else {
            return Ok(true);
        };
        if attrs & C == 0 {
            return Ok(false);
        }
        match key {
            Key::Idx(i) => {
                self.heap.touched(o);
                let object = self.heap.m(o);
                if let Kind::Mapped(m) = &mut object.kind {
                    if let Some(slot) = m.slots.get_mut(i as usize) {
                        *slot = u32::MAX;
                    }
                }
                if let Some(v) = object.elems.get_mut(i as usize) {
                    *v = Value::Empty;
                }
                if let Some(rows) = self.heap.sparse.get_mut(&o) {
                    rows.remove(&i);
                }
            }
            _ => self.heap.remove_prop(o, key),
        }
        Ok(true)
    }
    /// The names of all own properties: numbers in order, then strings, and then symbols.
    /// `temps` holds them, because the program may delete one before the caller comes to it.
    pub(crate) fn own_keys(&mut self, o: ObjId) -> Res<Vec<Key>> {
        let keys = self.read_keys(o)?;
        let held = keys.iter().filter_map(|k| match k {
            Key::Str(s) => Some(Value::Str(*s)),
            Key::Sym(s) => Some(Value::Sym(*s)),
            Key::Idx(_) => None,
        });
        self.heap.temps.extend(held);
        Ok(keys)
    }
    fn read_keys(&mut self, o: ObjId) -> Res<Vec<Key>> {
        if self.heap.o(o).flags & LAZY != 0 {
            self.settle(o);
        }
        let object = self.heap.o(o);
        let count = object.elems.len()
            + match object.kind {
                Kind::String(s) => self.heap.len(s),
                Kind::Typed(_) => self.typed_length(o).unwrap_or(0),
                _ => 0,
            };
        self.room(count * size_of::<Key>())?;
        let mut keys = vec![];
        if self.answers_at(o).is_some() {
            keys = self.keys_outside(o);
        }
        let object = self.heap.o(o);
        match &object.kind {
            Kind::Proxy(_) => return self.proxy_keys(o),
            Kind::Namespace(n) => keys.extend(n.exports.iter().map(|e| e.0)),
            Kind::String(s) => keys.extend((0..self.heap.len(*s) as u32).map(Key::Idx)),
            Kind::Typed(_) => {
                let len = self.typed_length(o).unwrap_or(0);
                keys.extend((0..len as u32).map(Key::Idx));
            }
            _ => {}
        }
        let object = self.heap.o(o);
        let first = keys.len();
        for (i, v) in (0..).zip(&object.elems) {
            if !v.is_empty() {
                keys.push(Key::Idx(i));
            }
        }
        let mut mixed = false;
        if let Kind::Mapped(m) = &object.kind {
            mixed = true;
            let mapped = (0..).zip(&m.slots).filter(|(_, slot)| **slot != u32::MAX);
            keys.extend(mapped.map(|(i, _)| Key::Idx(i)));
        }
        if object.flags & SPARSE != 0 {
            mixed = true;
            if let Some(rows) = self.heap.sparse.get(&o) {
                keys.extend(rows.keys().map(|i| Key::Idx(*i)));
            }
        }
        if mixed {
            keys[first..].sort_unstable_by_key(|k| match k {
                Key::Idx(i) => *i,
                _ => 0,
            });
            keys.dedup();
        }
        if matches!(object.kind, Kind::Array { .. } | Kind::String(_)) {
            keys.push(Key::Str(names::length));
        }
        let rows = self.heap.rows(object.shape);
        keys.extend(
            rows.iter()
                .map(|r| r.0)
                .filter(|k| matches!(k, Key::Str(_))),
        );
        let public = |k: &Key| match k {
            Key::Sym(s) => !self.heap.syms[s.at()].private,
            _ => false,
        };
        keys.extend(rows.iter().map(|r| r.0).filter(public));
        Ok(keys)
    }
    /// The prototype, or None.
    pub(crate) fn get_proto(&mut self, o: ObjId) -> Res<Option<ObjId>> {
        if let Kind::Proxy(_) = self.heap.o(o).kind {
            return self.proxy_get_proto(o);
        }
        let p = self.heap.proto(o);
        Ok((p != ObjId::NONE).then_some(p))
    }
    pub(crate) fn set_proto(&mut self, o: ObjId, proto: Option<ObjId>) -> Res<bool> {
        let object = self.heap.o(o);
        if let Kind::Proxy(_) = object.kind {
            return self.proxy_set_proto(o, proto);
        }
        let to = proto.unwrap_or(ObjId::NONE);
        if self.heap.proto(o) == to {
            return Ok(true);
        }
        let fixed = self
            .realms
            .iter()
            .any(|r| r.protos[P::Object as usize] == o);
        if fixed || object.flags & FROZEN_SHUT != 0 || matches!(object.kind, Kind::Namespace(_)) {
            return Ok(false);
        }
        let mut at = to;
        while at != ObjId::NONE {
            if at == o {
                return Ok(false);
            }
            if let Kind::Proxy(_) = self.heap.o(at).kind {
                break;
            }
            at = self.heap.proto(at);
        }
        if self.heap.o(o).flags & LAZY != 0 {
            self.settle(o);
        }
        self.heap.set_proto(o, to);
        Ok(true)
    }
    pub(crate) fn is_extensible(&mut self, o: ObjId) -> Res<bool> {
        let object = self.heap.o(o);
        if let Kind::Proxy(_) = object.kind {
            return self.proxy_is_extensible(o);
        }
        Ok(object.flags & FROZEN_SHUT == 0)
    }
    pub(crate) fn prevent_extensions(&mut self, o: ObjId) -> Res<bool> {
        if self.heap.o(o).flags & LAZY != 0 {
            self.settle(o);
        }
        if let Kind::Proxy(_) = self.heap.o(o).kind {
            return self.proxy_prevent_extensions(o);
        }
        if self.answers_at(o).is_some() {
            return Ok(false);
        }
        if let Kind::Typed(t) = &self.heap.o(o).kind {
            // Elements could come and go with the buffer.
            let t = **t;
            if t.len.is_none() || self.buffer_can_shrink(t.buffer) {
                return Ok(false);
            }
        }
        self.heap.m(o).flags |= FROZEN_SHUT;
        Ok(true)
    }
    /// Make an object sealed, or frozen. The result says whether that was possible.
    pub(crate) fn set_integrity(&mut self, o: ObjId, frozen: bool) -> Res<bool> {
        if !self.prevent_extensions(o)? {
            return Ok(false);
        }
        let object = self.heap.o(o);
        let quick = matches!(object.kind, Kind::Array { .. } | Kind::Ordinary)
            && object.flags & SPARSE == 0
            && !object.elems.is_empty();
        if quick {
            let object = self.heap.m(o);
            object.flags |= if frozen { ELEMS_FROZEN } else { ELEMS_SEALED };
        }
        for key in self.own_keys(o)? {
            if quick && matches!(key, Key::Idx(_)) {
                continue;
            }
            let mut desc = Desc {
                configurable: Some(false),
                ..Desc::default()
            };
            if frozen {
                let Some(p) = self.get_own(o, key)? else {
                    continue;
                };
                if !p.is_accessor() {
                    desc.writable = Some(false);
                }
            }
            self.define_or_throw(o, key, &desc)?;
        }
        Ok(true)
    }
    pub(crate) fn has_integrity(&mut self, o: ObjId, frozen: bool) -> Res<bool> {
        if self.is_extensible(o)? {
            return Ok(false);
        }
        for key in self.own_keys(o)? {
            if let Some(p) = self.get_own(o, key)? {
                if p.attrs & C != 0 || frozen && !p.is_accessor() && p.attrs & W != 0 {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
    pub(crate) fn to_desc(&mut self, v: Value) -> Res<Desc> {
        let Value::Obj(o) = v else {
            return self.type_error("the description of a property is an object");
        };
        let mut part = |name| -> Res<Option<Value>> {
            let key = Key::Str(name);
            if self.has(o, key)? {
                Ok(Some(self.get(o, key)?))
            } else {
                Ok(None)
            }
        };
        let enumerable = part(names::enumerable)?;
        let configurable = part(names::configurable)?;
        let value = part(names::value)?;
        let writable = part(names::writable)?;
        let get = part(names::get)?;
        let set = part(names::set)?;
        for f in [get, set].into_iter().flatten() {
            if !f.is_undefined() && !self.is_callable(f) {
                return self.type_error("a getter or a setter is no function");
            }
        }
        if (get.is_some() || set.is_some()) && (value.is_some() || writable.is_some()) {
            return self.type_error("a property has a value or a getter and a setter, not both");
        }
        let truth = |v: Option<Value>| v.map(|v| self.truthy(v));
        Ok(Desc {
            value,
            get,
            set,
            writable: truth(writable),
            enumerable: truth(enumerable),
            configurable: truth(configurable),
        })
    }
    pub(crate) fn from_desc(&mut self, d: &Desc) -> Value {
        let o = self.new_object();
        let truth = |b: Option<bool>| b.map(Value::Bool);
        let parts = [
            (names::value, d.value),
            (names::writable, truth(d.writable)),
            (names::get, d.get),
            (names::set, d.set),
            (names::enumerable, truth(d.enumerable)),
            (names::configurable, truth(d.configurable)),
        ];
        for (name, v) in parts {
            if let Some(v) = v {
                self.heap.add_prop(o, Key::Str(name), v, WEC);
            }
        }
        Value::Obj(o)
    }
    /// Whether an array has nothing but dense elements, and nothing in its prototypes that
    /// would show through its holes, so that its row can be used as it is.
    pub(crate) fn is_simple_array(&self, o: ObjId) -> bool {
        let object = self.heap.o(o);
        let Kind::Array { len, .. } = object.kind else {
            return false;
        };
        object.flags & SPARSE == 0 && object.elems.len() == len as usize && self.no_elems_above(o)
    }
    /// Whether no prototype has elements.
    pub(crate) fn no_elems_above(&self, o: ObjId) -> bool {
        let mut at = self.heap.proto(o);
        while at != ObjId::NONE {
            let p = self.heap.o(at);
            let plain = match p.kind {
                Kind::String(s) => self.heap.len(s) == 0,
                Kind::Proxy(_) | Kind::Typed(_) | Kind::Mapped(_) => false,
                Kind::Outside(ref b) => !b.exotic,
                _ => true,
            };
            if !plain || !p.elems.is_empty() || p.flags & SPARSE != 0 {
                return false;
            }
            at = self.heap.proto(at);
        }
        true
    }
    /// The length of anything that has one.
    pub(crate) fn length_of(&mut self, o: ObjId) -> Res<f64> {
        if let Kind::Array { len, .. } = self.heap.o(o).kind {
            return Ok(len.into());
        }
        let v = self.get(o, Key::Str(names::length))?;
        self.to_length(v)
    }
}

/// The attributes that dense elements have as a whole.
#[inline]
fn elems_attrs(flags: u8) -> u8 {
    if flags & ELEMS_FROZEN != 0 {
        E
    } else if flags & ELEMS_SEALED != 0 {
        W | E
    } else {
        WEC
    }
}
pub fn to_u32(n: f64) -> u32 {
    crate::convert::to_int32(n) as u32
}
