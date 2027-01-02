//! Promises, and the queue of jobs (sections 9.5 and 27.2).
use crate::{
    builtins::P,
    generator::{NEXT, THROW},
    heap::*,
    kinds::*,
    names,
    value::*,
    vm::Vm,
};

/// Something to do once no code is running.
pub enum Job {
    /// A promise was settled, with a value or an error.
    React(Reaction, Result<Value, Value>),
    /// Call `then` of an object that a promise was resolved with.
    Adopt {
        promise: ObjId,
        object: Value,
        then: Value,
    },
    /// Tell a finalization registry that an object is gone.
    Cleanup(ObjId, Value),
}
impl Job {
    pub fn trace(&self, m: &mut Marker) {
        match self {
            Job::React(reaction, r) => {
                reaction.trace(m);
                let (Ok(v) | Err(v)) = r;
                m.value(*v);
            }
            Job::Adopt {
                promise,
                object,
                then,
            } => {
                m.object(*promise);
                m.value(*object);
                m.value(*then);
            }
            Job::Cleanup(registry, held) => {
                m.object(*registry);
                m.value(*held);
            }
        }
    }
}

/// A promise and the functions that settle it. For a plain promise of the library the
/// functions are empty, and it is settled directly.
#[derive(Clone, Copy)]
pub struct Capability {
    pub promise: Value,
    pub resolve: Value,
    pub reject: Value,
}

impl Vm {
    // For the host.

    /// A promise for something that the host does. See `settle_promise`.
    pub fn new_promise(&mut self) -> ObjId {
        self.new_promise_object()
    }
    /// Say how it went. The code that waits for it runs in `run_jobs`.
    pub fn settle_promise(&mut self, promise: ObjId, r: Res) {
        match r {
            Ok(v) => self.resolve_promise(promise, v),
            Err(e) => self.reject_promise(promise, e),
        }
    }
    /// Say that the host looks after what a promise is rejected with.
    pub fn handle_promise(&mut self, promise: ObjId) {
        if let Kind::Promise(p) = &mut self.heap.m(promise).kind {
            p.handled = true;
        }
    }
    /// The state of a promise: None while it is pending.
    pub fn promise_result(&self, promise: ObjId) -> Option<Res> {
        let Kind::Promise(p) = &self.heap.o(promise).kind else {
            return None;
        };
        match p.state {
            State::Pending => None,
            State::Fulfilled => Some(Ok(p.result)),
            State::Rejected => Some(Err(p.result)),
        }
    }
    /// Whether a value is a promise that has not settled.
    pub fn is_pending(&self, v: Value) -> bool {
        let kind = v.obj().map(|o| &self.heap.o(o).kind);
        matches!(kind, Some(Kind::Promise(p)) if matches!(p.state, State::Pending))
    }
    /// Run jobs until there are none. Only a script that is over its limits gives an error.
    /// The result of the last script stays.
    pub fn run_jobs(&mut self) -> Res<()> {
        self.forget_temps(1);
        self.measure_stack();
        self.depth += 1;
        let r = self.run_all_jobs();
        self.depth -= 1;
        self.for_host(r)
    }
    fn run_all_jobs(&mut self) -> Res<()> {
        while let Some(job) = self.jobs.pop_front() {
            self.run_job(job)?;
            if self.is_ending() {
                break;
            }
        }
        self.kept.clear();
        Ok(())
    }
    /// Forget what `run_jobs` and `unhandled_rejections` still have, because the script that left
    /// it is over.
    pub fn forget_jobs(&mut self) {
        self.jobs.clear();
        self.unhandled.clear();
        self.late.clear();
    }
    pub(crate) fn run_job(&mut self, job: Job) -> Res<()> {
        self.kept.clear();
        let mark = self.heap.temps.len();
        let r = match job {
            Job::React(reaction, r) => {
                let (Ok(v) | Err(v)) = r;
                self.heap.temps.push(v);
                self.react(reaction, r)
            }
            Job::Adopt {
                promise,
                object,
                then,
            } => {
                let c = self.resolving(promise);
                match self.call(then, object, &[c.resolve, c.reject]) {
                    Err(e) if !e.is_empty() => self.call(c.reject, Value::Undefined, &[e]),
                    r => r,
                }
            }
            Job::Cleanup(registry, held) => {
                let f = match &self.heap.o(registry).kind {
                    Kind::Registry(r) => r.callback,
                    _ => Value::Undefined,
                };
                self.call(f, Value::Undefined, &[held])
            }
        };
        self.heap.temps.truncate(mark);
        match r {
            Err(Value::Empty) => Err(Value::Empty),
            _ => Ok(()),
        }
    }
    fn react(&mut self, reaction: Reaction, r: Result<Value, Value>) -> Res {
        let (promise, resolve, reject, done, failed) = match reaction {
            Reaction::Resume(gen) => {
                return match r {
                    Ok(v) => self.resume(gen, NEXT, v),
                    Err(e) => self.resume(gen, THROW, e),
                };
            }
            Reaction::Then {
                promise,
                resolve,
                reject,
                done,
                failed,
            } => (promise, resolve, reject, done, failed),
        };
        self.heap
            .temps
            .extend([promise, resolve, reject, done, failed]);
        let (f, v) = match r {
            Ok(v) => (done, v),
            Err(v) => (failed, v),
        };
        let r = if f.is_undefined() {
            r
        } else {
            self.call(f, Value::Undefined, &[v])
        };
        if let Err(Value::Empty) = r {
            return r;
        }
        let c = Capability {
            promise,
            resolve,
            reject,
        };
        if promise.is_undefined() {
            return Ok(Value::Undefined);
        }
        self.finish(&c, r)?;
        Ok(Value::Undefined)
    }

