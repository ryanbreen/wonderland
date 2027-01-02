//! The machine: its frames, realms, limits, and what a host program can do with it.
use crate::{
    builtins::{self, P},
    code::{Code, ErrorKind, Source},
    heap::*,
    host::Host,
    kinds::*,
    lexer::SyntaxError,
    module::Modules,
    names,
    outside::{Answers, Name},
    promise::Job,
    stack::Stack,
    string::JsStr,
    value::*,
};
use std::{any::Any, collections::VecDeque, fmt::Display, rc::Rc, time::Duration};

/// How much a script gets. Past each of these it gets a `RangeError`.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Bytes of the heap.
    pub memory: usize,
    /// Calls inside calls.
    pub frames: usize,
    /// Bytes of the stack of the host, which calls through functions of the library need.
    pub stack: usize,
    pub time: Option<Duration>,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            memory: 1 << 30,
            frames: 10_000,
            stack: 4 << 20,
            time: None,
        }
    }
}

pub struct Frame {
    pub code: Rc<Code>,
    pub func: ObjId,
    pub env: EnvId,
    pub base: usize,
    pub pc: usize,
    /// The place on the stack that the result goes to.
    pub ret: usize,
    /// `new.target`, if this is a call with `new`.
    pub new_target: ObjId,
    pub realm: u16,
    /// The object that keeps this frame while it waits, for a generator or an async one.
    pub gen: ObjId,
    /// All arguments, if the code needs them.
    pub args: Vec<Value>,
    /// The result goes to the Rust code that made the call.
    pub entry: bool,
}
impl Frame {
    pub fn trace(&self, m: &mut Marker) {
        m.code(&self.code);
        m.object(self.func);
        m.env(self.env);
        m.object(self.new_target);
        m.object(self.gen);
        m.values(&self.args);
    }
}

/// A global object and the library that belongs to it.
pub struct Realm {
    pub global: ObjId,
    /// The prototypes of the library, and the constructors that go with them.
    pub protos: Vec<ObjId>,
    pub ctors: Vec<ObjId>,
    pub shapes: Vec<ShapeId>,
    /// Global variables of `let`, `const`, and `class`: where each is, and if it is constant.
    pub lexical: Map<StrId, (u32, bool)>,
    pub values: Vec<Value>,
    /// The function that throws, for `arguments.callee` in strict code.
    pub thrower: ObjId,
    pub eval: ObjId,
    /// The function `values` of arrays, and the `next` of the iterators of arrays, maps,
    /// sets, and strings, and of generators. While a program leaves them alone, loops can
    /// do without calls.
    pub array_values: ObjId,
    pub nexts: [ObjId; 5],
    pub from_async: ObjId,
    /// The shape of a new regular expression, and what their prototype has at first.
    pub regexp: ShapeId,
    pub regexp_proto: (ShapeId, Vec<Value>),
}

pub struct Vm {
    pub heap: Heap,
    pub(crate) stack: Vec<Value>,
    /// The first place of the stack that is free.
    pub(crate) top: usize,
    pub(crate) frames: Vec<Frame>,
    /// The next instruction of the topmost frame.
    pub(crate) pc: usize,
    pub(crate) realms: Vec<Realm>,
    pub(crate) realm: u16,
    pub(crate) symbols: Vec<SymId>,
    pub(crate) registered: Map<JsStr, SymId>,
    pub(crate) jobs: VecDeque<Job>,
    pub(crate) modules: Modules,
    /// What weak references gave out since the last job.
    pub(crate) kept: Vec<Value>,
    /// Values that the host holds on to.
    handles: Vec<Value>,
    pub(crate) limits: Limits,
    pub(crate) depth: usize,
    pub(crate) host: Rc<dyn Host>,
    /// When the time is over, on the clock of the host.
    deadline: Option<Duration>,
    /// The script was told once that its time is over.
    warned: bool,
    /// How many bytes end the script, once it was told that it has too many.
    most: Option<usize>,
    /// The script is over, whatever still catches the error.
    ending: bool,
    /// Safe points until the next look at the clock.
    pub(crate) ticks: u32,
    pub(crate) random: u64,
    /// Rejected promises that nothing handles yet.
    pub(crate) unhandled: Vec<Value>,
    /// Those that the host was told of, and that code took care of after that.
    pub(crate) late: Vec<Value>,
    /// What the host does with a promise that a statement leaves alone.
    pub(crate) dropped: Option<Rc<DropFn>>,
    /// What the host wants to find again, and who answers for the properties of its classes.
    pub(crate) data: Option<Rc<dyn Any>>,
    pub(crate) answers: Vec<Option<Rc<dyn Answers>>>,
    pub(crate) on_missing: Option<Rc<dyn Fn(Name, &str)>>,
    /// How many of the values that Rust code holds on to belong to a loop of the host.
    pub(crate) floor: usize,
    refuses_eval: bool,
    /// The host takes `import()` over.
    pub(crate) importer: Option<Rc<ImportFn>>,
    /// Where the last value was thrown by a statement of the program.
    pub(crate) thrown: Option<(Rc<Code>, u32)>,
}
type DropFn = dyn Fn(&mut Vm, ObjId) -> Res<()>;
/// The specifier, the name of the text that asks, and the promise for the module.
pub type ImportFn = dyn Fn(&mut Vm, &str, &str, ObjId);

