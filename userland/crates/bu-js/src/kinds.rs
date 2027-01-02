//! What an object holds besides its properties.
use crate::{
    code::Code,
    heap::{Heap, Map, Marker},
    outside::Outside,
    regexp::Program,
    value::*,
    vm::Vm,
};
use std::rc::Rc;

/// A call of a library function: where its arguments are, and what it was called on.
#[derive(Clone, Copy)]
pub struct Call {
    pub this: Value,
    pub(crate) base: usize,
    pub argc: usize,
    /// Undefined for a call without `new`.
    pub new_target: Value,
    pub(crate) func: ObjId,
}
impl Call {
    /// An argument, or undefined when there is none.
    #[inline]
    pub fn arg(&self, vm: &Vm, i: usize) -> Value {
        if i < self.argc {
            vm.stack[self.base + i]
        } else {
            Value::Undefined
        }
    }
    pub fn args(&self, vm: &Vm) -> Vec<Value> {
        vm.stack[self.base..self.base + self.argc].to_vec()
    }
    pub(crate) fn is_new(&self) -> bool {
        self.new_target.is_object()
    }
}
pub type NativeFn = fn(&mut Vm, &Call) -> Res;
pub type HostFn = dyn Fn(&mut Vm, &Call) -> Res;

/// A function of the library.
pub struct Def {
    /// `@@` stands for a symbol, and `get ` or `set ` for an accessor.
    pub name: &'static str,
    pub len: u8,
    pub f: NativeFn,
    pub constructor: bool,
    /// It works on typed arrays, by a function that serves arrays too.
    pub typed: bool,
}
pub const fn def(name: &'static str, len: u8, f: NativeFn) -> Def {
    Def {
        name,
        len,
        f,
        constructor: false,
        typed: false,
    }
}
pub const fn constructor(name: &'static str, len: u8, f: NativeFn) -> Def {
    Def {
        name,
        len,
        f,
        constructor: true,
        typed: false,
    }
}

pub struct Method {
    pub env: EnvId,
    pub code: Rc<Code>,
    /// Where `super` begins to look, one above.
    pub home: ObjId,
    /// The function that gives new objects their fields.
    pub fields: ObjId,
}
/// A library function that remembers something.
pub struct Closure {
    pub f: NativeFn,
    pub data: Vec<Value>,
}
pub struct Bound {
    pub target: ObjId,
    pub this: Value,
    pub args: Vec<Value>,
}
pub struct RegExp {
    pub source: StrId,
    pub flags: StrId,
    pub program: Rc<Program>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum MapKey {
    Undefined,
    Null,
    Bool(bool),
    Num(u64),
    Str(StrId),
    /// A string that is an index.
    Idx(u32),
    Sym(SymId),
    Big(bool, Rc<[u64]>),
    Obj(ObjId),
}
pub struct Entry {
    seq: u64,
    /// Empty when the entry was deleted.
    pub key: Value,
    pub value: Value,
}
/// The entries of a map or a set in the order in which they came. An iterator keeps the
/// number of its next entry, and those numbers only grow, so it is right whatever happens.
#[derive(Default)]
pub struct Table {
    index: Map<MapKey, u64>,
    entries: Vec<Entry>,
    next: u64,
}
impl Table {
    pub fn len(&self) -> usize {
        self.index.len()
    }
    /// Where the entry with this number is, or the first after it.
    fn place(&self, seq: u64) -> usize {
        let Some(first) = self.entries.first() else {
            return 0;
        };
        let guess = seq.saturating_sub(first.seq) as usize;
        match self.entries.get(guess) {
            Some(e) if e.seq == seq => guess,
            _ => self.entries.partition_point(|e| e.seq < seq),
        }
    }
    pub fn get(&self, key: &MapKey) -> Option<Value> {
        let seq = self.index.get(key)?;
        Some(self.entries[self.place(*seq)].value)
    }
    pub fn has(&self, key: &MapKey) -> bool {
        self.index.contains_key(key)
    }
    pub fn set(&mut self, key: MapKey, k: Value, value: Value) {
        if let Some(seq) = self.index.get(&key) {
            let at = self.place(*seq);
            self.entries[at].value = value;
            return;
        }
        self.index.insert(key, self.next);
        self.entries.push(Entry {
            seq: self.next,
            key: k,
            value,
        });
        self.next += 1;
    }
    pub fn delete(&mut self, key: &MapKey) -> bool {
        let Some(seq) = self.index.remove(key) else {
            return false;
        };
        let at = self.place(seq);
        self.entries[at].key = Value::Empty;
        self.entries[at].value = Value::Undefined;
        if self.entries.len() > 32 && self.index.len() < self.entries.len() / 2 {
            self.entries.retain(|e| !e.key.is_empty());
        }
        true
    }
    pub fn clear(&mut self) {
        self.index.clear();
        self.entries.clear();
    }
    /// The first entry from this number on, and the number after it.
    pub fn from(&self, seq: u64) -> Option<(Value, Value, u64)> {
        let rest = self.entries.get(self.place(seq)..)?;
        let entry = rest.iter().find(|e| !e.key.is_empty())?;
        Some((entry.key, entry.value, entry.seq + 1))
    }
    pub fn iter(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| !e.key.is_empty())
    }
    pub fn retain(&mut self, keep: impl Fn(Value) -> bool) {
        self.entries.retain(|e| !e.key.is_empty() && keep(e.key));
        let entries = &self.entries;
        self.index
            .retain(|_, seq| entries.binary_search_by_key(seq, |e| e.seq).is_ok());
    }
}

