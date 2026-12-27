//! Functions that stop in their middle: generators, async functions, and modules. The frame
//! and its registers move to the heap, and come back when the function goes on.
use crate::{
    builtins::P,
    code::*,
    kinds::*,
    names,
    value::*,
    vm::{Frame, Vm},
};

/// How a function goes on: with a value, with an error, or with a `return`.
pub const NEXT: u8 = 0;
pub const THROW: u8 = 1;
pub const RETURN: u8 = 2;

impl Vm {
    fn generator(&mut self, gen: ObjId) -> Option<&mut Generator> {
        match &mut self.heap.m(gen).kind {
            Kind::Generator(g) => Some(g),
            _ => None,
        }
    }
    pub(crate) fn gen_state(&mut self, gen: ObjId) -> GenState {
        self.generator(gen).map_or(GenState::Done, |g| g.state)
    }
    pub(crate) fn set_gen_state(&mut self, gen: ObjId, state: GenState) {
        if let Some(g) = self.generator(gen) {
            g.state = state;
        }
    }
    fn new_generator(&mut self, proto: ObjId, kind: GenKind, promise: Value) -> ObjId {
        let g = Generator {
            kind,
            state: GenState::Start,
            saved: None,
            promise,
            queue: vec![],
        };
        self.alloc_with(proto, Kind::Generator(Box::new(g)))
    }
    /// Move the topmost frame, which is about to be left, into its generator.
    fn save(&mut self, gen: ObjId, state: GenState) {
        let Some(frame) = self.frames.last_mut() else {
            return;
        };
        let from = frame.base - 2;
        let to = frame.base + usize::from(frame.code.regs);
        let saved = Saved {
            frame: Frame {
                code: frame.code.clone(),
                func: frame.func,
                env: frame.env,
                base: 0,
                pc: self.pc,
                ret: 0,
                new_target: frame.new_target,
                realm: frame.realm,
                gen,
                args: std::mem::take(&mut frame.args),
                entry: true,
            },
            regs: self.stack[from..to].to_vec(),
        };
        self.heap.charge(saved.regs.len() * 16 + 128);
        if let Some(g) = self.generator(gen) {
            g.saved = Some(Box::new(saved));
            g.state = state;
        }
    }
    /// The call of a generator function: it gives the generator, and has run nothing yet but
    /// the parameters.
    pub(crate) fn start_generator(&mut self) -> Res {
        let Some(frame) = self.frames.last() else {
            return Ok(Value::Undefined);
        };
        let (kind, p) = if frame.code.is_async {
            (GenKind::Async, P::AsyncGenerator)
        } else {
            (GenKind::Sync, P::Generator)
        };
        let func = frame.func;
        let proto = match self.get(func, Key::Str(names::prototype))? {
            Value::Obj(o) => o,
            _ => {
                let realm = self.heap.o(func).realm;
                self.realms[usize::from(realm)].protos[p as usize]
            }
        };
        let gen = self.new_generator(proto, kind, Value::Undefined);
        self.save(gen, GenState::Start);
        Ok(Value::Obj(gen))
    }
    pub(crate) fn start_async(&mut self) {
        let promise = Value::Obj(self.new_promise_object());
        let proto = self.proto(P::Object);
        let gen = self.new_generator(proto, GenKind::Function, promise);
        if let Some(frame) = self.frames.last_mut() {
            frame.gen = gen;
        }
    }
    /// The code of a module, which has not begun to run.
    pub(crate) fn start_module(&mut self, code: &std::rc::Rc<Code>, promise: Value) -> ObjId {
        self.start_text(code, promise, GenKind::Module)
    }
    /// The same for a script that awaits.
    pub(crate) fn start_script(&mut self, code: &std::rc::Rc<Code>, promise: Value) -> ObjId {
        let gen = self.start_text(code, promise, GenKind::Script);
        let this = Value::Obj(self.global());
        if let Some(saved) = self.generator(gen).and_then(|g| g.saved.as_mut()) {
            saved.regs[1] = this;
        }
        gen
    }
    fn start_text(&mut self, code: &std::rc::Rc<Code>, promise: Value, kind: GenKind) -> ObjId {
        let proto = self.proto(P::Object);
        let gen = self.new_generator(proto, kind, promise);
        let saved = Saved {
            frame: Frame {
                code: code.clone(),
                func: ObjId::NONE,
                env: EnvId::NONE,
                base: 0,
                pc: 0,
                ret: 0,
                new_target: ObjId::NONE,
                realm: self.realm,
                gen,
                args: vec![],
                entry: true,
            },
            regs: vec![Value::Undefined; usize::from(code.regs) + 2],
        };
        if let Some(g) = self.generator(gen) {
            g.saved = Some(Box::new(saved));
        }
        gen
    }
    /// The environment of a module that has made its functions.
    pub(crate) fn saved_env(&mut self, gen: ObjId) -> EnvId {
        let saved = self.generator(gen).and_then(|g| g.saved.as_ref());
        saved.map_or(EnvId::NONE, |s| s.frame.env)
    }
    pub(crate) fn set_gen_promise(&mut self, gen: ObjId, promise: Value) {
        if let Some(g) = self.generator(gen) {
            g.promise = promise;
        }
    }
    /// Put what came in where the instruction that stopped wants it. The result says whether
    /// it is an error to throw there.
    fn hand_over(&mut self, how: u8, v: Value) -> bool {
        let Some(frame) = self.frames.last() else {
            return false;
        };
        let op = self.pc.checked_sub(1).map(|at| frame.code.ops[at]);
        let base = frame.base;
        match op {
            Some(Op::Yield(d, _, h) | Op::YieldRaw(d, _, h)) => {
                self.stack[base + usize::from(d)] = v;
                self.stack[base + usize::from(h)] = Value::Num(how.into());
                false
            }
            Some(Op::Await(d, _)) if how == NEXT => {
                self.stack[base + usize::from(d)] = v;
                false
            }
            _ => how == THROW,
        }
    }
    /// Go on with a function that stopped, until it stops again or ends.
    pub(crate) fn resume(&mut self, gen: ObjId, how: u8, v: Value) -> Res {
        let saved = match self.generator(gen) {
            Some(g) => {
                let started = g.state != GenState::Start || g.kind != GenKind::Function;
                if started {
                    g.state = GenState::Running;
                }
                g.saved.take()
            }
            None => None,
        };
        let Some(saved) = saved else {
            return Ok(Value::Undefined);
        };
        let mut room = self.check_stack();
        if self.frames.len() >= self.limits.frames {
            room = self.range_error("too many calls inside calls");
        }
        if room.is_err() {
            if let Some(g) = self.generator(gen) {
                g.saved = Some(saved);
            }
            return room.map(|()| Value::Undefined);
        }
        let (top, pc, realm) = (self.top, self.pc, self.realm);
        self.depth += 1;
        if let Some(frame) = self.frames.last_mut() {
            frame.pc = pc;
        }
        let Saved { mut frame, regs } = *saved;
        self.reserve(top + regs.len());
        self.stack[top..top + regs.len()].copy_from_slice(&regs);
        frame.base = top + 2;
        self.pc = frame.pc;
        self.realm = frame.realm;
        self.top = top + regs.len();
        self.frames.push(frame);
        let r = if self.hand_over(how, v) {
            match self.unwind(v) {
                Ok(None) => self.run(),
                Ok(Some(v)) => Ok(v),
                Err(e) => Err(e),
            }
        } else {
            self.run()
        };
        self.depth -= 1;
        (self.top, self.pc, self.realm) = (top, pc, realm);
        let r = self.for_host(r);
        let (Ok(v) | Err(v)) = r;
        self.heap.temps.push(v);
        r
    }