/// A value that the collector leaves alone until the host lets it go.
#[derive(Debug, PartialEq, Eq)]
pub struct Handle(usize);

/// Safe points between two looks at the clock.
const TICKS: u32 = 10_000;

impl Vm {
    pub fn new(host: Rc<dyn Host>, limits: Limits) -> Self {
        let mut heap = Heap::new(names::ALL);
        heap.set_limit(limits.memory);
        heap.stack = Stack::new(limits.stack);
        let symbols = builtins::SYMBOLS.iter().map(|name| {
            let text = heap.string(format!("Symbol.{}", name.trim_start_matches("r#")));
            heap.symbol(Some(text), false)
        });
        let symbols = symbols.collect();
        let seed = host.random();
        let mut vm = Self {
            heap,
            stack: vec![Value::Undefined; 4096],
            top: 0,
            frames: vec![],
            pc: 0,
            realms: vec![],
            realm: 0,
            symbols,
            registered: Map::default(),
            jobs: VecDeque::new(),
            modules: Modules::default(),
            kept: vec![],
            handles: vec![],
            limits,
            depth: 0,
            host,
            deadline: None,
            warned: false,
            most: None,
            ending: false,
            ticks: TICKS,
            random: seed | 1,
            unhandled: vec![],
            late: vec![],
            dropped: None,
            data: None,
            answers: vec![],
            on_missing: None,
            floor: 0,
            refuses_eval: false,
            importer: None,
            thrown: None,
        };
        vm.new_realm();
        vm.restart_clock();
        vm
    }
    /// Whether `eval` and the constructors of functions refuse every text, as a page can wish.
    pub fn refuse_eval(&mut self, yes: bool) {
        self.refuses_eval = yes;
    }
    pub(crate) fn may_eval(&mut self) -> Res<()> {
        if self.refuses_eval {
            return self.throw(ErrorKind::Eval, "the page allows no code from a text");
        }
        Ok(())
    }
    /// Whether the script that runs now has used up its time or its memory, and is ending.
    pub fn is_over(&self) -> bool {
        self.ending
    }
    /// Give the script its whole time again, before a new one begins.
    pub fn restart_clock(&mut self) {
        self.deadline = self
            .limits
            .time
            .and_then(|t| self.host.elapsed().checked_add(t));
        self.warned = false;
    }
    pub fn new_realm(&mut self) -> u16 {
        let realm = self.realms.len() as u16;
        let old = std::mem::replace(&mut self.realm, realm);
        builtins::install(self);
        self.realm = old;
        realm
    }
    #[inline]
    pub(crate) fn here(&self) -> &Realm {
        &self.realms[self.realm as usize]
    }
    pub fn global(&self) -> ObjId {
        self.here().global
    }
    #[inline]
    pub(crate) fn proto(&self, p: P) -> ObjId {
        self.here().protos[p as usize]
    }
    pub(crate) fn ctor(&self, p: P) -> ObjId {
        self.here().ctors[p as usize]
    }

    // New objects.

