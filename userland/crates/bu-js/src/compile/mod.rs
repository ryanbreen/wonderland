//! The tree to code for the interpreter.
//!
//! Each function has registers: first its parameters, then the variables that nothing outside
//! sees, and above them values that live for a moment. The registers of a call are the top
//! ones of the caller and the first ones of the callee, so arguments are not copied.
mod expr;
mod function;
mod pattern;
mod statement;

use crate::{
    ast::*,
    code::*,
    heap::{Heap, Map, Names},
    lexer::{fail, Parsed},
    names,
    scope::*,
    value::{Key, StrId, Value},
};
use std::{cell::Cell, rc::Rc};

/// Where a variable is.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// A register, and whether to check that the variable has a value.
    Reg(R, VarKind, bool),
    Env(u16, u32, VarKind, bool),
    Global,
    Dynamic,
}

/// Something that a `break`, a `continue`, or a `return` passes on its way out.
enum Target {
    Loop {
        labels: Vec<Name>,
        breaks: Vec<usize>,
        continues: Vec<usize>,
        /// The iterator to close, and whether to await that.
        iter: Option<(R, bool)>,
        /// The region that handles errors of the body, when there is an iterator.
        region: usize,
    },
    /// A statement with a label, or a switch.
    Block {
        labels: Vec<Name>,
        breaks: Vec<usize>,
        is_switch: bool,
    },
    Env,
    Iter {
        iter: R,
        region: usize,
    },
    Finally {
        kind: R,
        exits: Vec<Exit>,
        jumps: Vec<usize>,
    },
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Exit {
    Break(usize),
    Continue(usize),
    Return,
}
/// Code whose errors go to a handler.
struct Region {
    start: usize,
    ranges: Vec<(u32, u32)>,
    reg: R,
}

/// What is known of the function that is being compiled.
struct State {
    ops: Vec<Op>,
    consts: Vec<Value>,
    known: Map<(u8, u64), u32>,
    names: Vec<StrId>,
    name_places: Map<StrId, u32>,
    ics: Vec<Ic>,
    funcs: Vec<Rc<Code>>,
    templates: Vec<Template>,
    regexps: Vec<Literal>,
    envs: Vec<EnvInfo>,
    handlers: Vec<(usize, Handler)>,
    evals: Vec<EvalInfo>,
    places: Vec<(u32, u32)>,
    pos: u32,
    next: u32,
    most: u32,
    scope: ScopeNo,
    targets: Vec<Target>,
    regions: Vec<Region>,
    /// The registers of variables, by scope and number.
    regs: Map<(ScopeNo, u32), R>,
    /// Variables whose declaration has run where the code is now.
    live: Vec<(ScopeNo, u32)>,
    /// Scopes whose environment is there.
    pushed: Vec<ScopeNo>,
    /// Where `?.` goes when there is nothing.
    chains: Vec<Vec<usize>>,
    kind: FuncKind,
    is_async: bool,
    generator: bool,
    strict: bool,
    heads: Vec<(u32, u32)>,
    /// Where the value of the last statement goes, in a script or an eval.
    completion: Option<R>,
    mapped: Vec<u32>,
    keeps_args: bool,
}

pub struct Compiler<'h> {
    heap: &'h mut Heap,
    scopes: Scopes,
    source: Rc<Source>,
    f: State,
    /// What an eval may do outside the functions of this text.
    outer: EvalInfo,
    /// The host wants to know which promises a statement leaves alone.
    drops: bool,
}

type Out<T = ()> = Parsed<T>;

impl State {
    fn new(scope: ScopeNo, kind: FuncKind, strict: bool) -> Self {
        Self {
            ops: vec![],
            consts: vec![],
            known: Map::default(),
            names: vec![],
            name_places: Map::default(),
            ics: vec![],
            funcs: vec![],
            templates: vec![],
            regexps: vec![],
            envs: vec![],
            handlers: vec![],
            evals: vec![],
            places: vec![],
            pos: 0,
            next: 0,
            most: 0,
            scope,
            targets: vec![],
            regions: vec![],
            regs: Map::default(),
            live: vec![],
            pushed: vec![],
            chains: vec![],
            kind,
            is_async: false,
            generator: false,
            strict,
            heads: vec![],
            completion: None,
            mapped: vec![],
            keeps_args: false,
        }
    }
}