    // What the instructions do.

    /// `yield`. The frame is left with the value that comes back, unless an async generator
    /// goes on at once because someone asked already.
    pub(crate) fn suspend(&mut self, v: Value, raw: bool) -> Option<Value> {
        let gen = self.frames.last().map_or(ObjId::NONE, |f| f.gen);
        if self.generator(gen).is_none_or(|g| g.kind != GenKind::Async) {
            let state = if raw {
                GenState::YieldedRaw
            } else {
                GenState::Yielded
            };
            self.save(gen, state);
            return self.leave(v);
        }
        self.answer(gen, Ok(v), false);
        let next = self.generator(gen).and_then(|g| g.queue.first().copied());
        let Some((how, v, _)) = next else {
            self.save(gen, GenState::Yielded);
            return self.leave(Value::Undefined);
        };
        if how == RETURN {
            match self.await_then(gen, v) {
                Ok(()) => {
                    self.save(gen, GenState::Waiting);
                    return self.leave(Value::Undefined);
                }
                Err(e) => {
                    self.hand_over(THROW, e);
                    return None;
                }
            }
        }
        self.hand_over(how, v);
        None
    }
    /// Begin to wait for a value. The result is what the caller gets.
    pub(crate) fn await_value(&mut self, v: Value) -> Res {
        let gen = self.frames.last().map_or(ObjId::NONE, |f| f.gen);
        let p = self.promise_resolve(v)?;
        let first = self.generator(gen).filter(|g| g.state == GenState::Start);
        let out = first.map_or(Value::Undefined, |g| g.promise);
        self.save(gen, GenState::Waiting);
        self.when_settled(p, Reaction::Resume(gen));
        Ok(out)
    }
    pub(crate) fn leave_waiting(&mut self, v: Value) -> Option<Value> {
        self.leave(v)
    }
    /// The function returned. The result is what the caller gets.
    pub(crate) fn async_returned(&mut self, gen: ObjId, v: Value) -> Value {
        let Some(g) = self.generator(gen) else {
            return v;
        };
        let (kind, promise) = (g.kind, g.promise);
        let first = g.state == GenState::Start;
        g.state = GenState::Done;
        match kind {
            GenKind::Sync => v,
            GenKind::Async => {
                self.set_gen_state(gen, GenState::Returning);
                self.answer(gen, Ok(v), true);
                self.drain(gen);
                Value::Undefined
            }
            GenKind::Script => {
                if let Value::Obj(p) = promise {
                    self.fulfill_promise(p, v);
                }
                Value::Undefined
            }
            GenKind::Function | GenKind::Module => {
                if let Value::Obj(p) = promise {
                    self.resolve_promise(p, v);
                }
                if first {
                    promise
                } else {
                    Value::Undefined
                }
            }
        }
    }
    /// The function threw. If that rejects a promise, the result is what the caller gets.
    pub(crate) fn async_failed(&mut self, gen: ObjId, e: Value) -> Option<Value> {
        let g = self.generator(gen)?;
        let (kind, promise) = (g.kind, g.promise);
        let first = g.state == GenState::Start;
        g.state = GenState::Done;
        if e.is_empty() {
            return None;
        }
        match kind {
            GenKind::Sync => None,
            GenKind::Async => {
                self.set_gen_state(gen, GenState::Returning);
                self.answer(gen, Err(e), true);
                self.drain(gen);
                Some(Value::Undefined)
            }
            GenKind::Function | GenKind::Module | GenKind::Script => {
                let p = promise.obj()?;
                self.reject_promise(p, e);
                Some(if first { promise } else { Value::Undefined })
            }
        }
    }