    #[inline]
    pub(crate) fn alloc(&mut self, p: P, kind: Kind) -> ObjId {
        let shape = self.here().shapes[p as usize];
        self.heap.alloc(shape, kind)
    }
    pub fn new_object(&mut self) -> ObjId {
        self.alloc(P::Object, Kind::Ordinary)
    }
    pub(crate) fn alloc_with(&mut self, proto: ObjId, kind: Kind) -> ObjId {
        let shape = self.heap.root_shape(proto);
        self.heap.alloc(shape, kind)
    }
    pub fn new_array(&mut self, values: Vec<Value>) -> ObjId {
        let len = values.len() as u32;
        self.heap.charge(values.len() * 16);
        let o = self.alloc(P::Array, Kind::Array { len, fixed: false });
        self.heap.m(o).elems = values;
        o
    }
    pub fn text(&mut self, s: impl Into<JsStr>) -> Value {
        Value::Str(self.heap.string(s))
    }
    /// A function of the library, whose `length` and `name` wait until someone looks.
    pub(crate) fn native(&mut self, def: &'static Def) -> ObjId {
        let f = self.alloc(P::Function, Kind::Native(def));
        let realm = self.realm;
        let o = self.heap.m(f);
        o.realm = realm;
        o.flags |= LAZY | if def.constructor { CONSTRUCTOR } else { 0 };
        f
    }
    /// A library function without a name that remembers values.
    pub(crate) fn closure(&mut self, f: NativeFn, len: u32, data: Vec<Value>) -> ObjId {
        let o = self.alloc(P::Function, Kind::Closure(Box::new(Closure { f, data })));
        self.heap.m(o).realm = self.realm;
        self.heap
            .add_prop(o, Key::Str(names::length), Value::from(len), C);
        self.heap
            .add_prop(o, Key::Str(names::name), Value::Str(names::empty), C);
        o
    }
    /// A value that a closure remembers.
    pub(crate) fn held(&self, c: &Call, i: usize) -> Value {
        match &self.heap.o(c.func).kind {
            Kind::Closure(f) => f.data.get(i).copied().unwrap_or(Value::Undefined),
            _ => Value::Undefined,
        }
    }
    pub(crate) fn hold(&mut self, c: &Call, i: usize, v: Value) {
        if let Kind::Closure(f) = &mut self.heap.m(c.func).kind {
            f.data[i] = v;
        }
    }

    // Errors.

    /// An error of the library, with the place in the source where it came up.
    pub fn error(&mut self, kind: ErrorKind, message: &str) -> Value {
        let p = match kind {
            ErrorKind::Error => P::Error,
            ErrorKind::Eval => P::EvalError,
            ErrorKind::Range => P::RangeError,
            ErrorKind::Reference => P::ReferenceError,
            ErrorKind::Syntax => P::SyntaxError,
            ErrorKind::Type => P::TypeError,
            ErrorKind::Uri => P::URIError,
            ErrorKind::Aggregate => P::AggregateError,
        };
        let o = self.alloc(p, Kind::Error);
        let text = self.text(message);
        self.heap.add_prop(o, Key::Str(names::message), text, WC);
        self.add_stack(o, p.name(), message, None);
        Value::Obj(o)
    }
    #[cold]
    pub fn throw<T>(&mut self, kind: ErrorKind, message: impl Display) -> Res<T> {
        Err(self.error(kind, &message.to_string()))
    }
    #[cold]
    pub fn type_error<T>(&mut self, message: impl Display) -> Res<T> {
        self.throw(ErrorKind::Type, message)
    }
    #[cold]
    pub fn range_error<T>(&mut self, message: impl Display) -> Res<T> {
        self.throw(ErrorKind::Range, message)
    }
    pub(crate) fn syntax_error(&mut self, e: &SyntaxError, source: &Source) -> Value {
        let (line, column) = source.place(e.pos);
        let place = format!("{}:{line}:{column}", source.name);
        let o = self.alloc(P::SyntaxError, Kind::Error);
        let text = self.text(e.message.as_str());
        self.heap.add_prop(o, Key::Str(names::message), text, WC);
        self.add_stack(o, "SyntaxError", &e.message, Some(place));
        Value::Obj(o)
    }
    /// The property `stack`: what went wrong, and the calls that led there.
    pub(crate) fn add_stack(&mut self, o: ObjId, name: &str, message: &str, place: Option<String>) {
        let mut text = name.to_owned();
        if !message.is_empty() {
            text += ": ";
            text += message;
        }
        if let Some(place) = place {
            text += "\n    at ";
            text += &place;
        }
        let count = self.frames.len();
        for (i, frame) in self.frames.iter().enumerate().rev().take(10) {
            let pc = if i + 1 == count { self.pc } else { frame.pc };
            let code = &frame.code;
            let (line, column) = code.source.place(code.pos(pc.saturating_sub(1)));
            let name = self.heap.peek(code.name);
            let place = format!("{}:{line}:{column}", code.source.name);
            text += &match name.as_str() {
                "" => format!("\n    at {place}"),
                name => format!("\n    at {name} ({place})"),
            };
        }
        let text = self.text(text);
        self.heap.add_prop(o, Key::Str(names::stack), text, WC);
    }
    /// Where the program last threw something with `throw`, as name, line, and column.
    pub fn thrown_at(&self) -> Option<String> {
        let (code, pos) = self.thrown.as_ref()?;
        let (line, column) = code.source.place(*pos);
        Some(format!("{}:{line}:{column}", code.source.name))
    }
    /// What a thrown value says, for a person to read. It runs no code of the script.
    pub fn describe(&mut self, e: Value) -> String {
        if let Value::Obj(o) = e {
            for key in [names::stack, names::message] {
                if let Some((Value::Str(s), attrs)) = self.own_plain(o, Key::Str(key)) {
                    if attrs & ACCESSOR == 0 {
                        return self.heap.str(s).to_text();
                    }
                }
            }
            return "an object was thrown".into();
        }
        match self.to_string(e) {
            Ok(s) => self.heap.str(s).to_text(),
            Err(_) => "a symbol was thrown".into(),
        }
    }