impl<'h> Compiler<'h> {
    pub fn new(
        heap: &'h mut Heap,
        scopes: Scopes,
        source: Rc<Source>,
        outer: EvalInfo,
        drops: bool,
    ) -> Self {
        Self {
            heap,
            scopes,
            source,
            f: State::new(0, FuncKind::Normal, false),
            outer,
            drops,
        }
    }

    // Instructions and registers.

    fn emit(&mut self, op: Op) -> usize {
        let at = self.f.ops.len();
        if self.f.places.last().is_none_or(|p| p.1 != self.f.pos) {
            self.f.places.push((at as u32, self.f.pos));
        }
        self.f.ops.push(op);
        at
    }
    fn at(&mut self, pos: u32) {
        self.f.pos = pos;
    }
    fn here(&self) -> To {
        self.f.ops.len() as To
    }
    /// Let the jumps at these places go to the next instruction.
    fn land(&mut self, jumps: impl IntoIterator<Item = usize>) {
        let to = self.here();
        jumps.into_iter().for_each(|at| self.aim(at, to));
    }
    fn aim(&mut self, at: usize, to: To) {
        match &mut self.f.ops[at] {
            Op::Jmp(t)
            | Op::JTrue(_, t)
            | Op::JFalse(_, t)
            | Op::JNullish(_, t)
            | Op::JNotNullish(_, t)
            | Op::JUndef(_, t)
            | Op::JNotUndef(_, t)
            | Op::JLt(_, _, t)
            | Op::JLe(_, _, t)
            | Op::JGt(_, _, t)
            | Op::JGe(_, _, t)
            | Op::JNotLt(_, _, t)
            | Op::JNotLe(_, _, t)
            | Op::JNotGt(_, _, t)
            | Op::JNotGe(_, _, t)
            | Op::JStrictEq(_, _, t)
            | Op::JStrictNe(_, _, t)
            | Op::JIs(_, _, t)
            | Op::IterNext(_, _, t)
            | Op::IterResult(_, t)
            | Op::IterReturn(_, _, t)
            | Op::ForInNext(_, _, t)
            | Op::Resume(_, _, t) => *t = to,
            _ => {}
        }
    }
    /// A register that is free until `next` goes back.
    fn temp(&mut self) -> R {
        self.temps(1)
    }
    fn temps(&mut self, count: u32) -> R {
        let at = self.f.next;
        self.f.next += count;
        self.f.most = self.f.most.max(self.f.next);
        at as R
    }
    fn constant(&mut self, v: Value) -> u32 {
        let key = match v {
            Value::Num(n) => (0, n.to_bits()),
            Value::Str(s) => (1, s.0.into()),
            Value::Big(b) => (2, b.0.into()),
            _ => (3, 0),
        };
        if let Some(at) = self.f.known.get(&key) {
            return *at;
        }
        let at = self.f.consts.len() as u32;
        self.f.consts.push(v);
        self.f.known.insert(key, at);
        at
    }
    fn number(&mut self, d: R, n: f64) {
        let int = n as i32;
        if f64::from(int).to_bits() == n.to_bits() {
            self.emit(Op::Int(d, int));
        } else {
            let k = self.constant(Value::Num(n));
            self.emit(Op::Const(d, k));
        }
    }
    fn string(&mut self, d: R, s: StrId) {
        let k = self.constant(Value::Str(s));
        self.emit(Op::Const(d, k));
    }
    fn name(&mut self, name: StrId) -> u32 {
        if let Some(at) = self.f.name_places.get(&name) {
            return *at;
        }
        let at = self.f.names.len() as u32;
        self.f.names.push(name);
        self.f.name_places.insert(name, at);
        at
    }
    fn ic(&mut self, key: impl Into<Key>) -> u32 {
        self.f.ics.push(Ic {
            key: key.into(),
            seen: Cell::new(Seen::NOTHING),
        });
        self.f.ics.len() as u32 - 1
    }

    // Variables.