    // Generators, as programs call them.

    /// `next`, `throw`, and `return` of a generator.
    pub(crate) fn generator_step(&mut self, gen: Value, how: u8, v: Value) -> Res {
        match self.generator_value(gen, how, v)? {
            (v, None) => Ok(v),
            (v, Some(done)) => Ok(self.result(v, done)),
        }
    }
    /// The same, with the value and whether it is the last. A result that another iterator
    /// made comes as it is, and says nothing about that.
    pub(crate) fn generator_value(
        &mut self,
        gen: Value,
        how: u8,
        v: Value,
    ) -> Res<(Value, Option<bool>)> {
        let id = gen.obj().filter(|o| match &self.heap.o(*o).kind {
            Kind::Generator(g) => g.kind == GenKind::Sync,
            _ => false,
        });
        let Some(gen) = id else {
            return self.type_error("this is no generator");
        };
        let mut state = self.gen_state(gen);
        if state == GenState::Running {
            return self.type_error("the generator is running already");
        }
        if state == GenState::Start && how != NEXT {
            state = GenState::Done;
            if let Some(g) = self.generator(gen) {
                g.state = state;
                g.saved = None;
            }
        }
        if state == GenState::Done {
            return match how {
                NEXT => Ok((Value::Undefined, Some(true))),
                THROW => Err(v),
                _ => Ok((v, Some(true))),
            };
        }
        let v = self.resume(gen, how, v)?;
        let done = match self.gen_state(gen) {
            GenState::Yielded => Some(false),
            GenState::YieldedRaw => None,
            _ => Some(true),
        };
        Ok((v, done))
    }