pub struct Cell {
    pub target: Value,
    pub held: Value,
    pub token: Value,
}
pub struct Registry {
    pub callback: Value,
    pub cells: Vec<Cell>,
}

#[derive(Default)]
pub struct Buffer {
    pub data: Vec<u8>,
    /// The most bytes that it can grow to, if it can.
    pub most: Option<usize>,
    pub detached: bool,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Elem {
    I8,
    U8,
    U8C,
    I16,
    U16,
    I32,
    U32,
    F16,
    F32,
    F64,
    I64,
    U64,
}
impl Elem {
    #[inline]
    pub fn size(self) -> usize {
        match self {
            Elem::I8 | Elem::U8 | Elem::U8C => 1,
            Elem::I16 | Elem::U16 | Elem::F16 => 2,
            Elem::I32 | Elem::U32 | Elem::F32 => 4,
            Elem::F64 | Elem::I64 | Elem::U64 => 8,
        }
    }
    pub fn is_big(self) -> bool {
        matches!(self, Elem::I64 | Elem::U64)
    }
}
/// A typed array, or a data view.
#[derive(Clone, Copy)]
pub struct Typed {
    pub buffer: ObjId,
    pub elem: Elem,
    pub offset: usize,
    /// Elements, or bytes of a view. None when it goes to the end of the buffer, always.
    pub len: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Pending,
    Fulfilled,
    Rejected,
}
/// What happens once a promise is settled.
#[derive(Clone, Copy)]
pub enum Reaction {
    /// The promise that comes out, if there is one, and its functions, and the handlers.
    Then {
        promise: Value,
        resolve: Value,
        reject: Value,
        done: Value,
        failed: Value,
    },
    /// An async function goes on.
    Resume(ObjId),
}
pub struct Promise {
    pub state: State,
    pub result: Value,
    pub reactions: Vec<Reaction>,
    pub handled: bool,
    /// The host heard that nobody takes care of it.
    pub told: bool,
}
pub struct Proxy {
    /// Null once it is revoked.
    pub target: Value,
    pub handler: Value,
    pub callable: bool,
    pub constructor: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GenKind {
    Sync,
    Function,
    Async,
    Module,
    /// A script that awaits. Its promise gets the value of the last statement as it is.
    Script,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GenState {
    Start,
    Yielded,
    /// The same, with a result that another iterator made.
    YieldedRaw,
    Running,
    /// An async one that waits for a promise.
    Waiting,
    /// An async generator that waits for the value of a `return`.
    Returning,
    Done,
}
/// The frame of a function that stopped in its middle.
pub struct Saved {
    pub frame: crate::vm::Frame,
    /// The function, `this`, and the registers.
    pub regs: Vec<Value>,
}
pub struct Generator {
    pub kind: GenKind,
    pub state: GenState,
    pub saved: Option<Box<Saved>>,
    /// What an async function gives its caller.
    pub promise: Value,
    /// The calls that an async generator has not answered: how, the value, and the promise.
    pub queue: Vec<(u8, Value, Value)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    Keys,
    Values,
    Entries,
}
pub struct ArrayIter {
    /// Undefined once it is done.
    pub target: Value,
    pub at: usize,
    pub what: What,
}
pub struct TableIter {
    pub target: Value,
    pub seq: u64,
    pub what: What,
}
pub struct RegExpIter {
    pub matcher: Value,
    pub string: Value,
    pub global: bool,
    pub unicode: bool,
    pub done: bool,
}
/// An object with a method `next`, and that method.
#[derive(Clone, Copy)]
pub struct Iter {
    pub object: Value,
    pub next: Value,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HelperKind {
    Map,
    Filter,
    Take,
    Drop,
    FlatMap,
    Concat,
}
/// What `map` and the like of an iterator give.
pub struct Helper {
    pub kind: HelperKind,
    pub from: Iter,
    pub f: Value,
    pub count: f64,
    pub index: f64,
    pub inner: Option<Iter>,
    pub started: bool,
    pub running: bool,
    pub done: bool,
    /// The iterables that `concat` has not come to, each with its method.
    pub rest: Vec<(Value, Value)>,
}
pub struct ForIn {
    pub object: ObjId,
    pub keys: Vec<Key>,
    pub at: usize,
    /// Names that were seen, and hide those of the prototypes.
    pub seen: std::collections::HashSet<Key>,
}
pub struct Mapped {
    pub env: EnvId,
    /// The place of each argument in the environment, or none.
    pub slots: Vec<u32>,
}
pub struct Namespace {
    /// The names in order, and the variables that they stand for.
    pub exports: Vec<(Key, Value)>,
}

pub enum Kind {
    Free,
    Ordinary,
    Array { len: u32, fixed: bool },
    Func { env: EnvId, code: Rc<Code> },
    Method(Box<Method>),
    Native(&'static Def),
    Closure(Box<Closure>),
    Host(Rc<HostFunction>),
    Outside(Box<Outside>),
    Bound(Box<Bound>),
    Accessor { get: ObjId, set: ObjId },
    Error,
    Boolean(bool),
    Number(f64),
    String(StrId),
    Symbol(SymId),
    BigInt(BigId),
    Date(f64),
    RegExp(Box<RegExp>),
    Map(Box<Table>),
    Set(Box<Table>),
    WeakMap(Box<Table>),
    WeakSet(Box<Table>),
    WeakRef(Box<Value>),
    Registry(Box<Registry>),
    Buffer(Box<Buffer>),
    Typed(Box<Typed>),
    View(Box<Typed>),
    Promise(Box<Promise>),
    Proxy(Box<Proxy>),
    Generator(Box<Generator>),
    ArrayIter(Box<ArrayIter>),
    MapIter(Box<TableIter>),
    SetIter(Box<TableIter>),
    StringIter(Box<(StrId, usize)>),
    RegExpIter(Box<RegExpIter>),
    Helper(Box<Helper>),
    Wrap(Box<Iter>),
    AsyncFromSync(Box<Iter>),
    ForIn(Box<ForIn>),
    Arguments,
    Mapped(Box<Mapped>),
    Namespace(Box<Namespace>),
    RawJson,
}
/// A function of the program that embeds the engine.
pub struct HostFunction {
    pub name: StrId,
    pub len: u8,
    pub f: Box<HostFn>,
}

impl Kind {
    pub fn trace(&self, id: ObjId, m: &mut Marker) {
        match self {
            Kind::Free | Kind::Ordinary | Kind::Array { .. } | Kind::Native(_) => {}
            Kind::Error | Kind::Boolean(_) | Kind::Number(_) | Kind::Date(_) => {}
            Kind::Arguments | Kind::RawJson | Kind::Buffer(_) => {}
            Kind::Func { env, code } => {
                m.env(*env);
                m.code(code);
            }
            Kind::Method(f) => {
                m.env(f.env);
                m.code(&f.code);
                m.object(f.home);
                m.object(f.fields);
            }
            Kind::Closure(f) => m.values(&f.data),
            Kind::Host(f) => m.value(Value::Str(f.name)),
            Kind::Outside(b) => m.values(&b.held),
            Kind::Bound(f) => {
                m.object(f.target);
                m.value(f.this);
                m.values(&f.args);
            }
            Kind::Accessor { get, set } => {
                m.object(*get);
                m.object(*set);
            }
            Kind::String(s) => m.value(Value::Str(*s)),
            Kind::Symbol(s) => m.value(Value::Sym(*s)),
            Kind::BigInt(n) => m.value(Value::Big(*n)),
            Kind::RegExp(r) => {
                m.value(Value::Str(r.source));
                m.value(Value::Str(r.flags));
            }
            Kind::Map(t) | Kind::Set(t) => {
                m.grow(t.entries.capacity() * 72);
                for e in t.iter() {
                    m.value(e.key);
                    m.value(e.value);
                }
                // The index has the names of strings, which are other strings perhaps.
                t.index.keys().for_each(|k| {
                    if let MapKey::Str(s) = k {
                        m.value(Value::Str(*s))
                    }
                });
            }
            Kind::WeakMap(_) | Kind::WeakSet(_) | Kind::WeakRef(_) => Heap::weak(m, id),
            Kind::Registry(r) => {
                Heap::weak(m, id);
                m.value(r.callback);
                r.cells.iter().for_each(|c| m.value(c.held));
            }
            Kind::Typed(t) | Kind::View(t) => m.object(t.buffer),
            Kind::Promise(p) => {
                m.value(p.result);
                p.reactions.iter().for_each(|r| r.trace(m));
            }
            Kind::Proxy(p) => {
                m.value(p.target);
                m.value(p.handler);
            }
            Kind::Generator(g) => {
                m.value(g.promise);
                for (_, value, promise) in &g.queue {
                    m.value(*value);
                    m.value(*promise);
                }
                if let Some(saved) = &g.saved {
                    m.values(&saved.regs);
                    saved.frame.trace(m);
                }
            }
            Kind::ArrayIter(i) => m.value(i.target),
            Kind::MapIter(i) | Kind::SetIter(i) => m.value(i.target),
            Kind::StringIter(i) => m.value(Value::Str(i.0)),
            Kind::RegExpIter(i) => {
                m.value(i.matcher);
                m.value(i.string);
            }
            Kind::Helper(h) => {
                for i in [Some(h.from), h.inner].into_iter().flatten() {
                    m.value(i.object);
                    m.value(i.next);
                }
                m.value(h.f);
                for (object, method) in &h.rest {
                    m.value(*object);
                    m.value(*method);
                }
            }
            Kind::Wrap(i) | Kind::AsyncFromSync(i) => {
                m.value(i.object);
                m.value(i.next);
            }
            Kind::ForIn(f) => {
                m.object(f.object);
                f.keys.iter().for_each(|k| m.key(*k));
                f.seen.iter().for_each(|k| m.key(*k));
            }
            Kind::Mapped(a) => m.env(a.env),
            Kind::Namespace(n) => {
                for (name, place) in &n.exports {
                    m.key(*name);
                    m.value(*place);
                }
            }
        }
    }
    /// The bytes that the kind holds outside the tables of the heap.
    pub fn weight(&self) -> usize {
        const VALUE: usize = size_of::<Value>();
        match self {
            Kind::Buffer(b) => 64 + b.data.capacity(),
            Kind::Closure(f) => 32 + f.data.capacity() * VALUE,
            Kind::Outside(b) => 56 + b.held.capacity() * VALUE,
            Kind::Bound(f) => 48 + f.args.capacity() * VALUE,
            // Those that are made of one literal share its program.
            Kind::RegExp(r) => 16 + r.program.weight() / Rc::strong_count(&r.program),
            Kind::Registry(r) => 40 + r.cells.capacity() * size_of::<Cell>(),
            Kind::Promise(p) => 64 + p.reactions.capacity() * size_of::<Reaction>(),
            Kind::Generator(g) => {
                let saved = g.saved.as_ref().map_or(0, |s| {
                    size_of::<Saved>() + (s.regs.capacity() + s.frame.args.capacity()) * VALUE
                });
                80 + g.queue.capacity() * 40 + saved
            }
            Kind::Helper(h) => 160 + h.rest.capacity() * 2 * VALUE,
            Kind::ForIn(f) => 96 + (f.keys.capacity() + 2 * f.seen.capacity()) * size_of::<Key>(),
            Kind::Mapped(a) => 32 + a.slots.capacity() * 4,
            Kind::Namespace(n) => 24 + n.exports.capacity() * (size_of::<Key>() + VALUE),
            _ => 0,
        }
    }
}
impl Reaction {
    pub fn trace(&self, m: &mut Marker) {
        match self {
            Reaction::Then {
                promise,
                resolve,
                reject,
                done,
                failed,
            } => {
                for v in [promise, resolve, reject, done, failed] {
                    m.value(*v);
                }
            }
            Reaction::Resume(o) => m.object(*o),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn kinds_are_small() {
        assert!(std::mem::size_of::<super::Kind>() <= 16);
    }
}