    // Promises.

    pub(crate) fn new_promise_object(&mut self) -> ObjId {
        let p = self.proto(P::Promise);
        self.promise_with(p)
    }
    pub(crate) fn promise_with(&mut self, proto: ObjId) -> ObjId {
        let p = Promise {
            state: State::Pending,
            result: Value::Undefined,
            reactions: vec![],
            handled: false,
            told: false,
        };
        self.heap.charge(80);
        self.alloc_with(proto, Kind::Promise(Box::new(p)))
    }
    /// The promise that a value is.
    pub fn is_promise(&self, v: Value) -> Option<ObjId> {
        v.obj()
            .filter(|o| matches!(self.heap.o(*o).kind, Kind::Promise(_)))
    }
    fn settle_with(&mut self, p: ObjId, r: Result<Value, Value>) {
        // The end of the script is no reason that a program can have.
        if let Err(Value::Empty) = r {
            return;
        }
        let Kind::Promise(promise) = &mut self.heap.m(p).kind else {
            return;
        };
        if promise.state != State::Pending {
            return;
        }
        (promise.state, promise.result) = match r {
            Ok(v) => (State::Fulfilled, v),
            Err(e) => (State::Rejected, e),
        };
        let reactions = std::mem::take(&mut promise.reactions);
        let unhandled = r.is_err() && !promise.handled;
        if unhandled {
            self.unhandled.push(Value::Obj(p));
        }
        for reaction in reactions {
            self.jobs.push_back(Job::React(reaction, r));
        }
    }
    pub(crate) fn reject_promise(&mut self, p: ObjId, e: Value) {
        self.settle_with(p, Err(e))
    }
    /// Settle it with a value as it is, though that has a `then` of its own.
    pub(crate) fn fulfill_promise(&mut self, p: ObjId, v: Value) {
        self.settle_with(p, Ok(v))
    }
    /// What the function `resolve` of a promise does, the first time.
    pub(crate) fn resolve_promise(&mut self, p: ObjId, v: Value) {
        let Value::Obj(o) = v else {
            return self.settle_with(p, Ok(v));
        };
        if o == p {
            if let Err(e) = self.type_error::<()>("a promise cannot be resolved with itself") {
                self.reject_promise(p, e);
            }
            return;
        }
        match self.get(o, Key::Str(names::then)) {
            Ok(then) if self.is_callable(then) => self.jobs.push_back(Job::Adopt {
                promise: p,
                object: v,
                then,
            }),
            Ok(_) => self.settle_with(p, Ok(v)),
            Err(e) => self.reject_promise(p, e),
        }
    }
    /// The two functions that settle a promise, of which only the first call counts.
    pub(crate) fn resolving(&mut self, p: ObjId) -> Capability {
        let flag = self.alloc(P::Object, Kind::Boolean(false));
        let data = vec![Value::Obj(p), Value::Obj(flag)];
        let resolve = self.closure(resolve_once, 1, data.clone());
        let reject = self.closure(reject_once, 1, data);
        Capability {
            promise: Value::Obj(p),
            resolve: Value::Obj(resolve),
            reject: Value::Obj(reject),
        }
    }
    /// A new promise that this constructor makes (section 27.2.1.5).
    pub(crate) fn capability(&mut self, ctor: Value) -> Res<Capability> {
        if ctor.obj() == Some(self.ctor(P::Promise)) {
            return Ok(Capability {
                promise: Value::Obj(self.new_promise_object()),
                resolve: Value::Empty,
                reject: Value::Empty,
            });
        }
        let Some(f) = ctor.obj().filter(|_| self.is_constructor(ctor)) else {
            return self.type_error("this is no constructor of promises");
        };
        let data = vec![Value::Undefined, Value::Undefined];
        let executor = self.closure(executor, 2, data);
        let promise = self.construct(f, &[Value::Obj(executor)], f)?;
        let part = |i: usize| match &self.heap.o(executor).kind {
            Kind::Closure(c) => c.data[i],
            _ => Value::Undefined,
        };
        let (resolve, reject) = (part(0), part(1));
        if !self.is_callable(resolve) || !self.is_callable(reject) {
            return self.type_error("the constructor gave no functions to settle its promise");
        }
        Ok(Capability {
            promise: Value::Obj(promise),
            resolve,
            reject,
        })
    }
    /// The same, with functions that a program can see.
    pub(crate) fn open_capability(&mut self, ctor: Value) -> Res<Capability> {
        let c = self.capability(ctor)?;
        match c.promise {
            Value::Obj(p) if c.resolve.is_empty() => Ok(self.resolving(p)),
            _ => Ok(c),
        }
    }
    /// Settle a promise with the end of something.
    pub(crate) fn finish(&mut self, c: &Capability, r: Res) -> Res<()> {
        if let (true, Value::Obj(p)) = (c.resolve.is_empty(), c.promise) {
            match r {
                Ok(v) => self.resolve_promise(p, v),
                Err(Value::Empty) => return Err(Value::Empty),
                Err(e) => self.reject_promise(p, e),
            }
            return Ok(());
        }
        let (f, v) = match r {
            Ok(v) => (c.resolve, v),
            Err(Value::Empty) => return Err(Value::Empty),
            Err(e) => (c.reject, e),
        };
        self.call(f, Value::Undefined, &[v])?;
        Ok(())
    }
    /// The promise for a value: the value itself, if it is one of this constructor.
    pub(crate) fn promise_of(&mut self, ctor: Value, v: Value) -> Res {
        if let Some(p) = self.is_promise(v) {
            let c = self.get(p, Key::Str(names::constructor))?;
            if self.same(c, ctor, true) {
                return Ok(v);
            }
        }
        let c = self.capability(ctor)?;
        self.finish(&c, Ok(v))?;
        Ok(c.promise)
    }
    /// The same for the constructor of the library.
    pub(crate) fn promise_resolve(&mut self, v: Value) -> Res<ObjId> {
        let ctor = Value::Obj(self.ctor(P::Promise));
        match self.promise_of(ctor, v)? {
            Value::Obj(p) => Ok(p),
            _ => self.type_error("this is no promise"),
        }
    }
    /// Do something once a promise is settled.
    pub(crate) fn when_settled(&mut self, p: ObjId, reaction: Reaction) {
        self.heap.charge(96);
        let Kind::Promise(promise) = &mut self.heap.m(p).kind else {
            return;
        };
        promise.handled = true;
        if std::mem::take(&mut promise.told) {
            self.late.push(Value::Obj(p));
        }
        let Kind::Promise(promise) = &mut self.heap.m(p).kind else {
            return;
        };
        let r = match promise.state {
            State::Pending => return promise.reactions.push(reaction),
            State::Fulfilled => Ok(promise.result),
            State::Rejected => Err(promise.result),
        };
        self.jobs.push_back(Job::React(reaction, r));
    }
    /// Call one of two functions of the library once a promise is settled.
    pub(crate) fn then_call(&mut self, p: ObjId, done: ObjId, failed: ObjId) {
        let reaction = Reaction::Then {
            promise: Value::Undefined,
            resolve: Value::Undefined,
            reject: Value::Undefined,
            done: Value::Obj(done),
            failed: Value::Obj(failed),
        };
        self.when_settled(p, reaction);
    }
}

fn first_time(vm: &mut Vm, c: &Call) -> Option<ObjId> {
    if let Value::Obj(flag) = vm.held(c, 1) {
        if let Kind::Boolean(settled) = &mut vm.heap.m(flag).kind {
            if std::mem::replace(settled, true) {
                return None;
            }
        }
    }
    vm.held(c, 0).obj()
}
fn resolve_once(vm: &mut Vm, c: &Call) -> Res {
    if let Some(p) = first_time(vm, c) {
        vm.resolve_promise(p, c.arg(vm, 0));
    }
    Ok(Value::Undefined)
}
fn reject_once(vm: &mut Vm, c: &Call) -> Res {
    if let Some(p) = first_time(vm, c) {
        vm.reject_promise(p, c.arg(vm, 0));
    }
    Ok(Value::Undefined)
}
fn executor(vm: &mut Vm, c: &Call) -> Res {
    if !vm.held(c, 0).is_undefined() || !vm.held(c, 1).is_undefined() {
        return vm.type_error("the functions of a promise were given twice");
    }
    vm.hold(c, 0, c.arg(vm, 0));
    vm.hold(c, 1, c.arg(vm, 1));
    Ok(Value::Undefined)
}
