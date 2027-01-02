//! Objects whose inside belongs to the host: to a script they are objects like all others, and
//! the engine knows no more of them than a class and a number.
//!
//! There is at most one object for each number, and `Vm::outside` finds it. It goes when the
//! script cannot reach it and the host does not say that it lives (`Vm::on_collect`), and then
//! its number waits in `Vm::dropped`.
use crate::{
    builtins::{sym, P},
    heap::*,
    kinds::*,
    names,
    object::{Desc, Prop},
    value::*,
    vm::Vm,
};
use std::{any::Any, rc::Rc};

/// Which object of the host this is.
pub type Name = (u16, u64);

pub struct Outside {
    pub class: u16,
    pub id: u64,
    /// The class answers for properties itself.
    pub exotic: bool,
    /// Values that live as long as this does, and that no script sees.
    pub held: Vec<Value>,
}

/// A property that the host answers for.
pub struct Answer {
    pub value: Value,
    pub writable: bool,
    /// Loops and the like find it.
    pub visible: bool,
}

/// How a class answers for properties that no object of the heap has: those with a number, and
/// those with a name (Web IDL, "Legacy platform objects"). The engine asks for a name only when
/// neither the object nor its prototypes have it, unless `overrides` says that it goes first.
pub trait Answers {
    fn get(&self, vm: &mut Vm, o: ObjId, id: u64, key: Key) -> Res<Option<Answer>>;
    /// None when it is a property like any other, and else whether it could be written.
    fn set(&self, _: &mut Vm, _: ObjId, _id: u64, _: Key, _: Value) -> Res<Option<bool>> {
        Ok(None)
    }
    /// None when it is no property of the host.
    fn delete(&self, _: &mut Vm, _: ObjId, _id: u64, _: Key) -> Res<Option<bool>> {
        Ok(None)
    }
    fn keys(&self, vm: &mut Vm, o: ObjId, id: u64) -> Vec<Key>;
    fn overrides(&self) -> bool {
        false
    }
}

/// Given the objects that the script can reach and those that it cannot, those of the latter
/// that live all the same.
pub type Reach = dyn Fn(&[Name], &[Name]) -> Vec<Name>;

/// A function of the host in a table that lasts as long as the program.
impl Def {
    pub const fn function(name: &'static str, len: u8, f: NativeFn) -> Def {
        def(name, len, f)
    }
    pub const fn constructor(name: &'static str, len: u8, f: NativeFn) -> Def {
        constructor(name, len, f)
    }
}

impl Vm {
    // State of the host.