    // The collector, and limits.

    pub(crate) fn mark_roots(&self, m: &mut Marker) {
        m.values(&self.stack[..self.top]);
        self.frames.iter().for_each(|f| f.trace(m));
        for realm in &self.realms {
            m.object(realm.global);
            m.object(realm.thrower);
            m.object(realm.eval);
            m.object(realm.array_values);
            m.object(realm.from_async);
            realm.nexts.iter().for_each(|o| m.object(*o));
            m.values(&realm.regexp_proto.1);
            for o in realm.protos.iter().chain(&realm.ctors) {
                m.object(*o);
            }
            m.values(&realm.values);
            realm.lexical.keys().for_each(|k| m.value(Value::Str(*k)));
        }
        self.symbols.iter().for_each(|s| m.value(Value::Sym(*s)));
        self.jobs.iter().for_each(|job| job.trace(m));
        self.modules.trace(m);
        m.values(&self.kept);
        m.values(&self.handles);
        m.values(&self.unhandled);
        m.values(&self.late);
        self.thrown.iter().for_each(|t| m.code(&t.0));
    }
    pub fn collect(&mut self) {
        // What was handled since it was rejected is no longer of interest.
        let heap = &self.heap;
        self.unhandled.retain(|v| {
            v.obj().is_some_and(|o| match &heap.o(o).kind {
                Kind::Promise(p) => !p.handled,
                _ => false,
            })
        });
        let mut heap = std::mem::replace(&mut self.heap, Heap::nothing());
        let finished = heap.collect(|m| self.mark_roots(m));
        self.heap = heap;
        // A shape that is gone may come back as another, so no code may remember it.
        self.heap.forget_shapes();
        for (registry, held) in finished {
            self.jobs.push_back(Job::Cleanup(registry, held));
        }
    }
    /// A safe point: values are on the stack, and not in local variables of Rust.
    #[cold]
    pub(crate) fn pause(&mut self) -> Res<()> {
        let look = self.ticks == 0;
        if look {
            self.ticks = TICKS;
        }
        if self.ending {
            return self.end();
        }
        if self.heap.due {
            self.collect();
            let now = self.heap.bytes();
            if self.heap.full() {
                // The script can catch this the first time, however much it has by then, and
                // gets some room to do so.
                let most = *self.most.get_or_insert(now.saturating_add(64 << 20));
                if now > most {
                    return self.end();
                }
                self.heap.set_limit(now + (1 << 20));
                return self.range_error("the script needs more memory than it may have");
            }
            if now < self.limits.memory && self.most.take().is_some() {
                self.heap.set_limit(self.limits.memory);
            }
        }
        if look {
            self.look_at_clock()?;
        }
        Ok(())
    }
    /// A safe point outside of the interpreter.
    #[inline]
    pub(crate) fn rest(&mut self) -> Res<()> {
        self.ticks = self.ticks.saturating_sub(1);
        if self.heap.due || self.ticks == 0 {
            return self.pause();
        }
        Ok(())
    }
    /// End the script for good. The error passes every handler, but code that settles a
    /// promise with an error could still lose it, so each safe point from here on gives it
    /// again until the host has it. A function of the host gives this back to end the script.
    #[cold]
    pub fn end<T>(&mut self) -> Res<T> {
        self.ending = true;
        self.heap.due = true;
        self.ticks = 1;
        Err(Value::Empty)
    }
    pub(crate) fn is_ending(&self) -> bool {
        self.ending
    }
    /// What the host gets when nothing of the script runs any more.
    #[inline]
    pub(crate) fn for_host<T>(&mut self, r: Res<T>) -> Res<T> {
        if self.ending && self.depth == 0 {
            self.ending = false;
            self.most = None;
            self.ticks = TICKS;
            return Err(Value::Empty);
        }
        r
    }
    /// Let go of what `temps` still holds from the last time that the host called, but for
    /// the first values.
    pub(crate) fn forget_temps(&mut self, but: usize) {
        if self.depth == 0 {
            self.heap.temps.truncate(self.floor + but);
        }
    }
    /// Whether there is time left.
    #[cold]
    pub(crate) fn look_at_clock(&mut self) -> Res<()> {
        if self.host.interrupted() {
            return self.end();
        }
        let Some(deadline) = self.deadline else {
            return Ok(());
        };
        let now = self.host.elapsed();
        if now < deadline {
            return Ok(());
        }
        if self.warned {
            return self.end();
        }
        self.warned = true;
        self.deadline = now.checked_add(Duration::from_secs(1));
        self.range_error("the script took more time than it may")
    }
    /// The stack counts from where the host called.
    pub(crate) fn measure_stack(&mut self) {
        if self.depth == 0 {
            self.heap.stack.restart();
        }
    }
    /// Whether there is stack left for something that can go deeper and deeper.
    pub(crate) fn check_stack(&mut self) -> Res<()> {
        self.measure_stack();
        if self.heap.stack.is_full() {
            return self.range_error("too many calls inside calls");
        }
        Ok(())
    }
    /// One turn of a loop in the library, which has no safe point for the collector.
    #[inline]
    pub(crate) fn turn(&mut self) -> Res<()> {
        self.ticks = self.ticks.saturating_sub(1);
        if self.ticks == 0 {
            self.ticks = TICKS;
            if self.ending {
                return self.end();
            }
            self.look_at_clock()?;
            if self.heap.far_over() {
                return self.range_error("the script needs more memory than it may have");
            }
        }
        Ok(())
    }
    /// Whether this many bytes more may be used at once. If they do not fit, the collector
    /// runs first, so this is a safe point like a call.
    pub(crate) fn room(&mut self, bytes: usize) -> Res<()> {
        let big = bytes > 1 << 16;
        if big && !self.heap.fits(bytes) || self.heap.stress {
            self.collect();
        }
        if big && !self.heap.fits(bytes) {
            return self.range_error("the script needs more memory than it may have");
        }
        Ok(())
    }
    /// Make the stack long enough.
    #[inline]
    pub(crate) fn reserve(&mut self, len: usize) {
        if self.stack.len() < len {
            let len = len.max(self.stack.len() * 2);
            self.stack.resize(len, Value::Undefined);
        }
    }