    fn resolve(&self, name: Name) -> Place {
        self.resolve_from(name, false)
    }
    /// With `var`, names of blocks are passed over.
    fn resolve_from(&self, name: Name, var: bool) -> Place {
        let mut at = self.f.scope;
        let mut depth = 0;
        let mut outside = false;
        let mut skips = var;
        loop {
            let scope = &self.scopes.list[at as usize];
            skips &= !scope.is_var_scope();
            if let (Some(i), false) = (scope.map.get(&name), skips) {
                let var = &scope.vars[*i as usize];
                if scope.kind == ScopeKind::Script {
                    return Place::Global;
                }
                let known =
                    !outside && scope.kind != ScopeKind::Switch && self.f.live.contains(&(at, *i));
                let checked = var.zone && var.checked && !known;
                if var.captured {
                    return Place::Env(depth, var.slot, var.kind, checked);
                }
                let reg = self.f.regs.get(&(at, *i)).copied().unwrap_or(0);
                return Place::Reg(reg, var.kind, checked);
            }
            if (scope.kind == ScopeKind::With || scope.grows) && !skips {
                return Place::Dynamic;
            }
            if scope.env.is_some() && (outside || self.f.pushed.contains(&at)) {
                depth += 1;
            }
            outside |= scope.is_function();
            match scope.parent {
                Some(parent) => at = parent,
                None if self.scopes.direct => return Place::Dynamic,
                None => return Place::Global,
            }
        }
    }
    fn load(&mut self, name: Name, d: Option<R>) -> R {
        match self.resolve(name) {
            Place::Reg(r, _, checked) => {
                if checked {
                    let k = self.name(name);
                    self.emit(Op::Live(r, k));
                }
                match d {
                    Some(d) => {
                        self.move_to(d, r);
                        d
                    }
                    None => r,
                }
            }
            Place::Env(depth, slot, kind, checked) => {
                let d = d.unwrap_or_else(|| self.temp());
                if kind == VarKind::Import {
                    self.emit(Op::GetImport(d, depth, slot));
                } else if checked {
                    self.emit(Op::GetEnvLive(d, depth, slot));
                } else {
                    self.emit(Op::GetEnv(d, depth, slot));
                }
                d
            }
            Place::Global => {
                let d = d.unwrap_or_else(|| self.temp());
                let ic = self.ic(name);
                self.emit(Op::GetGlobal(d, ic));
                d
            }
            Place::Dynamic => {
                let d = d.unwrap_or_else(|| self.temp());
                let k = self.name(name);
                self.emit(Op::GetName(d, k));
                d
            }
        }
    }
    fn move_to(&mut self, d: R, s: R) {
        if d != s {
            self.emit(Op::Move(d, s));
        }
    }
    /// Give a variable its first value, where it is declared.
    fn init(&mut self, name: Name, r: R) {
        let scope = &self.scopes.list[self.f.scope as usize];
        if let Some(i) = scope.map.get(&name) {
            let key = (self.f.scope, *i);
            if !self.f.live.contains(&key) {
                self.f.live.push(key);
            }
        }
        match self.resolve(name) {
            Place::Reg(to, ..) => self.move_to(to, r),
            Place::Env(depth, slot, ..) => {
                self.emit(Op::SetEnv(r, depth, slot));
            }
            Place::Global => {
                let k = self.name(name);
                self.emit(Op::InitGlobal(r, k));
            }
            Place::Dynamic => {
                let k = self.name(name);
                self.emit(Op::SetVar(r, k));
            }
        }
    }
    /// Go into a scope: its environment, its registers, and its functions.
    fn enter(&mut self, no: ScopeNo) -> (ScopeNo, u32) {
        let back = (self.f.scope, self.f.next);
        self.f.scope = no;
        self.open(no);
        back
    }
    /// The environment and the registers of a scope.
    fn open(&mut self, no: ScopeNo) {
        let scope = &self.scopes.list[no as usize];
        if let Some(count) = scope.env {
            let named = scope.dynamic || scope.grows || scope.kind == ScopeKind::Module;
            let names = named.then(|| {
                let vars = scope.vars.iter().map(|v| (v.name, v.kind.name_kind()));
                let is_body = |s: &Scope| s.kind == ScopeKind::Body && s.parent == Some(no);
                Rc::new(Names {
                    vars: vars.collect(),
                    function: scope.is_function() || scope.kind == ScopeKind::Body,
                    closed: self.scopes.list.iter().any(is_body),
                })
            });
            self.f.envs.push(EnvInfo { count, names });
            let k = self.f.envs.len() as u32 - 1;
            self.emit(Op::PushEnv(k));
            self.f.pushed.push(no);
            self.f.targets.push(Target::Env);
        }
        let scope = &self.scopes.list[no as usize];
        let mut dead = vec![];
        for (i, var) in scope.vars.iter().enumerate() {
            let key = (no, i as u32);
            if scope.kind == ScopeKind::Script {
                break;
            }
            if !var.captured && !self.f.regs.contains_key(&key) {
                let r = self.f.next as R;
                self.f.next += 1;
                self.f.regs.insert(key, r);
                if var.zone && var.checked {
                    dead.push(r);
                }
            }
        }
        self.f.most = self.f.most.max(self.f.next);
        for r in dead {
            self.emit(Op::Empty(r));
        }
    }
    fn leave(&mut self, back: (ScopeNo, u32)) {
        let no = self.f.scope;
        if self.scopes.list[no as usize].env.is_some() {
            self.emit(Op::PopEnv);
            self.f.pushed.pop();
            self.f.targets.pop();
        }
        self.f.regs.retain(|key, _| key.0 != no);
        self.f.live.retain(|key| key.0 != no);
        self.f.scope = back.0;
        self.f.next = back.1;
    }