    /// What functions of a table find again with `data`.
    pub fn set_data(&mut self, data: Rc<dyn Any>) {
        self.data = Some(data);
    }
    pub fn data<T: 'static>(&self) -> Option<Rc<T>> {
        self.data.clone()?.downcast().ok()
    }

    // Objects.

    /// The new object for a number of the host, in the place of the one before, if there was one.
    pub fn new_outside(&mut self, class: u16, id: u64, proto: ObjId) -> ObjId {
        let exotic = matches!(self.answers.get(class as usize), Some(Some(_)));
        self.heap.charge(56);
        let kind = Kind::Outside(Box::new(Outside {
            class,
            id,
            exotic,
            held: vec![],
        }));
        let o = self.alloc_with(proto, kind);
        self.heap.m(o).realm = self.realm;
        self.heap.outside.insert((class, id), o);
        o
    }
    /// The object for a number, if there is one.
    pub fn outside(&self, class: u16, id: u64) -> Option<ObjId> {
        self.heap.outside.get(&(class, id)).copied()
    }
    /// What an object of the host is.
    #[inline]
    pub fn name_of(&self, v: Value) -> Option<Name> {
        match &self.heap.o(v.obj()?).kind {
            Kind::Outside(b) => Some((b.class, b.id)),
            _ => None,
        }
    }
    /// The global object of this realm becomes one of the host.
    pub fn global_outside(&mut self, class: u16, id: u64, proto: ObjId) {
        let global = self.global();
        self.heap.m(global).kind = Kind::Outside(Box::new(Outside {
            class,
            id,
            exotic: false,
            held: vec![],
        }));
        self.heap.set_proto(global, proto);
        self.heap.outside.insert((class, id), global);
    }
    /// A value that the object holds for the host, in a place that no script sees.
    pub fn held_by(&self, o: ObjId, place: usize) -> Value {
        match &self.heap.o(o).kind {
            Kind::Outside(b) => b.held.get(place).copied().unwrap_or(Value::Undefined),
            _ => Value::Undefined,
        }
    }
    pub fn hold_in(&mut self, o: ObjId, place: usize, v: Value) {
        if let Kind::Outside(b) = &mut self.heap.m(o).kind {
            if b.held.len() <= place {
                b.held.resize(place + 1, Value::Undefined);
            }
            b.held[place] = v;
        }
    }
    /// Who answers for the properties of a class. It holds for objects that come after this.
    pub fn answer_for(&mut self, class: u16, answers: Rc<dyn Answers>) {
        let class = class as usize;
        if self.answers.len() <= class {
            self.answers.resize(class + 1, None);
        }
        self.answers[class] = Some(answers);
    }
    /// Ask the host, whenever the collector runs, which of its objects live because others do.
    pub fn on_collect(&mut self, reach: Rc<Reach>) {
        self.heap.reach = Some(reach);
    }
    /// The objects of the host that the collector threw away since this was asked last. Another
    /// may have come for the same number since, so look with `outside` first.
    pub fn dropped(&mut self) -> Vec<Name> {
        std::mem::take(&mut self.heap.dropped)
    }
    pub fn all_outside(&self) -> impl Iterator<Item = Name> + '_ {
        self.heap.outside.keys().copied()
    }

    // Interfaces.

    /// Functions of an object, as Web IDL wants them: everyone sees them.
    pub fn define_members(&mut self, o: ObjId, defs: &'static [Def]) {
        for def in defs {
            let f = Value::Obj(self.native(def));
            let (key, part) = self.def_key(def.name);
            let hidden = matches!(key, Key::Sym(_));
            if part == 0 {
                self.heap.add_prop(o, key, f, if hidden { WC } else { WEC });
            } else {
                // An object of the host refuses nothing.
                let _ = self.define_member(o, key, f, part | if hidden { 0 } else { 4 });
            }
        }
    }
    /// A constructor with its prototype, below another one if that is given.
    pub fn interface(
        &mut self,
        name: &'static Def,
        above: Option<(ObjId, ObjId)>,
        own: &'static [Def],
        methods: &'static [Def],
    ) -> (ObjId, ObjId) {
        let f = self.native(name);
        self.settle(f);
        let object = self.proto(P::Object);
        if let Some((up, _)) = above {
            self.heap.set_proto(f, up);
        }
        let proto = self.alloc_with(above.map_or(object, |a| a.1), Kind::Ordinary);
        self.heap
            .add_prop(f, Key::Str(names::prototype), Value::Obj(proto), 0);
        self.define_members(f, own);
        self.define_members(proto, methods);
        self.heap
            .add_prop(proto, Key::Str(names::constructor), Value::Obj(f), WC);
        self.tag(proto, name.name);
        (f, proto)
    }
    /// Take a property away, even one that a script could not delete.
    pub fn forget(&mut self, o: ObjId, name: &str) {
        let key = self.key_for(name);
        self.heap.remove_prop(o, key);
    }
    pub fn define_constant(&mut self, o: ObjId, name: &str, v: Value) {
        self.constant(o, name, v, E);
    }
    /// The tag that `Object.prototype.toString` shows.
    pub fn set_tag(&mut self, o: ObjId, name: &str) {
        self.tag(o, name);
    }
    /// An object whose prototype is another one, or none.
    pub fn object_below(&mut self, proto: Option<ObjId>) -> ObjId {
        self.alloc_with(proto.unwrap_or(ObjId::NONE), Kind::Ordinary)
    }
    /// The same function under another name too, such as `values` as the iterator.
    pub fn alias(&mut self, o: ObjId, name: &str, to: &str) {
        let (from, _) = self.def_key(name);
        if let Some((v, _)) = self.own_raw(o, from) {
            self.constant(o, to, v, WC);
        }
    }
    /// Give an object the iterator of arrays, and with `all` the other functions that go through
    /// one too.
    pub fn iterate_as_array(&mut self, o: ObjId, all: bool) {
        let array = self.proto(P::Array);
        let values = Value::Obj(self.here().array_values);
        self.constant(o, "@@iterator", values, WC);
        if all {
            self.constant(o, "values", values, WEC);
            for name in ["entries", "keys", "forEach"] {
                let key = self.heap.key(name);
                if let Some((f, _)) = self.own_raw(array, key) {
                    self.heap.add_prop(o, key, f, WEC);
                }
            }
        }
    }
    /// A function of a table that remembers values, which `remembered` gives back.
    pub fn function_with(&mut self, f: NativeFn, len: u32, data: Vec<Value>) -> ObjId {
        self.closure(f, len, data)
    }
    pub fn remembered(&self, c: &Call, i: usize) -> Value {
        self.held(c, i)
    }
    /// How many values a function remembers.
    pub fn memories(&self, c: &Call) -> usize {
        match &self.heap.o(c.func).kind {
            Kind::Closure(f) => f.data.len(),
            _ => 0,
        }
    }

    // What functions of the host need of the engine's own.

    /// Call a constructor.
    pub fn new_of(&mut self, f: Value, args: &[Value]) -> Res<ObjId> {
        match f {
            Value::Obj(o) if self.is_constructor(f) => self.construct(o, args, o),
            _ => self.type_error("this is no constructor"),
        }
    }
    pub fn can_construct(&self, v: Value) -> bool {
        self.is_constructor(v)
    }
    /// The prototype that `new` with a class of the script wants, or the one given.
    pub fn wanted_proto(&mut self, c: &Call, usual: ObjId) -> Res<ObjId> {
        let Value::Obj(new) = c.new_target else {
            return Ok(usual);
        };
        Ok(match self.get(new, Key::Str(names::prototype))? {
            Value::Obj(o) => o,
            _ => usual,
        })
    }
    pub fn prototype(&self, o: ObjId) -> Option<ObjId> {
        let p = self.heap.proto(o);
        (p != ObjId::NONE).then_some(p)
    }
    pub fn set_prototype(&mut self, o: ObjId, proto: ObjId) {
        if self.heap.proto(o) != proto {
            self.heap.set_proto(o, proto);
        }
    }
    pub fn has_property(&mut self, o: ObjId, name: &str) -> Res<bool> {
        let key = self.heap.key(name);
        self.has(o, key)
    }
    /// Whether both are the same value, as `===` has it.
    pub fn is_same(&mut self, a: Value, b: Value) -> bool {
        self.strict_equal(a, b)
    }
    pub fn key_for(&mut self, name: &str) -> Key {
        self.heap.key(name)
    }
    /// The name of a property as a string, or None for a symbol.
    pub fn key_name(&mut self, key: Key) -> Option<String> {
        match key {
            Key::Sym(_) => None,
            _ => Some(self.key_text(key)),
        }
    }
    /// The one string with these letters, which costs no more the next time.
    pub fn name(&mut self, text: &str) -> Value {
        Value::Str(self.heap.intern(text))
    }
    pub fn boxed_iterator(&self) -> Key {
        Key::Sym(self.sym(sym::iterator))
    }
    /// The method of a value that gives its iterator, if it has one.
    pub fn iterator_method(&mut self, v: Value) -> Res<Option<Value>> {
        let key = self.boxed_iterator();
        self.method(v, key)
    }
    /// All values of something that can be iterated.
    pub fn list_of(&mut self, v: Value) -> Res<Vec<Value>> {
        self.collect_values(v)
    }
    /// The own properties that loops find, with their values, but for those of symbols.
    pub fn entries_of(&mut self, o: ObjId) -> Res<Vec<(Key, Value)>> {
        let mut out = vec![];
        for key in self.own_keys(o)? {
            if matches!(key, Key::Sym(_)) {
                continue;
            }
            if self.get_own(o, key)?.is_some_and(|p| p.attrs & E != 0) {
                let v = self.get(o, key)?;
                self.heap.temps.push(v);
                out.push((key, v));
            }
        }
        Ok(out)
    }
    /// An object `{value, done}`, as iterators give them.
    pub fn iterator_result(&mut self, v: Value, done: bool) -> Value {
        self.result(v, done)
    }
    /// A prototype for iterators of the host, below the one of all iterators.
    pub fn iterator_proto(&mut self, name: &str, defs: &'static [Def]) -> ObjId {
        let above = self.proto(P::Iterator);
        let o = self.alloc_with(above, Kind::Ordinary);
        self.define_members(o, defs);
        self.tag(o, name);
        o
    }
    /// A place in what Rust code holds on to, and the way back to it, for a loop of the host that
    /// runs outside of any script: values that come between the two can be collected after it.
    pub fn hold_from(&self) -> usize {
        self.mark()
    }
    pub fn let_go(&mut self, from: usize) {
        self.sweep_to(from);
        self.floor = self.floor.min(from);
    }
    /// Hold a value until the function of the host is over, or until `let_go`. Outside of any
    /// script it stays also when the host runs something.
    pub fn hold_on(&mut self, v: Value) {
        self.hold_value(v);
        if self.open_calls() == 0 {
            self.floor = self.heap.temps.len();
        }
    }
    /// Count memory of the host that its objects stand for, so that the collector comes in time.
    pub fn count_memory(&mut self, bytes: usize) {
        self.heap.charge(bytes);
    }
    /// Do something once a promise is settled: one function gets the value, and one the reason.
    pub fn when_done(&mut self, p: ObjId, done: ObjId, failed: ObjId) {
        self.then_call(p, done, failed);
    }
    /// A promise that has this value, or the value itself if it is one.
    pub fn promise_for(&mut self, v: Value) -> Res<ObjId> {
        self.promise_resolve(v)
    }
    pub fn has_jobs(&self) -> bool {
        !self.jobs.is_empty()
    }
    /// Run a function of the host as a job, after those that wait already.
    pub fn add_job(&mut self, f: ObjId) {
        let p = self.new_promise();
        self.settle_promise(p, Ok(Value::Undefined));
        self.then_call(p, f, f);
    }
    /// Where the program is, as the property `stack` of an error shows it.
    pub fn add_trace(&mut self, o: ObjId, name: &str, message: &str) {
        self.add_stack(o, name, message, None);
    }
    /// The name of the text that runs, which for a module is the one that the host gave it.
    pub fn running_text(&self) -> Option<String> {
        let name = |f: &crate::vm::Frame| f.code.source.name.clone();
        self.frames.iter().rev().map(name).next()
    }
    /// How many calls of the script are open.
    pub fn open_calls(&self) -> usize {
        self.depth
    }
    /// A new `ArrayBuffer` of these bytes.
    pub fn new_array_buffer(&mut self, data: Vec<u8>) -> ObjId {
        self.heap.charge(data.len());
        let buffer = Buffer {
            data,
            ..Buffer::default()
        };
        self.alloc(P::ArrayBuffer, Kind::Buffer(Box::new(buffer)))
    }
    /// Change the bytes of a typed array, as far as both go.
    pub fn write_bytes(&mut self, v: Value, data: &[u8]) -> bool {
        let Some(Kind::Typed(t) | Kind::View(t)) = v.obj().map(|o| &self.heap.o(o).kind) else {
            return false;
        };
        let t = **t;
        let most = v.obj().and_then(|o| self.typed_length(o)).unwrap_or(0) * t.elem.size();
        let Some(b) = self.buffer_mut(t.buffer) else {
            return false;
        };
        let count = most.min(data.len());
        match b.data.get_mut(t.offset..t.offset + count) {
            Some(place) => place.copy_from_slice(&data[..count]),
            None => return false,
        }
        true
    }
    /// Whom to tell when a script asks an object of the host for a name that is nowhere.
    pub fn on_missing(&mut self, f: impl Fn(Name, &str) + 'static) {
        self.on_missing = Some(Rc::new(f));
    }
    pub(crate) fn tell_missing(&mut self, o: ObjId, key: Key) {
        let Some(name) = self.name_of(Value::Obj(o)) else {
            return;
        };
        let (Some(f), Some(text)) = (self.on_missing.clone(), self.key_name(key)) else {
            return;
        };
        f(name, &text);
    }
    /// The name of the constructor of a typed array.
    pub fn typed_name(&self, v: Value) -> Option<&'static str> {
        let Kind::Typed(t) = &self.heap.o(v.obj()?).kind else {
            return None;
        };
        Some(match t.elem {
            Elem::I8 => "Int8Array",
            Elem::U8 => "Uint8Array",
            Elem::U8C => "Uint8ClampedArray",
            Elem::I16 => "Int16Array",
            Elem::U16 => "Uint16Array",
            Elem::I32 => "Int32Array",
            Elem::U32 => "Uint32Array",
            Elem::F16 => "Float16Array",
            Elem::F32 => "Float32Array",
            Elem::F64 => "Float64Array",
            Elem::I64 => "BigInt64Array",
            Elem::U64 => "BigUint64Array",
        })
    }

    // What the operations of `object.rs` ask.

    /// An object that answers for its properties, and whether it does so before its own.
    #[inline]
    pub(crate) fn answers_at(&self, o: ObjId) -> Option<bool> {
        match &self.heap.o(o).kind {
            Kind::Outside(b) if b.exotic => {
                let answers = self.answers.get(b.class as usize)?.as_ref()?;
                Some(answers.overrides())
            }
            _ => None,
        }
    }
    fn answering(&self, o: ObjId) -> Option<(Rc<dyn Answers>, u64)> {
        let Kind::Outside(b) = &self.heap.o(o).kind else {
            return None;
        };
        Some((self.answers.get(b.class as usize)?.clone()?, b.id))
    }
    pub(crate) fn ask(&mut self, o: ObjId, key: Key) -> Res<Option<Prop>> {
        let (Some((answers, id)), false) = (self.answering(o), matches!(key, Key::Sym(_))) else {
            return Ok(None);
        };
        let found = answers.get(self, o, id, key)?;
        Ok(found.map(|a| {
            self.heap.temps.push(a.value);
            let write = if a.writable { W } else { 0 };
            Prop {
                value: a.value,
                set: Value::Undefined,
                attrs: write | C | if a.visible { E } else { 0 },
            }
        }))
    }
    /// The same for a name, if nothing else has it.
    pub(crate) fn ask_last(&mut self, o: ObjId, key: Key) -> Res<Option<Prop>> {
        if self.own_raw(o, key).is_some() {
            return Ok(None);
        }
        let up = self.heap.proto(o);
        if up != ObjId::NONE && self.has(up, key)? {
            return Ok(None);
        }
        self.ask(o, key)
    }
    pub(crate) fn get_own_outside(&mut self, o: ObjId, key: Key, first: bool) -> Res<Option<Prop>> {
        if first || matches!(key, Key::Idx(_)) {
            if let Some(p) = self.ask(o, key)? {
                return Ok(Some(p));
            }
        } else if let Some(p) = self.ask_last(o, key)? {
            return Ok(Some(p));
        }
        Ok(self.own_raw(o, key).map(|(v, attrs)| self.open(v, attrs)))
    }
    pub(crate) fn tell(&mut self, o: ObjId, key: Key, v: Value) -> Res<Option<bool>> {
        match (self.answering(o), key) {
            (_, Key::Sym(_)) | (None, _) => Ok(None),
            (Some((answers, id)), _) => answers.set(self, o, id, key, v),
        }
    }
    /// Define a property of such an object. None when it is one like any other.
    pub(crate) fn define_outside(&mut self, o: ObjId, key: Key, desc: &Desc) -> Res<Option<bool>> {
        if matches!(key, Key::Sym(_)) {
            return Ok(None);
        }
        if desc.is_accessor() {
            let taken = matches!(key, Key::Idx(_)) || self.ask(o, key)?.is_some();
            return Ok(taken.then_some(false));
        }
        if let Some(done) = self.tell(o, key, desc.value.unwrap_or(Value::Undefined))? {
            return Ok(Some(done));
        }
        let first = self.answers_at(o) == Some(true);
        let taken = match key {
            Key::Idx(_) => true,
            _ if first => self.ask(o, key)?.is_some(),
            _ => self.ask_last(o, key)?.is_some(),
        };
        Ok(taken.then_some(false))
    }
    pub(crate) fn delete_outside(&mut self, o: ObjId, key: Key, first: bool) -> Res<Option<bool>> {
        if !first && !matches!(key, Key::Idx(_)) && self.own_raw(o, key).is_some() {
            return Ok(None);
        }
        match (self.answering(o), key) {
            (_, Key::Sym(_)) | (None, _) => Ok(None),
            (Some((answers, id)), _) => {
                if let Some(done) = answers.delete(self, o, id, key)? {
                    return Ok(Some(done));
                }
                // What the host has and does not let go stays.
                Ok(answers.get(self, o, id, key)?.map(|_| false))
            }
        }
    }
    pub(crate) fn keys_outside(&mut self, o: ObjId) -> Vec<Key> {
        match self.answering(o) {
            Some((answers, id)) => answers.keys(self, o, id),
            None => vec![],
        }
    }
}