    // For the host.

    /// Keep a value while the host needs it.
    pub fn keep(&mut self, v: Value) -> Handle {
        match self.handles.iter().position(|v| v.is_empty()) {
            Some(at) => {
                self.handles[at] = v;
                Handle(at)
            }
            None => {
                self.handles.push(v);
                Handle(self.handles.len() - 1)
            }
        }
    }
    pub fn kept(&self, h: &Handle) -> Value {
        self.handles[h.0]
    }
    pub fn release(&mut self, h: Handle) {
        self.handles[h.0] = Value::Empty;
    }
    /// The text of a string. A lone half of a pair becomes U+FFFD.
    pub fn string(&mut self, s: StrId) -> String {
        self.heap.str(s).to_text()
    }
    /// Do something with the global object and the library of another realm.
    pub fn in_realm<T>(&mut self, realm: u16, f: impl FnOnce(&mut Self) -> T) -> T {
        let old = std::mem::replace(&mut self.realm, realm);
        let r = f(self);
        self.realm = old;
        r
    }
    /// Let the collector run as soon as the script comes to a safe point.
    pub fn collect_soon(&mut self) {
        self.heap.due = true;
    }
    /// Let it run at each safe point, for tests.
    pub fn collect_always(&mut self) {
        self.heap.stress = true;
        self.heap.due = true;
    }
    /// A function that the host gives scripts.
    pub fn host_function(
        &mut self,
        name: &str,
        len: u8,
        f: impl Fn(&mut Vm, &Call) -> Res + 'static,
    ) -> ObjId {
        let name = self.heap.intern(name);
        let f = Rc::new(HostFunction {
            name,
            len,
            f: Box::new(f),
        });
        let o = self.alloc(P::Function, Kind::Host(f));
        let realm = self.realm;
        let object = self.heap.m(o);
        object.realm = realm;
        object.flags |= LAZY;
        o
    }
    /// The same, as a global function.
    pub fn global_function(
        &mut self,
        name: &str,
        len: u8,
        f: impl Fn(&mut Vm, &Call) -> Res + 'static,
    ) {
        let f = self.host_function(name, len, f);
        let global = self.global();
        self.define(global, name, Value::Obj(f));
    }
    /// Give an object of the host a property that a function computes when someone asks.
    pub fn define_getter(
        &mut self,
        o: ObjId,
        name: &str,
        f: impl Fn(&mut Vm, &Call) -> Res + 'static,
    ) {
        let key = self.heap.key(name);
        let get = self.host_function(name, 0, f);
        let desc = crate::object::Desc {
            get: Some(Value::Obj(get)),
            enumerable: Some(true),
            configurable: Some(true),
            ..Default::default()
        };
        let _ = self.define_own(o, key, &desc);
    }
    /// Say what to do with a promise that an expression statement gives and nothing takes, or
    /// that a function gave to `forEach`. It holds for texts that are compiled from then on.
    pub fn on_drop(&mut self, f: impl Fn(&mut Vm, ObjId) -> Res<()> + 'static) {
        self.dropped = Some(Rc::new(f));
    }
    pub(crate) fn drop_value(&mut self, v: Value) -> Res<()> {
        if let (Some(f), Some(p)) = (self.dropped.clone(), self.is_promise(v)) {
            self.heap.temps.push(v);
            f(self, p)?;
        }
        Ok(())
    }
    /// Give an object of the host a property.
    pub fn define(&mut self, o: ObjId, name: &str, value: Value) {
        let key = self.heap.key(name);
        // A plain object refuses nothing.
        let _ = self.define_plain(o, key, value, WC);
    }
    /// The same, and loops, `JSON.stringify`, and `show` see it.
    pub fn define_visible(&mut self, o: ObjId, name: &str, value: Value) {
        let key = self.heap.key(name);
        let _ = self.define_plain(o, key, value, WEC);
    }
    /// Rejected promises that no code took care of, since the last time that this was asked.
    pub fn unhandled_rejections(&mut self) -> Vec<Value> {
        let list = self.unhandled_promises();
        let results = list.iter().filter_map(|&p| self.promise_result(p));
        results.filter_map(Result::err).collect()
    }
    /// The same promises themselves. Nothing keeps them from the collector.
    pub fn unhandled_promises(&mut self) -> Vec<ObjId> {
        let list = std::mem::take(&mut self.unhandled);
        let list = list.iter().filter_map(|v| v.obj());
        list.filter(|&p| !self.is_handled(p)).collect()
    }
    /// Whether code takes care of what becomes of a promise.
    pub fn is_handled(&self, p: ObjId) -> bool {
        matches!(&self.heap.o(p).kind, Kind::Promise(p) if p.handled)
    }
    /// The host told of a promise that nobody took care of. Once somebody does, `handled_late`
    /// has it.
    pub fn told_of(&mut self, p: ObjId) {
        if let Kind::Promise(p) = &mut self.heap.m(p).kind {
            p.told = !p.handled;
        }
    }
    pub fn handled_late(&mut self) -> Vec<ObjId> {
        let list = std::mem::take(&mut self.late);
        list.iter().filter_map(|v| v.obj()).collect()
    }
}