    // Errors and ways out.

    /// Begin code whose errors a handler gets, in these two registers.
    fn protect(&mut self, reg: R) -> usize {
        self.emit(Op::SaveEnv(reg + 1));
        self.f.regions.push(Region {
            start: self.f.ops.len(),
            ranges: vec![],
            reg,
        });
        self.f.regions.len() - 1
    }
    /// End it. The handler begins at the next instruction that `handle` finds.
    fn unprotect(&mut self) -> (usize, Region) {
        let depth = self.f.regions.len();
        let end = self.here();
        match self.f.regions.pop() {
            Some(mut region) => {
                region.ranges.push((region.start as u32, end));
                (depth, region)
            }
            None => (
                0,
                Region {
                    start: 0,
                    ranges: vec![],
                    reg: 0,
                },
            ),
        }
    }
    fn handle(&mut self, (depth, region): (usize, Region)) {
        let target = self.here();
        for (from, to) in region.ranges {
            if from < to {
                let handler = Handler {
                    from,
                    to,
                    target,
                    reg: region.reg,
                };
                self.f.handlers.push((depth, handler));
            }
        }
    }
    /// Close an iterator on the way out, with an await if it is an async one.
    fn close(&mut self, iter: R, waits: bool) {
        if !waits {
            self.emit(Op::IterClose(iter));
            return;
        }
        let mark = self.f.next;
        let r = self.temp();
        let skip = self.emit(Op::IterReturn(r, iter, 0));
        self.emit(Op::Await(r, r));
        self.emit(Op::CheckResult(r));
        self.land([skip]);
        self.f.next = mark;
    }
    /// Close it because of an error, which stays the one that is thrown.
    fn close_quietly(&mut self, iter: R, waits: bool) {
        if !waits {
            self.emit(Op::IterCloseQuiet(iter));
            return;
        }
        let mark = self.f.next;
        let error = self.temps(2);
        self.protect(error);
        let r = self.temp();
        let skip = self.emit(Op::IterReturn(r, iter, 0));
        self.emit(Op::Await(r, r));
        let region = self.unprotect();
        self.handle(region);
        self.land([skip]);
        self.f.next = mark;
    }
    /// Leave for a place outside. `value` has the value of a `return`.
    fn exit(&mut self, exit: Exit, value: R) {
        let to = match exit {
            Exit::Break(i) | Exit::Continue(i) => i,
            Exit::Return => 0,
        };
        // Regions from here on do not see the errors of what is left behind.
        let mut cut = self.f.regions.len();
        let mut at = self.f.targets.len();
        let mut popped = 0;
        while at > to {
            at -= 1;
            if at == to && matches!(exit, Exit::Continue(_)) {
                break;
            }
            let mut leaves = None;
            match &mut self.f.targets[at] {
                Target::Env => {
                    // The environment of the loop itself stays for the test.
                    if at != to || exit == Exit::Return {
                        popped += 1;
                    }
                }
                Target::Loop {
                    iter: Some((iter, waits)),
                    region,
                    ..
                } => leaves = Some((*iter, *waits, *region)),
                Target::Iter { iter, region } => leaves = Some((*iter, false, *region)),
                Target::Finally { kind, exits, jumps } => {
                    let kind = *kind;
                    let i = exits.iter().position(|e| *e == exit).unwrap_or_else(|| {
                        exits.push(exit);
                        exits.len() - 1
                    });
                    let before = popped + if exit == Exit::Return { 2 } else { 1 };
                    jumps.push(self.f.ops.len() + before);
                    for _ in 0..popped {
                        self.emit(Op::PopEnv);
                    }
                    self.emit(Op::Int(kind, i as i32 + 2));
                    if exit == Exit::Return {
                        self.emit(Op::Move(kind + 1, value));
                    }
                    self.emit(Op::Jmp(0));
                    self.reopen(cut);
                    return;
                }
                _ => {}
            }
            if let Some((iter, waits, region)) = leaves {
                let end = self.here();
                for region in &mut self.f.regions[region..cut.max(region)] {
                    region.ranges.push((region.start as u32, end));
                }
                cut = cut.min(region);
                self.close(iter, waits);
            }
        }
        match exit {
            Exit::Return => {
                if self.f.kind == FuncKind::Derived {
                    // What a derived constructor gives is checked outside of each `try`.
                    let end = self.here();
                    for region in &mut self.f.regions[..cut] {
                        region.ranges.push((region.start as u32, end));
                    }
                    cut = 0;
                }
                // The environments go with the frame.
                self.give(value);
            }
            Exit::Break(_) | Exit::Continue(_) => {
                for _ in 0..popped {
                    self.emit(Op::PopEnv);
                }
                let jump = self.emit(Op::Jmp(0));
                match (&mut self.f.targets[to], exit) {
                    (Target::Loop { continues, .. }, Exit::Continue(_)) => continues.push(jump),
                    (Target::Loop { breaks, .. } | Target::Block { breaks, .. }, _) => {
                        breaks.push(jump)
                    }
                    _ => {}
                }
            }
        }
        self.reopen(cut);
    }
    fn reopen(&mut self, cut: usize) {
        let start = self.f.ops.len();
        if let Some(regions) = self.f.regions.get_mut(cut..) {
            regions.iter_mut().for_each(|r| r.start = start);
        }
    }
    /// Return a value, with nothing left to leave.
    fn give(&mut self, value: R) {
        if self.f.kind == FuncKind::Derived {
            let mark = self.f.next;
            let this = self.temp();
            // Its absence is an error only if the value is not an object.
            match self.resolve(names::special_this) {
                Place::Reg(r, ..) => self.move_to(this, r),
                Place::Env(depth, slot, ..) => {
                    self.emit(Op::GetEnv(this, depth, slot));
                }
                _ => {}
            }
            self.emit(Op::ReturnDerived(value, this));
            self.f.next = mark;
        } else {
            self.emit(Op::Return(value));
        }
    }