    // Async generators (section 27.6).

    pub(crate) fn async_generator_step(&mut self, gen: Value, how: u8, v: Value) -> Res {
        let promise = Value::Obj(self.new_promise_object());
        let id = gen.obj().filter(|o| match &self.heap.o(*o).kind {
            Kind::Generator(g) => g.kind == GenKind::Async,
            _ => false,
        });
        let Some(gen) = id else {
            let e = self.type_error::<()>("this is no async generator");
            if let (Err(e), Value::Obj(p)) = (e, promise) {
                self.reject_promise(p, e);
            }
            return Ok(promise);
        };
        let mut state = self.gen_state(gen);
        if state == GenState::Start && how == THROW {
            self.set_gen_state(gen, GenState::Done);
            state = GenState::Done;
        }
        if state == GenState::Done && how != RETURN {
            if let Value::Obj(p) = promise {
                if how == THROW {
                    self.reject_promise(p, v);
                } else {
                    let r = self.result(Value::Undefined, true);
                    self.resolve_promise(p, r);
                }
            }
            return Ok(promise);
        }
        if let Some(g) = self.generator(gen) {
            g.queue.push((how, v, promise));
        }
        self.heap.charge(48);
        match state {
            GenState::Start | GenState::Done if how == RETURN => {
                self.set_gen_state(gen, GenState::Returning);
                self.await_return(gen);
            }
            GenState::Start => {
                self.resume(gen, NEXT, v)?;
            }
            GenState::Yielded if how == RETURN => match self.await_then(gen, v) {
                Ok(()) => self.set_gen_state(gen, GenState::Waiting),
                Err(e) => {
                    self.resume(gen, THROW, e)?;
                }
            },
            GenState::Yielded => {
                self.resume(gen, how, v)?;
            }
            _ => {}
        }
        Ok(promise)
    }
    /// Settle the promise of the first call that waits.
    fn answer(&mut self, gen: ObjId, r: Res, done: bool) {
        let Some(g) = self.generator(gen).filter(|g| !g.queue.is_empty()) else {
            return;
        };
        let (_, _, promise) = g.queue.remove(0);
        let Value::Obj(p) = promise else { return };
        self.heap.temps.push(promise);
        match r {
            Ok(v) => {
                let r = self.result(v, done);
                self.resolve_promise(p, r);
            }
            Err(e) => self.reject_promise(p, e),
        }
    }
    /// The generator is over. Answer the calls that came in, up to a `return`, whose value
    /// may be a promise.
    fn drain(&mut self, gen: ObjId) {
        loop {
            let next = self.generator(gen).and_then(|g| g.queue.first().copied());
            match next {
                None => {
                    self.set_gen_state(gen, GenState::Done);
                    return;
                }
                Some((RETURN, ..)) => return self.await_return(gen),
                Some((THROW, e, _)) => self.answer(gen, Err(e), true),
                Some(_) => self.answer(gen, Ok(Value::Undefined), true),
            }
        }
    }
    fn await_return(&mut self, gen: ObjId) {
        let next = self.generator(gen).and_then(|g| g.queue.first().copied());
        let Some((_, v, _)) = next else { return };
        match self.promise_resolve(v) {
            Ok(p) => {
                let data = vec![Value::Obj(gen)];
                let done = self.closure(returned, 1, data.clone());
                let failed = self.closure(return_failed, 1, data);
                self.then_call(p, done, failed);
            }
            Err(e) => {
                self.answer(gen, Err(e), true);
                self.drain(gen);
            }
        }
    }
    /// Wait for the value of a `return` before the generator sees it.
    fn await_then(&mut self, gen: ObjId, v: Value) -> Res<()> {
        let p = self.promise_resolve(v)?;
        let data = vec![Value::Obj(gen)];
        let done = self.closure(go_return, 1, data.clone());
        let failed = self.closure(go_throw, 1, data);
        self.then_call(p, done, failed);
        Ok(())
    }

