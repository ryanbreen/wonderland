//! The loop that runs code, and calls.
use crate::{
    builtins::P,
    code::*,
    convert::{as_index, remainder, to_int32, Arith},
    heap::*,
    kinds::*,
    names,
    object::GETTER,
    value::*,
    vm::{Frame, Vm},
};
use std::rc::Rc;

/// The `holder` of a place that remembers a global variable of `let` or `const`.
pub const LEXICAL: u32 = u32::MAX - 1;
/// The place for a result that Rust code waits for.
pub const NOWHERE: usize = usize::MAX;
/// The most arguments of one call.
const MOST_ARGS: usize = 1 << 19;

impl Vm {
    // Calls.

    pub fn call(&mut self, f: Value, this: Value, args: &[Value]) -> Res {
        self.call_with(f, this, args, ObjId::NONE)
    }
    pub(crate) fn construct(&mut self, f: ObjId, args: &[Value], new_target: ObjId) -> Res<ObjId> {
        match self.call_with(Value::Obj(f), Value::Empty, args, new_target)? {
            Value::Obj(o) => Ok(o),
            _ => self.type_error("the constructor made no object"),
        }
    }
    fn call_with(&mut self, f: Value, this: Value, args: &[Value], new_target: ObjId) -> Res {
        let at = self.top;
        self.reserve(at + args.len() + 2);
        self.stack[at] = f;
        self.stack[at + 1] = this;
        self.stack[at + 2..at + 2 + args.len()].copy_from_slice(args);
        // The caller may look at these once more, after the call.
        self.heap.temps.extend([f, this]);
        if new_target != ObjId::NONE {
            self.heap.temps.push(Value::Obj(new_target));
        }
        self.heap.temps.extend_from_slice(args);
        self.call_at(at, args.len(), new_target)
    }
    /// Call what lies on the stack, and wait for the result.
    fn call_at(&mut self, at: usize, argc: usize, new_target: ObjId) -> Res {
        let (top, pc, realm) = (self.top, self.pc, self.realm);
        self.check_stack()?;
        self.depth += 1;
        self.top = top.max(at + 2 + argc);
        // The collector and the clock get their turn here too. A loop of the library that
        // calls a function has no other place for them, if that function has none.
        let r = self.rest();
        let r = match r.and_then(|()| self.enter(at, argc, NOWHERE, new_target)) {
            Ok(Some(v)) => Ok(v),
            Ok(None) => {
                if let Some(frame) = self.frames.last_mut() {
                    frame.entry = true;
                }
                self.run()
            }
            Err(e) => Err(e),
        };
        self.depth -= 1;
        (self.top, self.pc, self.realm) = (top, pc, realm);
        let r = self.for_host(r);
        let (Ok(v) | Err(v)) = r;
        self.heap.temps.push(v);
        r
    }
    /// Begin a call. The function, `this`, and the arguments lie on the stack from `at` on.
    /// A library function has its result at once, and other code gets a frame.
    pub(crate) fn enter(
        &mut self,
        at: usize,
        argc: usize,
        ret: usize,
        new_target: ObjId,
    ) -> Res<Option<Value>> {
        let mut argc = argc;
        let mut new_target = new_target;
        let is_new = new_target != ObjId::NONE;
        loop {
            let Value::Obj(o) = self.stack[at] else {
                return self.not_callable(is_new);
            };
            let object = self.heap.o(o);
            if is_new && !self.is_constructor(Value::Obj(o)) {
                return self.not_callable(true);
            }
            let (code, env, fields) = match &object.kind {
                Kind::Func { env, code } => (code.clone(), *env, ObjId::NONE),
                Kind::Method(m) => (m.code.clone(), m.env, m.fields),
                Kind::Native(def) => {
                    let f = def.f;
                    return self.native_call(o, at, argc, new_target, f).map(Some);
                }
                Kind::Closure(c) => {
                    let f = c.f;
                    return self.native_call(o, at, argc, new_target, f).map(Some);
                }
                Kind::Host(f) => {
                    let f = f.clone();
                    return self
                        .native_call(o, at, argc, new_target, |vm, c| (f.f)(vm, c))
                        .map(Some);
                }
                Kind::Bound(b) => {
                    let count = b.args.len();
                    let (target, this) = (b.target, b.this);
                    let args = b.args.clone();
                    if argc + count > MOST_ARGS {
                        return self.range_error("a call has too many arguments");
                    }
                    self.reserve(at + 2 + argc + count);
                    self.stack
                        .copy_within(at + 2..at + 2 + argc, at + 2 + count);
                    self.stack[at + 2..at + 2 + count].copy_from_slice(&args);
                    self.stack[at] = Value::Obj(target);
                    self.stack[at + 1] = this;
                    argc += count;
                    self.top = self.top.max(at + 2 + argc);
                    if new_target == o {
                        new_target = target;
                    }
                    continue;
                }
                Kind::Proxy(_) => {
                    let args = self.stack[at + 2..at + 2 + argc].to_vec();
                    let this = self.stack[at + 1];
                    let r = if is_new {
                        self.proxy_construct(o, args, new_target)
                    } else {
                        self.proxy_call(o, this, args)
                    };
                    return r.map(Some);
                }
                _ => return self.not_callable(is_new),
            };
            if is_new {
                if code.kind == crate::ast::FuncKind::Derived {
                    self.stack[at + 1] = Value::Empty;
                } else {
                    let proto = self.proto_from(new_target, P::Object)?;
                    let this = Value::Obj(self.alloc_with(proto, Kind::Ordinary));
                    self.stack[at + 1] = this;
                    if fields != ObjId::NONE {
                        self.call(Value::Obj(fields), this, &[])?;
                    }
                }
            } else if code.is_class() {
                let realm = self.heap.o(o).realm;
                return self.in_realm(realm, |vm| {
                    vm.type_error("a class can only be called with new")
                });
            }
            self.push_frame(o, code, env, at, argc, ret, new_target)?;
            return Ok(None);
        }
    }
    #[inline]
    fn native_call(
        &mut self,
        func: ObjId,
        at: usize,
        argc: usize,
        new_target: ObjId,
        f: impl FnOnce(&mut Vm, &Call) -> Res,
    ) -> Res {
        let (top, realm) = (self.top, self.realm);
        self.realm = self.heap.o(func).realm;
        self.top = top.max(at + 2 + argc);
        let call = Call {
            this: self.stack[at + 1],
            base: at + 2,
            argc,
            new_target: Value::from_obj((new_target != ObjId::NONE).then_some(new_target)),
            func,
        };
        let r = f(self, &call);
        self.top = top;
        self.realm = realm;
        r
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_frame(
        &mut self,
        func: ObjId,
        code: Rc<Code>,
        env: EnvId,
        at: usize,
        argc: usize,
        ret: usize,
        new_target: ObjId,
    ) -> Res<()> {
        if self.frames.len() >= self.limits.frames {
            return self.range_error("too many calls inside calls");
        }
        let base = at + 2;
        let top = base + usize::from(code.regs);
        self.reserve(top.max(base + argc));
        let args = if code.keeps_args {
            self.stack[base..base + argc].to_vec()
        } else {
            vec![]
        };
        for i in argc..usize::from(code.params) {
            self.stack[base + i] = Value::Undefined;
        }
        if let Some(frame) = self.frames.last_mut() {
            frame.pc = self.pc;
        }
        self.realm = if func == ObjId::NONE {
            self.realm
        } else {
            self.heap.o(func).realm
        };
        self.top = top;
        self.pc = 0;
        self.frames.push(Frame {
            code,
            func,
            env,
            base,
            pc: 0,
            ret,
            new_target,
            realm: self.realm,
            gen: ObjId::NONE,
            args,
            entry: false,
        });
        Ok(())
    }
    /// Run a script or an eval, which has no function object of its own.
    pub(crate) fn run_code(&mut self, code: Rc<Code>, env: EnvId, this: Value, func: ObjId) -> Res {
        self.run_code_from(code, env, this, func, 0)
    }
    /// The same, from an instruction on.
    pub(crate) fn run_code_from(
        &mut self,
        code: Rc<Code>,
        env: EnvId,
        this: Value,
        func: ObjId,
        first: usize,
    ) -> Res {
        let (top, pc, realm) = (self.top, self.pc, self.realm);
        self.check_stack()?;
        self.depth += 1;
        self.reserve(top + 2);
        self.stack[top] = Value::from_obj((func != ObjId::NONE).then_some(func));
        self.stack[top + 1] = this;
        let r = self.push_frame(func, code, env, top, 0, NOWHERE, ObjId::NONE);
        let r = r.and_then(|()| {
            if let Some(frame) = self.frames.last_mut() {
                frame.entry = true;
                frame.realm = realm;
            }
            self.realm = realm;
            self.pc = first;
            self.run()
        });
        self.depth -= 1;
        (self.top, self.pc, self.realm) = (top, pc, realm);
        let r = self.for_host(r);
        let (Ok(v) | Err(v)) = r;
        self.heap.temps.push(v);
        r
    }
    #[cold]
    fn not_callable<T>(&mut self, is_new: bool) -> Res<T> {
        let mut name = String::new();
        if let Some(frame) = self.frames.last() {
            let text = &frame.code.source.text;
            let start = frame.code.pos(self.pc.saturating_sub(1)) as usize;
            for i in start..text.len().min(start + 60) {
                let u = u32::from(text.at(i));
                if !crate::lexer::is_name_part(u) {
                    break;
                }
                name.extend(char::from_u32(u));
            }
        }
        let what = if name.is_empty() { "this" } else { &name };
        let kind = if is_new { "constructor" } else { "function" };
        let text = format!("{what} is not a {kind}");
        self.type_error(text)
    }
    /// The prototype for an object that `new` makes for this constructor.
    pub(crate) fn proto_from(&mut self, new_target: ObjId, p: P) -> Res<ObjId> {
        if let Value::Obj(o) = self.get(new_target, Key::Str(names::prototype))? {
            return Ok(o);
        }
        let realm = self.function_realm(new_target)?;
        Ok(self.realms[realm as usize].protos[p as usize])
    }
    /// The same for a library constructor, which can be called without `new`.
    pub(crate) fn proto_for(&mut self, c: &Call, p: P) -> Res<ObjId> {
        match c.new_target {
            Value::Obj(o) if o != c.func => self.proto_from(o, p),
            _ => Ok(self.proto(p)),
        }
    }
    pub(crate) fn function_realm(&mut self, f: ObjId) -> Res<u16> {
        let mut f = f;
        loop {
            let object = self.heap.o(f);
            f = match &object.kind {
                Kind::Bound(b) => b.target,
                Kind::Proxy(p) => match p.target {
                    Value::Obj(o) => o,
                    _ => return self.type_error("the proxy was revoked"),
                },
                _ => return Ok(object.realm),
            };
        }
    }

    // Errors and results.

    /// Find the handler of an error, and leave the frames that have none. A value comes back
    /// when an async function gave the Rust code that began it a promise instead.
    pub(crate) fn unwind(&mut self, e: Value) -> Res<Option<Value>> {
        loop {
            let Some(frame) = self.frames.last_mut() else {
                return Err(e);
            };
            let at = self.pc.saturating_sub(1) as u32;
            let fits = |h: &&Handler| h.from <= at && at < h.to;
            if let (Some(h), false) = (frame.code.handlers.iter().find(fits), e.is_empty()) {
                let reg = frame.base + usize::from(h.reg);
                self.pc = h.target as usize;
                self.top = frame.base + usize::from(frame.code.regs);
                self.stack[reg] = e;
                if let Value::Env(env) = self.stack[reg + 1] {
                    frame.env = env;
                }
                return Ok(None);
            }
            let gen = frame.gen;
            if gen != ObjId::NONE {
                if let Some(v) = self.async_failed(gen, e) {
                    return Ok(self.leave(v));
                }
            }
            if self.leave_frame() {
                return Err(e);
            }
        }
    }
    /// Drop the topmost frame. The result says whether Rust waits for it.
    fn leave_frame(&mut self) -> bool {
        let Some(frame) = self.frames.pop() else {
            return true;
        };
        if let Some(caller) = self.frames.last() {
            self.pc = caller.pc;
            self.realm = caller.realm;
            self.top = caller.base + usize::from(caller.code.regs);
        }
        frame.entry
    }
    /// Give a value to who called the topmost frame. It comes back if that is Rust.
    pub(crate) fn leave(&mut self, v: Value) -> Option<Value> {
        let ret = self.frames.last().map_or(NOWHERE, |f| f.ret);
        if self.leave_frame() {
            return Some(v);
        }
        self.stack[ret] = v;
        None
    }
    #[cold]
    pub(crate) fn no_value_yet<T>(&mut self, name: StrId) -> Res<T> {
        let text = match name {
            names::special_this => "this is used before super() was called".to_owned(),
            names::empty => "a variable is used before its declaration".to_owned(),
            _ => format!("{} is used before its declaration", self.heap.peek(name)),
        };
        self.throw(ErrorKind::Reference, text)
    }
    fn env_name(&self, env: EnvId, slot: u32) -> StrId {
        let names = &self.heap.envs[env.at()].names;
        let name = names.as_ref().and_then(|n| n.vars.get(slot as usize));
        name.map_or(names::empty, |n| n.0)
    }

    // The loop.

    pub(crate) fn run(&mut self) -> Res {
        // Rust code below this may hold values that only `temps` knows.
        let temps = self.heap.temps.len();
        'frame: loop {
            let Some(frame) = self.frames.last() else {
                return Ok(Value::Undefined);
            };
            let code = frame.code.clone();
            let base = frame.base;
            let mut env = frame.env;
            let ops = &code.ops[..];
            let mut pc = self.pc;
            macro_rules! r {
                ($r:expr) => {
                    self.stack[base + usize::from($r)]
                };
            }
            macro_rules! tri {
                ($e:expr) => {
                    match $e {
                        Ok(v) => v,
                        Err(e) => {
                            self.pc = pc;
                            match self.unwind(e) {
                                Ok(None) => continue 'frame,
                                Ok(Some(v)) => return Ok(v),
                                Err(e) => return Err(e),
                            }
                        }
                    }
                };
            }
            // A place where the collector can run, and the clock is looked at.
            macro_rules! poll {
                () => {
                    self.heap.temps.truncate(temps);
                    self.ticks -= 1;
                    if self.heap.due || self.ticks == 0 {
                        self.pc = pc;
                        tri!(self.pause());
                    }
                };
            }
            macro_rules! jump {
                ($to:expr) => {{
                    let to = $to as usize;
                    // An error belongs to the jump, and the handlers around that.
                    if to < pc {
                        poll!();
                    }
                    pc = to;
                }};
            }
            macro_rules! numbers {
                ($d:expr, $a:expr, $b:expr, $slow:expr) => {{
                    self.pc = pc;
                    let v = tri!(self.arithmetic($slow, r!($a), r!($b)));
                    r!($d) = v;
                }};
            }
            macro_rules! less {
                ($a:expr, $b:expr, $test:expr) => {{
                    self.pc = pc;
                    tri!(self.compare(r!($a), r!($b))).is_some_and($test)
                }};
            }
            macro_rules! enter {
                ($d:expr, $f:expr, $argc:expr, $new:expr) => {{
                    self.pc = pc;
                    poll!();
                    let at = base + usize::from($f);
                    let ret = base + usize::from($d);
                    match tri!(self.enter(at, $argc, ret, $new)) {
                        Some(v) => {
                            self.top = base + usize::from(code.regs);
                            self.stack[ret] = v;
                        }
                        None => continue 'frame,
                    }
                }};
            }
            macro_rules! give {
                ($v:expr) => {{
                    self.pc = pc;
                    let v = $v;
                    match self.leave(v) {
                        Some(v) => return Ok(v),
                        None => continue 'frame,
                    }
                }};
            }
            macro_rules! set_env {
                ($e:expr) => {{
                    env = $e;
                    if let Some(frame) = self.frames.last_mut() {
                        frame.env = env;
                    }
                }};
            }
            loop {
                // First the common instructions in their common cases, with the registers at
                // hand. What is left for the loop below begins again there.
                let regs = &mut self.stack[base..base + usize::from(code.regs)];
                let heap = &mut self.heap;
                macro_rules! q {
                    ($r:expr) => {
                        regs[usize::from($r)]
                    };
                }
                macro_rules! go {
                    ($to:expr) => {{
                        let to = $to as usize;
                        if to <= pc {
                            if heap.due || self.ticks <= 1 {
                                break;
                            }
                            self.ticks -= 1;
                            heap.temps.truncate(temps);
                        }
                        pc = to;
                        continue;
                    }};
                }
                macro_rules! math {
                    ($d:expr, $a:expr, $b:expr, |$x:ident, $y:ident| $v:expr) => {
                        match (q!($a), q!($b)) {
                            (Value::Num($x), Value::Num($y)) => q!($d) = Value::Num($v),
                            _ => break,
                        }
                    };
                }
                macro_rules! bits {
                    ($d:expr, $a:expr, $b:expr, |$x:ident, $y:ident| $v:expr) => {
                        math!($d, $a, $b, |x, y| {
                            let ($x, $y) = (to_int32(x), to_int32(y));
                            f64::from($v)
                        })
                    };
                }
                macro_rules! test {
                    ($d:expr, $a:expr, $b:expr, |$x:ident, $y:ident| $v:expr) => {
                        match (q!($a), q!($b)) {
                            (Value::Num($x), Value::Num($y)) => q!($d) = Value::Bool($v),
                            _ => break,
                        }
                    };
                }
                macro_rules! branch {
                    ($a:expr, $b:expr, $to:expr, |$x:ident, $y:ident| $v:expr) => {
                        match (q!($a), q!($b)) {
                            (Value::Num($x), Value::Num($y)) => {
                                if $v {
                                    go!($to);
                                }
                            }
                            _ => break,
                        }
                    };
                }
                // The same when the test fails, as each does with NaN.
                macro_rules! skip {
                    ($a:expr, $b:expr, $to:expr, |$x:ident, $y:ident| $v:expr) => {
                        match (q!($a), q!($b)) {
                            (Value::Num($x), Value::Num($y)) => {
                                if $v {
                                } else {
                                    go!($to);
                                }
                            }
                            _ => break,
                        }
                    };
                }
                loop {
                    match ops[pc] {
                        Op::Const(d, k) => q!(d) = code.consts[k as usize],
                        Op::Int(d, n) => q!(d) = Value::Num(f64::from(n)),
                        Op::Undef(d) => q!(d) = Value::Undefined,
                        Op::Null(d) => q!(d) = Value::Null,
                        Op::Bool(d, b) => q!(d) = Value::Bool(b),
                        Op::Empty(d) => q!(d) = Value::Empty,
                        Op::Move(d, s) => q!(d) = q!(s),
                        Op::GetEnv(d, depth, slot) => {
                            let e = heap.env_at(env, depth);
                            q!(d) = heap.envs[e.at()].vars[slot as usize];
                        }
                        Op::GetEnvLive(d, depth, slot) => {
                            let e = heap.env_at(env, depth);
                            match heap.envs[e.at()].vars[slot as usize] {
                                Value::Empty => break,
                                v => q!(d) = v,
                            }
                        }
                        Op::SetEnv(r, depth, slot) => {
                            let e = heap.env_at(env, depth);
                            heap.envs[e.at()].vars[slot as usize] = q!(r);
                        }
                        Op::SetEnvLive(r, depth, slot) => {
                            let e = heap.env_at(env, depth);
                            match &mut heap.envs[e.at()].vars[slot as usize] {
                                Value::Empty => break,
                                place => *place = q!(r),
                            }
                        }
                        Op::Dropped(r) => {
                            if q!(r).is_object() {
                                break;
                            }
                        }
                        Op::Live(r, _) => {
                            if q!(r).is_empty() {
                                break;
                            }
                        }
                        Op::GetGlobal(d, k) => {
                            let seen = code.ics[k as usize].seen.get();
                            let realm = &self.realms[usize::from(self.realm)];
                            let object = &heap.objs[realm.global.at()];
                            if seen.shape == object.shape
                                && seen.slot & GETTER == 0
                                && (seen.holder == u32::MAX || seen.epoch == heap.epoch)
                            {
                                let holder = match seen.holder {
                                    u32::MAX => object,
                                    at => &heap.objs[at as usize],
                                };
                                q!(d) = holder.slots[seen.slot as usize];
                            } else if seen.holder == LEXICAL
                                && !realm.values[seen.slot as usize].is_empty()
                            {
                                q!(d) = realm.values[seen.slot as usize];
                            } else {
                                break;
                            }
                        }
                        Op::SetGlobal(r, k) => {
                            let seen = code.ics[k as usize].seen.get();
                            let global = self.realms[usize::from(self.realm)].global;
                            let object = &mut heap.objs[global.at()];
                            if seen.shape != object.shape {
                                break;
                            }
                            object.slots[seen.slot as usize] = q!(r);
                        }

                        Op::Add(d, a, b) => math!(d, a, b, |x, y| x + y),
                        Op::Sub(d, a, b) => math!(d, a, b, |x, y| x - y),
                        Op::Mul(d, a, b) => math!(d, a, b, |x, y| x * y),
                        Op::Div(d, a, b) => math!(d, a, b, |x, y| x / y),
                        Op::Mod(d, a, b) => math!(d, a, b, |x, y| remainder(x, y)),
                        Op::And(d, a, b) => bits!(d, a, b, |x, y| x & y),
                        Op::Or(d, a, b) => bits!(d, a, b, |x, y| x | y),
                        Op::Xor(d, a, b) => bits!(d, a, b, |x, y| x ^ y),
                        Op::Shl(d, a, b) => bits!(d, a, b, |x, y| x.wrapping_shl(y as u32)),
                        Op::Shr(d, a, b) => bits!(d, a, b, |x, y| x.wrapping_shr(y as u32)),
                        Op::UShr(d, a, b) => {
                            bits!(d, a, b, |x, y| (x as u32).wrapping_shr(y as u32))
                        }
                        Op::AddInt(d, a, n) => match q!(a) {
                            Value::Num(x) => q!(d) = Value::Num(x + f64::from(n)),
                            _ => break,
                        },
                        Op::SubInt(d, a, n) => match q!(a) {
                            Value::Num(x) => q!(d) = Value::Num(x - f64::from(n)),
                            _ => break,
                        },
                        Op::Neg(d, a) => match q!(a) {
                            Value::Num(x) => q!(d) = Value::Num(-x),
                            _ => break,
                        },
                        Op::ToNumber(d, a) | Op::ToNumeric(d, a) => match q!(a) {
                            v @ Value::Num(_) => q!(d) = v,
                            _ => break,
                        },
                        Op::Inc(d, a) => match q!(a) {
                            Value::Num(x) => q!(d) = Value::Num(x + 1.0),
                            _ => break,
                        },
                        Op::Dec(d, a) => match q!(a) {
                            Value::Num(x) => q!(d) = Value::Num(x - 1.0),
                            _ => break,
                        },
                        Op::Lt(d, a, b) => test!(d, a, b, |x, y| x < y),
                        Op::Le(d, a, b) => test!(d, a, b, |x, y| x <= y),
                        Op::Gt(d, a, b) => test!(d, a, b, |x, y| x > y),
                        Op::Ge(d, a, b) => test!(d, a, b, |x, y| x >= y),
                        Op::StrictEq(d, a, b) => test!(d, a, b, |x, y| x == y),
                        Op::StrictNe(d, a, b) => test!(d, a, b, |x, y| x != y),
                        Op::Not(d, a) => match q!(a) {
                            Value::Bool(b) => q!(d) = Value::Bool(!b),
                            _ => break,
                        },

                        Op::Jmp(to) => go!(to),
                        Op::JTrue(r, to) => match q!(r) {
                            Value::Bool(true) => go!(to),
                            Value::Bool(false) | Value::Undefined | Value::Null => {}
                            _ => break,
                        },
                        Op::JFalse(r, to) => match q!(r) {
                            Value::Bool(true) => {}
                            Value::Bool(false) | Value::Undefined | Value::Null => go!(to),
                            _ => break,
                        },
                        Op::JNullish(r, to) => {
                            if q!(r).is_nullish() {
                                go!(to);
                            }
                        }
                        Op::JNotNullish(r, to) => {
                            if !q!(r).is_nullish() {
                                go!(to);
                            }
                        }
                        Op::JUndef(r, to) => {
                            if q!(r).is_undefined() {
                                go!(to);
                            }
                        }
                        Op::JNotUndef(r, to) => {
                            if !q!(r).is_undefined() {
                                go!(to);
                            }
                        }
                        Op::JLt(a, b, to) => branch!(a, b, to, |x, y| x < y),
                        Op::JLe(a, b, to) => branch!(a, b, to, |x, y| x <= y),
                        Op::JGt(a, b, to) => branch!(a, b, to, |x, y| x > y),
                        Op::JGe(a, b, to) => branch!(a, b, to, |x, y| x >= y),

                        Op::JNotLt(a, b, to) => skip!(a, b, to, |x, y| x < y),
                        Op::JNotLe(a, b, to) => skip!(a, b, to, |x, y| x <= y),
                        Op::JNotGt(a, b, to) => skip!(a, b, to, |x, y| x > y),
                        Op::JNotGe(a, b, to) => skip!(a, b, to, |x, y| x >= y),
                        Op::JStrictEq(a, b, to) => branch!(a, b, to, |x, y| x == y),
                        Op::JStrictNe(a, b, to) => branch!(a, b, to, |x, y| x != y),
                        Op::JIs(r, n, to) => {
                            if matches!(q!(r), Value::Num(x) if x == f64::from(n)) {
                                go!(to);
                            }
                        }

                        Op::DefField(o, v, k) => {
                            let seen = code.ics[k as usize].seen.get();
                            let Value::Obj(id) = q!(o) else { break };
                            let object = &mut heap.objs[id.at()];
                            if object.shape != seen.shape
                                || !matches!(object.kind, Kind::Ordinary)
                                || object.flags & (FROZEN_SHUT | IS_PROTO) != 0
                            {
                                break;
                            }
                            object.shape = ShapeId(seen.holder);
                            object.slots.push(q!(v));
                            heap.charge(16);
                        }
                        Op::GetProp(d, o, k) => {
                            let Value::Obj(id) = q!(o) else { break };
                            let object = &heap.objs[id.at()];
                            let seen = code.ics[k as usize].seen.get();
                            if object.shape != seen.shape || seen.slot & GETTER != 0 {
                                break;
                            }
                            if seen.holder == u32::MAX {
                                q!(d) = object.slots[seen.slot as usize];
                            } else if seen.epoch == heap.epoch {
                                q!(d) = heap.objs[seen.holder as usize].slots[seen.slot as usize];
                            } else {
                                break;
                            }
                        }
                        Op::SetProp(o, v, k) => {
                            let Value::Obj(id) = q!(o) else { break };
                            let object = &mut heap.objs[id.at()];
                            let seen = code.ics[k as usize].seen.get();
                            if object.shape != seen.shape {
                                break;
                            }
                            if seen.holder == u32::MAX {
                                object.slots[seen.slot as usize] = q!(v);
                            } else if seen.epoch == heap.epoch
                                && object.flags & (FROZEN_SHUT | IS_PROTO | LAZY) == 0
                            {
                                object.shape = ShapeId(seen.holder);
                                object.slots.push(q!(v));
                                heap.charge(16);
                            } else {
                                break;
                            }
                        }
                        Op::GetElem(d, o, k) => {
                            let (Value::Obj(id), Value::Num(n)) = (q!(o), q!(k)) else {
                                break;
                            };
                            let i = n as usize;
                            match heap.objs[id.at()].elems.get(i) {
                                Some(v) if !v.is_empty() && i as f64 == n => q!(d) = *v,
                                _ => match heap.typed_number(id, n) {
                                    Some(x) => q!(d) = Value::Num(x),
                                    None => break,
                                },
                            }
                        }
                        Op::SetElem(o, k, v) => {
                            let (Value::Obj(id), Value::Num(n)) = (q!(o), q!(k)) else {
                                break;
                            };
                            let i = n as usize;
                            let object = &mut heap.objs[id.at()];
                            match object.elems.get_mut(i) {
                                Some(place)
                                    if !place.is_empty()
                                        && i as f64 == n
                                        && object.flags & ELEMS_FROZEN == 0 =>
                                {
                                    *place = q!(v)
                                }
                                _ => match q!(v) {
                                    Value::Num(x) if heap.set_typed_number(id, n, x) => {}
                                    _ => break,
                                },
                            }
                        }
                        _ => break,
                    }
                    pc += 1;
                }
                let op = ops[pc];
                pc += 1;
                match op {
                    // The loop above does all of these.
                    Op::Const(..)
                    | Op::Int(..)
                    | Op::Undef(_)
                    | Op::Null(_)
                    | Op::Bool(..)
                    | Op::Empty(_)
                    | Op::Move(..)
                    | Op::GetEnv(..)
                    | Op::SetEnv(..) => {}

                    Op::PushEnv(k) => {
                        let info = &code.envs[k as usize];
                        let e = self.heap.env(env, info.count as usize, info.names.clone());
                        set_env!(e);
                    }
                    Op::PushWith(r) => {
                        self.pc = pc;
                        let o = tri!(self.to_object(r!(r)));
                        let e = self.heap.env(env, 0, None);
                        self.heap.envs[e.at()].object = o;
                        set_env!(e);
                    }
                    Op::PopEnv => set_env!(self.heap.envs[env.at()].parent),
                    Op::CopyEnv => {
                        let old = &self.heap.envs[env.at()];
                        let (parent, names) = (old.parent, old.names.clone());
                        let e = self.heap.env(parent, old.vars.len(), names);
                        for i in 0..self.heap.envs[e.at()].vars.len() {
                            self.heap.envs[e.at()].vars[i] = self.heap.envs[env.at()].vars[i];
                        }
                        set_env!(e);
                    }
                    Op::SaveEnv(r) => r!(r) = Value::Env(env),
                    Op::GetEnvLive(d, depth, slot) => {
                        let e = self.heap.env_at(env, depth);
                        let v = self.heap.envs[e.at()].vars[slot as usize];
                        if v.is_empty() {
                            self.pc = pc;
                            let name = self.env_name(e, slot);
                            tri!(self.no_value_yet::<()>(name));
                        }
                        r!(d) = v;
                    }
                    Op::SetEnvLive(r, depth, slot) => {
                        let e = self.heap.env_at(env, depth);
                        if self.heap.envs[e.at()].vars[slot as usize].is_empty() {
                            self.pc = pc;
                            let name = self.env_name(e, slot);
                            tri!(self.no_value_yet::<()>(name));
                        }
                        self.heap.envs[e.at()].vars[slot as usize] = r!(r);
                    }
                    Op::GetImport(d, depth, slot) => {
                        self.pc = pc;
                        let e = self.heap.env_at(env, depth);
                        let place = self.heap.envs[e.at()].vars[slot as usize];
                        let name = self.env_name(e, slot);
                        r!(d) = tri!(self.read_ref(place, name));
                    }
                    Op::Live(r, k) => {
                        if r!(r).is_empty() {
                            self.pc = pc;
                            tri!(self.no_value_yet::<()>(code.names[k as usize]));
                        }
                    }
                    Op::ThrowConst(k) => {
                        self.pc = pc;
                        let name = self.heap.peek(code.names[k as usize]);
                        tri!(self.type_error::<()>(format_args!("{name} is constant")));
                    }

                    Op::GetGlobal(d, k) => {
                        self.pc = pc;
                        let v = tri!(self.get_global(&code.ics[k as usize]));
                        r!(d) = v;
                    }
                    Op::TypeofGlobal(d, k) => {
                        self.pc = pc;
                        let v = tri!(self.typeof_global(code.ics[k as usize].key));
                        r!(d) = v;
                    }
                    Op::SetGlobal(r, k) => {
                        self.pc = pc;
                        tri!(self.set_global(&code.ics[k as usize], r!(r), code.strict_at(pc)));
                    }
                    Op::InitGlobal(r, k) => {
                        let v = r!(r);
                        self.init_global(code.names[k as usize], v);
                    }
                    Op::GetName(d, k) => {
                        self.pc = pc;
                        let (v, _) =
                            tri!(self.get_dynamic(env, code.names[k as usize], code.strict_at(pc)));
                        r!(d) = v;
                    }
                    Op::TypeofName(d, k) => {
                        self.pc = pc;
                        let v = tri!(self.typeof_dynamic(
                            env,
                            code.names[k as usize],
                            code.strict_at(pc)
                        ));
                        r!(d) = v;
                    }
                    Op::CallName(f, k) => {
                        self.pc = pc;
                        let (v, this) =
                            tri!(self.get_dynamic(env, code.names[k as usize], code.strict_at(pc)));
                        r!(f) = v;
                        r!(f + 1) = this;
                    }
                    Op::ResolveName(d, k) => {
                        self.pc = pc;
                        let v = tri!(self.resolve_dynamic(
                            env,
                            code.names[k as usize],
                            code.strict_at(pc)
                        ));
                        r!(d) = v;
                    }
                    Op::GetResolved(d, at, k) => {
                        self.pc = pc;
                        let name = code.names[k as usize];
                        let v = tri!(self.get_resolved(r!(at), name, code.strict_at(pc)));
                        r!(d) = v;
                    }
                    Op::SetResolved(r, at, k) => {
                        self.pc = pc;
                        let name = code.names[k as usize];
                        tri!(self.set_resolved(r!(at), name, r!(r), code.strict_at(pc)));
                    }
                    Op::DeleteName(d, k) => {
                        self.pc = pc;
                        let v = tri!(self.delete_dynamic(env, code.names[k as usize]));
                        r!(d) = Value::Bool(v);
                    }
                    Op::SetVar(r, k) => {
                        self.pc = pc;
                        tri!(self.set_var(env, code.names[k as usize], r!(r)));
                    }

                    Op::Add(d, a, b) => {
                        self.pc = pc;
                        let v = tri!(self.add(r!(a), r!(b)));
                        r!(d) = v;
                    }
                    Op::Sub(d, a, b) => numbers!(d, a, b, Arith::Sub),
                    Op::Mul(d, a, b) => numbers!(d, a, b, Arith::Mul),
                    Op::Div(d, a, b) => numbers!(d, a, b, Arith::Div),
                    Op::Mod(d, a, b) => numbers!(d, a, b, Arith::Mod),
                    Op::Exp(d, a, b) => numbers!(d, a, b, Arith::Exp),
                    Op::And(d, a, b) => numbers!(d, a, b, Arith::And),
                    Op::Or(d, a, b) => numbers!(d, a, b, Arith::Or),
                    Op::Xor(d, a, b) => numbers!(d, a, b, Arith::Xor),
                    Op::Shl(d, a, b) => numbers!(d, a, b, Arith::Shl),
                    Op::Shr(d, a, b) => numbers!(d, a, b, Arith::Shr),
                    Op::UShr(d, a, b) => numbers!(d, a, b, Arith::UShr),
                    Op::Lt(d, a, b) => {
                        let v = less!(a, b, |o| o.is_lt());
                        r!(d) = Value::Bool(v);
                    }
                    Op::Le(d, a, b) => {
                        let v = less!(a, b, |o| o.is_le());
                        r!(d) = Value::Bool(v);
                    }
                    Op::Gt(d, a, b) => {
                        let v = less!(a, b, |o| o.is_gt());
                        r!(d) = Value::Bool(v);
                    }
                    Op::Ge(d, a, b) => {
                        let v = less!(a, b, |o| o.is_ge());
                        r!(d) = Value::Bool(v);
                    }
                    Op::Eq(d, a, b) => {
                        self.pc = pc;
                        let v = tri!(self.loose_equal(r!(a), r!(b)));
                        r!(d) = Value::Bool(v);
                    }
                    Op::Ne(d, a, b) => {
                        self.pc = pc;
                        let v = tri!(self.loose_equal(r!(a), r!(b)));
                        r!(d) = Value::Bool(!v);
                    }
                    Op::StrictEq(d, a, b) => {
                        r!(d) = Value::Bool(self.strict_equal(r!(a), r!(b)));
                    }
                    Op::StrictNe(d, a, b) => {
                        r!(d) = Value::Bool(!self.strict_equal(r!(a), r!(b)));
                    }
                    Op::In(d, k, o) => {
                        self.pc = pc;
                        let Value::Obj(o) = r!(o) else {
                            tri!(self.type_error::<()>("the right side of in is no object"));
                            continue;
                        };
                        let k = tri!(self.to_key(r!(k)));
                        let v = tri!(self.has(o, k));
                        r!(d) = Value::Bool(v);
                    }
                    Op::InstanceOf(d, a, b) => {
                        self.pc = pc;
                        let v = tri!(self.instance_of(r!(a), r!(b)));
                        r!(d) = Value::Bool(v);
                    }
                    Op::PrivateIn(d, k, o) => {
                        self.pc = pc;
                        let Value::Obj(o) = r!(o) else {
                            tri!(self.type_error::<()>("the right side of in is no object"));
                            continue;
                        };
                        let v = self.find_private(o, r!(k)).is_some();
                        r!(d) = Value::Bool(v);
                    }
                    Op::ToNumber(d, a) => {
                        self.pc = pc;
                        let n = tri!(self.to_number(r!(a)));
                        r!(d) = Value::Num(n);
                    }
                    Op::Not(d, a) => r!(d) = Value::Bool(!self.truthy(r!(a))),
                    Op::AddInt(d, a, n) => {
                        self.pc = pc;
                        let v = tri!(self.add(r!(a), Value::from(n)));
                        r!(d) = v;
                    }
                    Op::SubInt(d, a, n) => {
                        self.pc = pc;
                        let v = tri!(self.arithmetic(Arith::Sub, r!(a), Value::from(n)));
                        r!(d) = v;
                    }
                    Op::Neg(d, a) => {
                        self.pc = pc;
                        let v = tri!(self.negate(r!(a)));
                        r!(d) = v;
                    }
                    Op::ToNumeric(d, a) => {
                        self.pc = pc;
                        let v = tri!(self.step(r!(a), 0));
                        r!(d) = v;
                    }
                    Op::Inc(d, a) => {
                        self.pc = pc;
                        let v = tri!(self.step(r!(a), 1));
                        r!(d) = v;
                    }
                    Op::Dec(d, a) => {
                        self.pc = pc;
                        let v = tri!(self.step(r!(a), -1));
                        r!(d) = v;
                    }
                    Op::BitNot(d, a) => {
                        self.pc = pc;
                        let v = tri!(self.bit_not(r!(a)));
                        r!(d) = v;
                    }
                    Op::TypeOf(d, a) => r!(d) = Value::Str(self.type_of(r!(a))),
                    Op::ToStr(d, a) => {
                        self.pc = pc;
                        let s = tri!(self.to_string(r!(a)));
                        r!(d) = Value::Str(s);
                    }
                    Op::ToKey(d, a) => {
                        let v = r!(a);
                        let is_key = match v {
                            Value::Str(_) | Value::Sym(_) => true,
                            Value::Num(n) => as_index(n).is_some(),
                            _ => false,
                        };
                        if is_key {
                            r!(d) = v;
                        } else {
                            self.pc = pc;
                            let k = tri!(self.to_key(v));
                            let v = self.key_value(k);
                            r!(d) = v;
                        }
                    }
                    Op::Concat(d, first, count) => {
                        self.pc = pc;
                        let first = base + usize::from(first);
                        let v = tri!(self.join_parts(first, usize::from(count)));
                        r!(d) = v;
                    }

                    Op::Jmp(to) => jump!(to),
                    Op::JTrue(r, to) => {
                        if self.truthy(r!(r)) {
                            jump!(to);
                        }
                    }
                    Op::JFalse(r, to) => {
                        if !self.truthy(r!(r)) {
                            jump!(to);
                        }
                    }
                    Op::JNullish(r, to) => {
                        if r!(r).is_nullish() {
                            jump!(to);
                        }
                    }
                    Op::JNotNullish(r, to) => {
                        if !r!(r).is_nullish() {
                            jump!(to);
                        }
                    }
                    Op::JUndef(r, to) => {
                        if r!(r).is_undefined() {
                            jump!(to);
                        }
                    }
                    Op::JNotUndef(r, to) => {
                        if !r!(r).is_undefined() {
                            jump!(to);
                        }
                    }
                    Op::JLt(a, b, to) => {
                        if less!(a, b, |o| o.is_lt()) {
                            jump!(to);
                        }
                    }
                    Op::JLe(a, b, to) => {
                        if less!(a, b, |o| o.is_le()) {
                            jump!(to);
                        }
                    }
                    Op::JGt(a, b, to) => {
                        if less!(a, b, |o| o.is_gt()) {
                            jump!(to);
                        }
                    }
                    Op::JGe(a, b, to) => {
                        if less!(a, b, |o| o.is_ge()) {
                            jump!(to);
                        }
                    }
                    Op::JNotLt(a, b, to) => {
                        if !less!(a, b, |o| o.is_lt()) {
                            jump!(to);
                        }
                    }
                    Op::JNotLe(a, b, to) => {
                        if !less!(a, b, |o| o.is_le()) {
                            jump!(to);
                        }
                    }
                    Op::JNotGt(a, b, to) => {
                        if !less!(a, b, |o| o.is_gt()) {
                            jump!(to);
                        }
                    }
                    Op::JNotGe(a, b, to) => {
                        if !less!(a, b, |o| o.is_ge()) {
                            jump!(to);
                        }
                    }
                    Op::JStrictEq(a, b, to) => {
                        if self.strict_equal(r!(a), r!(b)) {
                            jump!(to);
                        }
                    }
                    Op::JStrictNe(a, b, to) => {
                        if !self.strict_equal(r!(a), r!(b)) {
                            jump!(to);
                        }
                    }
                    Op::JIs(r, n, to) => {
                        if matches!(r!(r), Value::Num(x) if x == f64::from(n)) {
                            jump!(to);
                        }
                    }

                    Op::NewObject(d) => {
                        let o = self.alloc(P::Object, Kind::Ordinary);
                        r!(d) = Value::Obj(o);
                    }
                    Op::NewArray(d, count) => {
                        let o = self.new_array(vec![]);
                        self.heap.m(o).elems.reserve(count.min(1 << 16) as usize);
                        r!(d) = Value::Obj(o);
                    }
                    Op::Push(a, v) => {
                        let v = r!(v);
                        self.push_elem(r!(a), v);
                    }
                    Op::PushHole(a) => self.push_elem(r!(a), Value::Empty),
                    Op::PushAll(a, v) => {
                        self.pc = pc;
                        tri!(self.push_all(r!(a), r!(v)));
                    }
                    Op::RegExp(d, k) => {
                        self.pc = pc;
                        let v = tri!(self.regexp_literal(&code.regexps[k as usize]));
                        r!(d) = v;
                    }
                    Op::Template(d, k) => {
                        let v = self.template_object(&code.templates[k as usize]);
                        r!(d) = v;
                    }
                    Op::DefField(o, v, k) => {
                        if let Value::Obj(o) = r!(o) {
                            self.pc = pc;
                            tri!(self.define_field(o, r!(v), &code.ics[k as usize]));
                        }
                    }
                    Op::DefElem(o, k, v) => {
                        self.pc = pc;
                        let k = tri!(self.to_key(r!(k)));
                        if let Value::Obj(o) = r!(o) {
                            tri!(self.create(o, k, r!(v)));
                        }
                    }
                    Op::DefMember(o, k, f, part) => {
                        self.pc = pc;
                        let k = tri!(self.to_key(r!(k)));
                        if let Value::Obj(o) = r!(o) {
                            tri!(self.define_member(o, k, r!(f), part));
                        }
                    }
                    Op::SetProtoOf(o, v) => {
                        if let Value::Obj(o) = r!(o) {
                            let proto = match r!(v) {
                                Value::Obj(p) => Some(p),
                                Value::Null => None,
                                _ => continue,
                            };
                            self.pc = pc;
                            tri!(self.set_proto(o, proto));
                        }
                    }
                    Op::CopyProps(o, from, count) => {
                        self.pc = pc;
                        let first = base + usize::from(o) + 1;
                        let mut skip = vec![];
                        for i in first..first + usize::from(count) {
                            skip.push(tri!(self.to_key(self.stack[i])));
                        }
                        if let Value::Obj(o) = r!(o) {
                            tri!(self.copy_props(o, r!(from), &skip));
                        }
                    }

                    Op::GetProp(d, o, k) => {
                        self.pc = pc;
                        let v = tri!(self.get_prop(r!(o), &code.ics[k as usize]));
                        r!(d) = v;
                    }
                    Op::SetProp(o, v, k) => {
                        self.pc = pc;
                        tri!(self.set_prop(
                            r!(o),
                            r!(v),
                            &code.ics[k as usize],
                            code.strict_at(pc)
                        ));
                    }
                    Op::GetElem(d, o, k) => {
                        self.pc = pc;
                        let v = tri!(self.get_elem(r!(o), r!(k)));
                        r!(d) = v;
                    }
                    Op::SetElem(o, k, v) => {
                        self.pc = pc;
                        tri!(self.set_elem(r!(o), r!(k), r!(v), code.strict_at(pc)));
                    }
                    Op::DelProp(d, o, k) => {
                        self.pc = pc;
                        let key = Key::Str(code.names[k as usize]);
                        let v = tri!(self.delete_of(r!(o), key, code.strict_at(pc)));
                        r!(d) = Value::Bool(v);
                    }
                    Op::DelElem(d, o, k) => {
                        self.pc = pc;
                        if r!(o).is_nullish() {
                            tri!(self.to_object(r!(o)));
                        }
                        let key = tri!(self.to_key(r!(k)));
                        let v = tri!(self.delete_of(r!(o), key, code.strict_at(pc)));
                        r!(d) = Value::Bool(v);
                    }
                    Op::SuperBase(f) => {
                        self.pc = pc;
                        let home = match r!(f).obj().map(|o| &self.heap.o(o).kind) {
                            Some(Kind::Method(m)) => m.home,
                            _ => ObjId::NONE,
                        };
                        let up = if home == ObjId::NONE {
                            None
                        } else {
                            tri!(self.get_proto(home))
                        };
                        r!(f) = Value::from_obj(up);
                    }
                    Op::SuperParent(f) => {
                        self.pc = pc;
                        let up = match r!(f) {
                            Value::Obj(f) => tri!(self.get_proto(f)),
                            _ => None,
                        };
                        r!(f) = Value::from_obj(up);
                    }
                    Op::GetSuper(d, this, f) => {
                        self.pc = pc;
                        let (up, key) = tri!(self.super_base(r!(f), r!(f + 1)));
                        let v = tri!(self.get_with(up, key, r!(this)));
                        r!(d) = v;
                    }
                    Op::SetSuper(v, this, f) => {
                        self.pc = pc;
                        let (up, key) = tri!(self.super_base(r!(f), r!(f + 1)));
                        if !tri!(self.set_with(up, key, r!(v), r!(this))) && code.strict_at(pc) {
                            tri!(self.cannot_write::<()>(key));
                        }
                    }
                    Op::GetPrivate(d, o, k) => {
                        self.pc = pc;
                        let v = tri!(self.get_private(r!(o), r!(k)));
                        r!(d) = v;
                    }
                    Op::SetPrivate(o, k, v) => {
                        self.pc = pc;
                        tri!(self.set_private(r!(o), r!(k), r!(v)));
                    }
                    Op::DefPrivate(o, k, v, part) => {
                        self.pc = pc;
                        tri!(self.define_private(r!(o), r!(k), r!(v), part));
                    }
                    Op::NewPrivate(d, k) => {
                        let s = self.heap.symbol(Some(code.names[k as usize]), true);
                        r!(d) = Value::Sym(s);
                    }

                    Op::Call(d, f, argc) => enter!(d, f, usize::from(argc), ObjId::NONE),
                    Op::TailCall(f, argc) => {
                        self.pc = pc;
                        poll!();
                        let at = base + usize::from(f);
                        if self.tail_call(at, usize::from(argc)) {
                            let new = tri!(self.replace_frame(at, usize::from(argc)));
                            if new {
                                continue 'frame;
                            }
                        }
                        match tri!(self.enter(at, usize::from(argc), at, ObjId::NONE)) {
                            Some(v) => {
                                self.top = base + usize::from(code.regs);
                                self.stack[at] = v;
                            }
                            None => continue 'frame,
                        }
                    }
                    Op::CallAll(d, f) => {
                        self.pc = pc;
                        let argc = tri!(self.spread_args(base + usize::from(f)));
                        enter!(d, f, argc, ObjId::NONE)
                    }
                    Op::New(d, f, argc) => {
                        let Value::Obj(o) = r!(f) else {
                            self.pc = pc;
                            tri!(self.not_callable::<()>(true));
                            continue;
                        };
                        enter!(d, f, usize::from(argc), o)
                    }
                    Op::NewAll(d, f) => {
                        self.pc = pc;
                        let argc = tri!(self.spread_args(base + usize::from(f)));
                        let Value::Obj(o) = r!(f) else {
                            tri!(self.not_callable::<()>(true));
                            continue;
                        };
                        enter!(d, f, argc, o)
                    }
                    Op::IsEval(d, f) => {
                        let eval = self.realms[self.realm as usize].eval;
                        r!(d) = Value::Bool(r!(f).obj() == Some(eval));
                    }
                    Op::CallEval(d, f, argc, k) => {
                        self.pc = pc;
                        let argc = if argc == 0xFFFF {
                            tri!(self.spread_args(base + usize::from(f)))
                        } else {
                            usize::from(argc)
                        };
                        let eval = self.realms[self.realm as usize].eval;
                        if r!(f).obj() == Some(eval) {
                            poll!();
                            let text = if argc == 0 {
                                Value::Undefined
                            } else {
                                r!(f + 2)
                            };
                            let info = &code.evals[k as usize];
                            let v = tri!(self.direct_eval(text, env, info));
                            self.top = base + usize::from(code.regs);
                            r!(d) = v;
                        } else {
                            enter!(d, f, argc, ObjId::NONE)
                        }
                    }
                    Op::SuperCall(d, f, argc) => {
                        self.pc = pc;
                        let argc = if argc == 0xFFFF {
                            tri!(self.spread_args(base + usize::from(f)))
                        } else {
                            usize::from(argc)
                        };
                        let new_target = r!(f + 1).obj().unwrap_or(ObjId::NONE);
                        if !self.is_constructor(r!(f)) {
                            tri!(self.type_error::<()>("the parent of the class is no constructor"));
                        }
                        enter!(d, f, argc, new_target)
                    }
                    Op::SuperForward(d) => {
                        self.pc = pc;
                        let v = tri!(self.super_forward());
                        r!(d) = v;
                    }
                    Op::Unbound(r) => {
                        if !r!(r).is_empty() {
                            self.pc = pc;
                            tri!(self.throw::<()>(ErrorKind::Reference, "super() was called twice"));
                        }
                    }
                    Op::BindThis(r) => {
                        self.pc = pc;
                        tri!(self.bind_this(env, r!(r)));
                    }
                    Op::Fields(f, this) => {
                        self.pc = pc;
                        tri!(self.run_fields(r!(f), r!(this)));
                    }
                    Op::Import(d, r) => {
                        self.pc = pc;
                        let v = tri!(self.import_call(r!(r), r!(r + 1)));
                        r!(d) = v;
                    }
                    Op::GetExport(d, m, k) => {
                        self.pc = pc;
                        let name = code.names[k as usize];
                        let v = tri!(self.export_value(r!(m), name));
                        r!(d) = v;
                    }
                    Op::ImportMeta(d) => {
                        self.pc = pc;
                        let v = self.import_meta(&code.source);
                        r!(d) = v;
                    }

                    Op::Closure(d, k) => {
                        let v = self.new_function(&code.funcs[k as usize], env);
                        r!(d) = Value::Obj(v);
                    }
                    Op::SetHome(f, home) => {
                        if let (Value::Obj(f), Value::Obj(home)) = (r!(f), r!(home)) {
                            self.set_home(f, home);
                        }
                    }
                    Op::CopyHome(f) => {
                        let func = self.frames.last().map_or(ObjId::NONE, |f| f.func);
                        let home = match self.heap.objs.get(func.at()).map(|o| &o.kind) {
                            Some(Kind::Method(m)) => m.home,
                            _ => ObjId::NONE,
                        };
                        if let Value::Obj(f) = r!(f) {
                            self.set_home(f, home);
                        }
                    }
                    Op::SetFnName(f, k, part) => {
                        self.pc = pc;
                        let k = tri!(self.to_key(r!(k)));
                        if let Value::Obj(f) = r!(f) {
                            self.set_function_name(f, k, part);
                        }
                    }
                    Op::Class(d, parent, k) => {
                        self.pc = pc;
                        let parent = if parent == R::MAX {
                            None
                        } else {
                            Some(r!(parent))
                        };
                        let code = &code.funcs[k as usize];
                        let (class, proto) = tri!(self.new_class(parent, code, env));
                        r!(d) = Value::Obj(class);
                        r!(d + 1) = Value::Obj(proto);
                    }
                    Op::SetFields(c, f) => {
                        if let (Value::Obj(c), Value::Obj(f)) = (r!(c), r!(f)) {
                            if let Kind::Method(m) = &mut self.heap.m(c).kind {
                                m.fields = f;
                            }
                        }
                    }
                    Op::This(d) => {
                        let this = self.stack[base - 1];
                        r!(d) = if code.kind == crate::ast::FuncKind::Arrow {
                            Value::Obj(self.global())
                        } else if code.strict || this.is_object() {
                            this
                        } else if this.is_nullish() {
                            Value::Obj(self.global())
                        } else {
                            self.pc = pc;
                            Value::Obj(tri!(self.to_object(this)))
                        };
                    }
                    Op::Callee(d) => {
                        let f = self.frames.last().map(|f| f.func);
                        r!(d) = Value::from_obj(f);
                    }
                    Op::NewTarget(d) => {
                        let t = self.frames.last().map(|f| f.new_target);
                        r!(d) = Value::from_obj(t.filter(|t| *t != ObjId::NONE));
                    }
                    Op::Arguments(d) => {
                        let v = self.new_arguments(false, env);
                        r!(d) = v;
                    }
                    Op::MappedArguments(d) => {
                        let v = self.new_arguments(true, env);
                        r!(d) = v;
                    }
                    Op::Rest(d, from) => {
                        let args = self.frames.last().map(|f| &f.args[..]).unwrap_or_default();
                        let rest = args.get(usize::from(from)..).unwrap_or_default().to_vec();
                        let v = self.new_array(rest);
                        r!(d) = Value::Obj(v);
                    }

                    Op::Return(r) => {
                        let mut v = r!(r);
                        let Some(frame) = self.frames.last() else {
                            return Ok(v);
                        };
                        if frame.new_target != ObjId::NONE && !v.is_object() {
                            v = self.stack[base - 1];
                        }
                        if frame.gen != ObjId::NONE {
                            let gen = frame.gen;
                            self.pc = pc;
                            v = self.async_returned(gen, v);
                        }
                        give!(v)
                    }
                    Op::ReturnDerived(r, this) => {
                        self.pc = pc;
                        let mut v = r!(r);
                        if !v.is_object() {
                            // The error belongs to the code that made the call.
                            let caller = self.frames.iter().nth_back(1);
                            let realm = caller.map_or(self.realm, |f| f.realm);
                            if !v.is_undefined() {
                                tri!(self.in_realm(realm, |vm| vm.type_error::<()>(
                                    "the constructor of a derived class returns an object or nothing"
                                )));
                            }
                            v = r!(this);
                            if v.is_empty() {
                                tri!(self.in_realm(realm, |vm| vm
                                    .no_value_yet::<()>(names::special_this)));
                            }
                        }
                        give!(v)
                    }
                    Op::Throw(r) => {
                        self.pc = pc;
                        self.thrown = Some((code.clone(), code.pos(pc.saturating_sub(1))));
                        tri!(Err::<(), _>(r!(r)));
                    }
                    Op::ThrowNew(kind, k) => {
                        self.pc = pc;
                        if let Value::Str(s) = code.consts[k as usize] {
                            let text = self.heap.str(s).to_text();
                            tri!(self.throw::<()>(kind, text));
                        }
                    }
                    Op::CheckObject(r) => {
                        if r!(r).is_nullish() {
                            self.pc = pc;
                            tri!(self.type_error::<()>("undefined and null have no properties"));
                        }
                    }

                    Op::GetIter(it, v) => {
                        self.pc = pc;
                        tri!(self.open_iter(base + usize::from(it), r!(v)));
                    }
                    Op::GetAsyncIter(it, v) => {
                        self.pc = pc;
                        let i = tri!(self.async_iterator(r!(v)));
                        r!(it) = i.object;
                        r!(it + 1) = i.next;
                        r!(it + 2) = Value::Bool(false);
                    }
                    Op::IterNext(d, it, to) => {
                        self.pc = pc;
                        match tri!(self.iter_next(base + usize::from(it))) {
                            Some(v) => r!(d) = v,
                            None => jump!(to),
                        }
                    }
                    Op::IterRead(d, it) => {
                        self.pc = pc;
                        let at = base + usize::from(it);
                        let v = if matches!(self.stack[at + 2], Value::Bool(true)) {
                            None
                        } else {
                            tri!(self.iter_next(at))
                        };
                        r!(d) = v.unwrap_or(Value::Undefined);
                    }
                    Op::IterRest(d, it) => {
                        self.pc = pc;
                        let at = base + usize::from(it);
                        let rest = self.new_array(vec![]);
                        r!(d) = Value::Obj(rest);
                        while !matches!(self.stack[at + 2], Value::Bool(true)) {
                            tri!(self.turn());
                            match tri!(self.iter_next(at)) {
                                Some(v) => tri!(self.push_more(Value::Obj(rest), v)),
                                None => break,
                            }
                        }
                    }
                    Op::IterCall(d, it) => {
                        self.pc = pc;
                        let v = tri!(self.call(r!(it + 1), r!(it), &[]));
                        r!(d) = v;
                    }
                    Op::IterResult(r, to) => {
                        self.pc = pc;
                        match tri!(self.open_result(r!(r))) {
                            Some(v) => r!(r) = v,
                            None => jump!(to),
                        }
                    }
                    Op::IterClose(it) => {
                        self.pc = pc;
                        let at = base + usize::from(it);
                        tri!(self.close_iter_at(at, false));
                    }
                    Op::IterCloseQuiet(it) => {
                        self.pc = pc;
                        let at = base + usize::from(it);
                        tri!(self.close_iter_at(at, true));
                    }
                    Op::IterReturn(d, it, to) => {
                        self.pc = pc;
                        let object = r!(it);
                        match tri!(self.method(object, Key::Str(names::r#return))) {
                            Some(f) => {
                                let v = tri!(self.call(f, object, &[]));
                                r!(d) = v;
                            }
                            None => jump!(to),
                        }
                    }
                    Op::CheckResult(r) => {
                        if !r!(r).is_object() {
                            self.pc = pc;
                            tri!(self.type_error::<()>("the result of an iterator is no object"));
                        }
                    }
                    Op::ForIn(d, v) => {
                        self.pc = pc;
                        let v = tri!(self.new_for_in(r!(v)));
                        r!(d) = v;
                    }
                    Op::ForInNext(d, it, to) => {
                        self.pc = pc;
                        match tri!(self.for_in_next(r!(it))) {
                            Some(v) => r!(d) = v,
                            None => jump!(to),
                        }
                    }

                    Op::Start => {
                        self.pc = pc;
                        let v = tri!(self.start_generator());
                        match self.leave(v) {
                            Some(v) => return Ok(v),
                            None => continue 'frame,
                        }
                    }
                    Op::AsyncStart => self.start_async(),
                    Op::Yield(_, v, _) | Op::YieldRaw(_, v, _) => {
                        let v = r!(v);
                        self.pc = pc;
                        match self.suspend(v, matches!(op, Op::YieldRaw(..))) {
                            Some(v) => return Ok(v),
                            None => continue 'frame,
                        }
                    }
                    Op::Resume(r, how, to) => match r!(how) {
                        Value::Num(0.0) => pc = to as usize,
                        Value::Num(1.0) => {
                            self.pc = pc;
                            tri!(Err::<(), _>(r!(r)));
                        }
                        _ => {}
                    },
                    Op::Await(_, v) => {
                        self.pc = pc;
                        let v = r!(v);
                        let v = tri!(self.await_value(v));
                        match self.leave_waiting(v) {
                            Some(v) => return Ok(v),
                            None => continue 'frame,
                        }
                    }
                    Op::Delegate(it) => {
                        self.pc = pc;
                        tri!(self.delegate(base + usize::from(it)));
                    }
                    Op::DelegateResult(it) => {
                        self.pc = pc;
                        tri!(self.delegate_result(base + usize::from(it)));
                    }
                    Op::Debugger => {}
                    Op::Dropped(r) => {
                        self.pc = pc;
                        tri!(self.drop_value(r!(r)));
                    }
                }
            }
        }
    }

    // Parts of instructions.

    fn tail_call(&self, at: usize, _argc: usize) -> bool {
        let Some(frame) = self.frames.last() else {
            return false;
        };
        if frame.new_target != ObjId::NONE || frame.gen != ObjId::NONE {
            return false;
        }
        let Value::Obj(o) = self.stack[at] else {
            return false;
        };
        match &self.heap.o(o).kind {
            Kind::Func { .. } => true,
            Kind::Method(m) => !m.code.is_class(),
            _ => false,
        }
    }
    /// The called function takes the place of the running one.
    fn replace_frame(&mut self, at: usize, argc: usize) -> Res<bool> {
        let Some(frame) = self.frames.pop() else {
            return Ok(false);
        };
        let to = frame.base - 2;
        self.stack.copy_within(at..at + 2 + argc, to);
        let below = self.pc;
        if let Some(caller) = self.frames.last() {
            self.pc = caller.pc;
        }
        self.top = to + 2 + argc;
        let r = self.enter(to, argc, frame.ret, ObjId::NONE);
        match r {
            Ok(_) => {
                if let Some(new) = self.frames.last_mut() {
                    new.entry = frame.entry;
                }
                Ok(true)
            }
            Err(e) => {
                // Only a limit can stop it here, and the old frame takes the blame.
                self.top = frame.base + usize::from(frame.code.regs);
                self.frames.push(frame);
                self.pc = below;
                Err(e)
            }
        }
    }
    /// Put the elements of the array of arguments on the stack. They can go past the
    /// registers, so `top` goes past them until the call is over.
    fn spread_args(&mut self, at: usize) -> Res<usize> {
        let args = match self.stack[at + 2] {
            Value::Obj(o) => self.heap.o(o).elems.clone(),
            _ => vec![],
        };
        if args.len() > MOST_ARGS {
            return self.range_error("a call has too many arguments");
        }
        self.reserve(at + 2 + args.len());
        for (i, v) in args.iter().enumerate() {
            self.stack[at + 2 + i] = if v.is_empty() { Value::Undefined } else { *v };
        }
        self.top = self.top.max(at + 2 + args.len());
        Ok(args.len())
    }
    #[inline]
    pub(crate) fn push_elem(&mut self, a: Value, v: Value) {
        if let Value::Obj(o) = a {
            let object = &mut self.heap.objs[o.at()];
            object.elems.push(v);
            if let Kind::Array { len, .. } = &mut object.kind {
                *len += 1;
            }
            self.heap.charge(16);
        }
    }
    /// The same for a loop of the library, which asks for room before the row of elements
    /// takes twice as much as it has.
    pub(crate) fn push_more(&mut self, a: Value, v: Value) -> Res<()> {
        if let Value::Obj(o) = a {
            let elems = &self.heap.o(o).elems;
            if elems.len() == elems.capacity() {
                self.room(elems.len() * size_of::<Value>())?;
            }
        }
        self.push_elem(a, v);
        Ok(())
    }
    /// Join strings that lie on the stack side by side.
    fn join_parts(&mut self, first: usize, count: usize) -> Res {
        let mut total = 0;
        for v in &self.stack[first..first + count] {
            if let Value::Str(s) = v {
                total += self.heap.len(*s);
            }
        }
        if total > 512 {
            let mut out = self.stack[first];
            for i in first + 1..first + count {
                if let (Value::Str(a), Value::Str(b)) = (out, self.stack[i]) {
                    out = self.concat(a, b)?;
                }
            }
            return Ok(out);
        }
        let mut out = crate::string::Builder::new();
        for i in first..first + count {
            if let Value::Str(s) = self.stack[i] {
                out.push(&self.heap.str(s));
            }
        }
        Ok(Value::Str(self.heap.string(out.finish())))
    }
    pub(crate) fn get_elem(&mut self, target: Value, key: Value) -> Res {
        if let (Value::Str(s), Value::Num(n)) = (target, key) {
            if let Some(i) = as_index(n) {
                if let Some(u) = self.heap.unit_at(s, i as usize) {
                    return Ok(Value::Str(self.heap.unit(u)));
                }
            }
        }
        if target.is_nullish() {
            let what = if matches!(target, Value::Null) {
                "null"
            } else {
                "undefined"
            };
            let name = match key {
                Value::Obj(_) => "a property".to_owned(),
                _ => {
                    let key = self.to_key(key)?;
                    format!("property {}", self.key_text(key))
                }
            };
            return self.type_error(format_args!("cannot read {name} of {what}"));
        }
        let key = self.to_key(key)?;
        self.get_of(target, key)
    }
    pub(crate) fn set_elem(
        &mut self,
        target: Value,
        key: Value,
        v: Value,
        strict: bool,
    ) -> Res<()> {
        if let (Value::Obj(o), Value::Num(n)) = (target, key) {
            if let Some(i) = as_index(n) {
                let object = self.heap.o(o);
                if let Kind::Typed(_) = object.kind {
                    return self.typed_set(o, Key::Idx(i), v);
                }
                // One more at the end is what most new elements are.
                let is_end = matches!(object.kind, Kind::Array { len, fixed: false } if len == i)
                    && object.elems.len() == i as usize
                    && object.flags & (FROZEN_SHUT | IS_PROTO) == 0;
                if is_end && self.no_elems_above(o) {
                    self.push_elem(target, v);
                    return Ok(());
                }
            }
        }
        if target.is_nullish() {
            let what = if matches!(target, Value::Null) {
                "null"
            } else {
                "undefined"
            };
            return self.type_error(format_args!("cannot set a property of {what}"));
        }
        let key = self.to_key(key)?;
        self.set_of(target, key, v, strict)
    }
    fn delete_of(&mut self, target: Value, key: Key, strict: bool) -> Res<bool> {
        let o = self.to_object(target)?;
        let done = self.delete(o, key)?;
        if !done && strict {
            let name = self.key_text(key);
            return self.type_error(format_args!("property {name} cannot be deleted"));
        }
        Ok(done)
    }
    /// Where a lookup with `super` begins, and what it looks for.
    fn super_base(&mut self, up: Value, key: Value) -> Res<(ObjId, Key)> {
        let Value::Obj(up) = up else {
            return self.type_error("super has no object to look in");
        };
        Ok((up, self.to_key(key)?))
    }
    /// The constructor of a derived class that has none.
    fn super_forward(&mut self) -> Res {
        let Some(frame) = self.frames.last() else {
            return Ok(Value::Undefined);
        };
        let (func, new_target, args) = (frame.func, frame.new_target, frame.args.clone());
        let parent = self.get_proto(func)?;
        let Some(parent) = parent.filter(|p| self.is_constructor(Value::Obj(*p))) else {
            return self.type_error("the parent of the class is no constructor");
        };
        let this = Value::Obj(self.construct(parent, &args, new_target)?);
        self.run_fields(Value::Obj(func), this)?;
        Ok(this)
    }
    fn run_fields(&mut self, f: Value, this: Value) -> Res<()> {
        if let Some(Kind::Method(m)) = f.obj().map(|o| &self.heap.o(o).kind) {
            if m.fields != ObjId::NONE {
                let fields = Value::Obj(m.fields);
                self.call(fields, this, &[])?;
            }
        }
        Ok(())
    }
}