    // Programs.

    pub fn program(mut self, program: &Program, goal: Goal) -> Out<Rc<Code>> {
        self.f = State::new(program.scope, FuncKind::Normal, program.strict);
        self.f.is_async = program.is_async;
        let mut declared = Declared::default();
        if goal != Goal::Module {
            self.f.completion = Some(self.temp());
        }
        // A sloppy eval leaves its functions to the code around it, and a script leaves all.
        let outside = matches!(goal, Goal::Script | Goal::Eval { strict: false, .. });
        self.open(program.scope);
        if goal == Goal::Script {
            for var in &self.scopes.list[0].vars {
                if matches!(var.kind, VarKind::Let | VarKind::Const) {
                    declared
                        .lexical
                        .push((var.name, var.kind == VarKind::Const));
                }
            }
        }
        if outside {
            for (name, pos) in &program.vars {
                // A function of a block has no place, and stays out of the way of others.
                let list = if *pos == 0 && goal != Goal::Script {
                    &mut declared.hoisted
                } else {
                    &mut declared.vars
                };
                if !list.contains(name) {
                    list.push(*name);
                }
            }
            if goal == Goal::Script {
                let known: Vec<_> = program.vars.iter().map(|v| v.0).collect();
                let tops = top_functions(&program.body);
                for var in &self.scopes.list[0].vars {
                    let hoisted = var.kind == VarKind::Var
                        && !known.contains(&var.name)
                        && !tops.iter().any(|f| f.name == Some(var.name));
                    if hoisted {
                        declared.hoisted.push(var.name);
                    }
                }
            }
            for f in top_functions(&program.body) {
                let Some(name) = f.name else { continue };
                let code = self.function(f, None)?;
                let at = self.add_function(code);
                declared.functions.push((name, at));
            }
        } else {
            self.init_vars(program.scope);
        }
        if let Some(d) = self.f.completion {
            self.emit(Op::Undef(d));
        }
        if goal == Goal::Module {
            // The functions of a module are there before any module runs.
            let r = self.temp();
            self.emit(Op::Undef(r));
            self.init(names::special_this, r);
            self.instantiate(program.body.iter())?;
            let how = self.temp();
            self.emit(Op::Yield(r, r, how));
        } else if !outside {
            self.instantiate(program.body.iter())?;
        }
        self.statements(&program.body)?;
        let r = match self.f.completion {
            Some(d) => d,
            None => {
                let r = self.temp();
                self.emit(Op::Undef(r));
                r
            }
        };
        self.emit(Op::Return(r));
        let end = self.source.text.len() as u32;
        let mut code = self.finish(names::empty, 0, end)?;
        code.declared = declared;
        Ok(Rc::new(code))
    }
    /// Variables of `var` begin as undefined.
    fn init_vars(&mut self, no: ScopeNo) {
        let mut plain = vec![];
        for (i, var) in self.scopes.list[no as usize].vars.iter().enumerate() {
            if var.kind == VarKind::Var && var.name != names::arguments {
                plain.push((i as u32, var.captured, var.slot));
            }
        }
        let mark = self.f.next;
        let mut undefined = None;
        for (i, captured, slot) in plain {
            if captured {
                let r = match undefined {
                    Some(r) => r,
                    None => {
                        let r = self.temp();
                        self.emit(Op::Undef(r));
                        *undefined.insert(r)
                    }
                };
                self.emit(Op::SetEnv(r, 0, slot));
            } else if let Some(r) = self.f.regs.get(&(no, i)) {
                let r = *r;
                self.emit(Op::Undef(r));
            }
        }
        self.f.next = mark;
    }
    fn finish(&mut self, name: StrId, start: u32, end: u32) -> Out<Code> {
        let mut f = std::mem::replace(&mut self.f, State::new(0, FuncKind::Normal, false));
        if f.most > 60_000 {
            return fail("a function has too many variables", start);
        }
        f.handlers.sort_by_key(|h| std::cmp::Reverse(h.0));
        Ok(Code {
            ops: f.ops,
            consts: f.consts,
            names: f.names,
            ics: f.ics.into(),
            funcs: f.funcs,
            templates: f.templates,
            regexps: f.regexps,
            envs: f.envs,
            handlers: f.handlers.into_iter().map(|h| h.1).collect(),
            evals: f.evals,
            places: f.places,
            declared: Declared::default(),
            regs: f.most as u16 + 1,
            length: 0,
            params: 0,
            name,
            kind: f.kind,
            strict: f.strict,
            heads: f.heads,
            is_async: f.is_async,
            generator: f.generator,
            keeps_args: f.keeps_args,
            mapped: f.mapped.into(),
            source: self.source.clone(),
            start,
            end,
            realm: Cell::new(0),
            mark: Cell::new(0),
        })
    }
    fn add_function(&mut self, code: Rc<Code>) -> u32 {
        self.f.funcs.push(code);
        self.f.funcs.len() as u32 - 1
    }
    /// The code of the one function of a text.
    pub fn function_alone(mut self, f: &Func) -> Out<Rc<Code>> {
        self.function(f, None)
    }
}

/// The functions at the top of a body, the last one for each name.
fn top_functions(body: &[Stmt]) -> Vec<&Func> {
    let mut out: Vec<&Func> = vec![];
    for s in body {
        let mut s = s;
        while let St::Labeled(_, inner) | St::ExportDecl(inner, _) = &s.kind {
            s = inner;
        }
        if let St::Function(f, _) = &s.kind {
            out.retain(|old| old.name != f.name);
            out.push(f);
        }
    }
    out
}