    // `yield*` (section 15.5.5).

    /// One step: hand what came in on to the inner iterator.
    pub(crate) fn delegate(&mut self, at: usize) -> Res<()> {
        let how = match self.stack[at + 4] {
            Value::Num(n) => n as u8,
            _ => NEXT,
        };
        let v = self.stack[at + 3];
        let object = self.stack[at];
        if self.stack[at + 1].is_empty() {
            // The elements of an array, whose iterator has only `next`.
            match how {
                NEXT => {
                    let v = self.iter_next(at)?;
                    self.stack[at + 1] = Value::Empty;
                    self.stack[at + 3] = self.result(v.unwrap_or(Value::Undefined), v.is_none());
                }
                THROW => self.stack[at + 4] = Value::Num(4.0),
                _ => self.stack[at + 4] = Value::Num(3.0),
            }
            return Ok(());
        }
        match how {
            NEXT => {
                self.stack[at + 3] = self.call(self.stack[at + 1], object, &[v])?;
            }
            THROW => match self.method(object, Key::Str(names::throw))? {
                Some(f) => {
                    self.stack[at + 3] = self.call(f, object, &[v])?;
                    self.stack[at + 4] = Value::Num(0.0);
                }
                None => {
                    self.stack[at + 4] = Value::Num(4.0);
                    self.stack[at + 3] = Value::Undefined;
                    if let Some(f) = self.method(object, Key::Str(names::r#return))? {
                        self.stack[at + 3] = self.call(f, object, &[])?;
                        let is_async = self.frames.last().is_some_and(|f| f.code.is_async);
                        if !is_async && !self.stack[at + 3].is_object() {
                            return self.type_error("the result of an iterator is no object");
                        }
                    }
                }
            },
            _ => match self.method(object, Key::Str(names::r#return))? {
                Some(f) => self.stack[at + 3] = self.call(f, object, &[v])?,
                None => self.stack[at + 4] = Value::Num(3.0),
            },
        }
        Ok(())
    }
    /// Look at the result of a step.
    pub(crate) fn delegate_result(&mut self, at: usize) -> Res<()> {
        let how = match self.stack[at + 4] {
            Value::Num(n) => n as u8,
            _ => NEXT,
        };
        if how == 4 {
            return self.type_error("the iterator has no method throw");
        }
        if how == 3 {
            self.stack[at + 4] = Value::Num(2.0);
            self.stack[at + 5] = Value::Bool(true);
            return Ok(());
        }
        let Value::Obj(r) = self.stack[at + 3] else {
            return self.type_error("the result of an iterator is no object");
        };
        let done = self.get(r, Key::Str(names::done))?;
        let done = self.truthy(done);
        self.stack[at + 5] = Value::Bool(done);
        if done || self.frames.last().is_some_and(|f| f.code.is_async) {
            self.stack[at + 3] = self.get(r, Key::Str(names::value))?;
        }
        Ok(())
    }
}

fn held_generator(vm: &Vm, c: &Call) -> ObjId {
    vm.held(c, 0).obj().unwrap_or(ObjId::NONE)
}
fn returned(vm: &mut Vm, c: &Call) -> Res {
    let gen = held_generator(vm, c);
    vm.answer(gen, Ok(c.arg(vm, 0)), true);
    vm.drain(gen);
    Ok(Value::Undefined)
}
fn return_failed(vm: &mut Vm, c: &Call) -> Res {
    let gen = held_generator(vm, c);
    vm.answer(gen, Err(c.arg(vm, 0)), true);
    vm.drain(gen);
    Ok(Value::Undefined)
}
fn go_return(vm: &mut Vm, c: &Call) -> Res {
    let gen = held_generator(vm, c);
    vm.resume(gen, RETURN, c.arg(vm, 0))
}
fn go_throw(vm: &mut Vm, c: &Call) -> Res {
    let gen = held_generator(vm, c);
    vm.resume(gen, THROW, c.arg(vm, 0))
}
