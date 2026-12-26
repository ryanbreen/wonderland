//! Functions and classes.
use super::*;

/// What a function allows a direct eval in it to do.
fn allowed(f: &Func, outer: &EvalInfo) -> EvalInfo {
    if f.is_arrow() {
        return outer.clone();
    }
    EvalInfo {
        strict: f.strict,
        super_member: f.kind != FuncKind::Normal,
        super_call: f.kind == FuncKind::Derived,
        new_target: true,
        no_arguments: f.kind == FuncKind::Fields,
        privates: outer.privates.clone(),
    }
}

impl Compiler<'_> {
    pub(super) fn closure(&mut self, f: &Func, name: Option<StrId>, d: R) -> Out {
        let code = self.function(f, name)?;
        let k = self.add_function(code);
        self.emit(Op::Closure(d, k));
        Ok(())
    }
    pub(super) fn function(&mut self, f: &Func, name: Option<StrId>) -> Out<Rc<Code>> {
        Ok(Rc::new(self.function_code(f, name)?))
    }
    fn function_code(&mut self, f: &Func, name: Option<StrId>) -> Out<Code> {
        let state = State::new(f.scope, f.kind, f.strict);
        let outer = std::mem::replace(&mut self.f, state);
        let info = allowed(f, &self.outer);
        let outer_info = std::mem::replace(&mut self.outer, info);
        self.f.is_async = f.is_async;
        self.f.generator = f.generator;
        self.f.pos = f.start;
        let made = self.function_body(f);
        let name = f.name.or(name).unwrap_or(names::empty);
        let name = if name == names::star_default {
            names::default
        } else {
            name
        };
        let code = made.and_then(|()| self.finish(name, f.start, f.end));
        self.outer = outer_info;
        self.f = outer;
        let mut code = code?;
        code.params = f.params.len() as u16;
        let first = f.params.iter().position(|p| p.default.is_some());
        code.length = first.unwrap_or(f.params.len()) as u16;
        Ok(code)
    }
    fn function_body(&mut self, f: &Func) -> Out {
        if f.params.len() > 5000 {
            return fail("a function has too many parameters", f.start);
        }
        if f.is_async && !f.generator {
            self.emit(Op::AsyncStart);
        }
        // The arguments are in the first registers, where plain parameters stay.
        self.temps(f.params.len() as u32);
        let mut direct = vec![false; f.params.len()];
        for (i, p) in f.params.iter().enumerate() {
            let Pat::Name(name, _) = &p.pat else { continue };
            let scope = &self.scopes.list[f.scope as usize];
            if let Some(at) = scope.map.get(name) {
                let var = &scope.vars[*at as usize];
                let early = var.zone && var.checked;
                if !var.captured && !early {
                    self.f.regs.insert((f.scope, *at), i as R);
                    direct[i] = true;
                }
            }
        }
        self.open(f.scope);
        self.specials(f)?;
        for (i, p) in f.params.iter().enumerate() {
            let r = i as R;
            if let Some(e) = &p.default {
                let skip = self.emit(Op::JNotUndef(r, 0));
                match &p.pat {
                    Pat::Name(name, _) => self.named(e, r, *name)?,
                    _ => self.expr(e, r)?,
                }
                self.land([skip]);
            }
            match &p.pat {
                Pat::Name(name, _) if direct[i] => {
                    let at = self.scopes.list[f.scope as usize].map.get(name).copied();
                    self.f.live.extend(at.map(|at| (f.scope, at)));
                }
                pat => self.pattern(pat, r, true)?,
            }
        }
        if let Some(rest) = &f.rest {
            let mark = self.f.next;
            let r = self.temp();
            self.emit(Op::Rest(r, f.params.len() as u16));
            self.pattern(rest, r, true)?;
            self.f.next = mark;
            self.f.keeps_args = true;
        }
        if f.body_scope != f.scope {
            self.second_scope(f);
        } else {
            self.init_vars(f.scope);
        }
        self.instantiate(f.body.iter())?;
        if f.generator {
            self.emit(Op::Start);
        }
        if f.concise {
            if let Some(St::Expr(e) | St::Return(Some(e))) = f.body.first().map(|s| &s.kind) {
                return self.return_value(e);
            }
        }
        self.statements(&f.body)?;
        let r = self.temp();
        self.emit(Op::Undef(r));
        self.give(r);
        Ok(())
    }
    /// `this`, `arguments`, and the other names that nobody declares.
    fn specials(&mut self, f: &Func) -> Out {
        let scope = &self.scopes.list[f.scope as usize];
        let known: Vec<_> = scope.vars.iter().map(|v| (v.name, v.kind)).collect();
        let mapped = !f.strict && f.simple();
        for (name, kind) in known {
            let mark = self.f.next;
            let r = self.temp();
            let op = match kind {
                VarKind::Special if name == names::special_this => {
                    if f.kind == FuncKind::Derived {
                        self.f.next = mark;
                        continue;
                    }
                    Op::This(r)
                }
                VarKind::Special if name == names::special_target => Op::NewTarget(r),
                VarKind::Special | VarKind::Own => Op::Callee(r),
                VarKind::Var if name == names::arguments && !f.is_arrow() => {
                    self.f.keeps_args = true;
                    if mapped {
                        self.f.mapped = self.mapped(f);
                        Op::MappedArguments(r)
                    } else {
                        Op::Arguments(r)
                    }
                }
                _ => {
                    self.f.next = mark;
                    continue;
                }
            };
            // A mapped one looks at the environment, which has no parameters yet.
            if let Op::MappedArguments(_) = op {
                for (i, slot) in self.f.mapped.clone().into_iter().enumerate() {
                    if slot != u32::MAX {
                        self.emit(Op::SetEnv(i as R, 0, slot));
                    }
                }
            }
            self.emit(op);
            self.init(name, r);
            self.f.next = mark;
        }
        Ok(())
    }
    /// The place of each parameter in the environment. Of two with one name, the last has it.
    fn mapped(&self, f: &Func) -> Vec<u32> {
        let scope = &self.scopes.list[f.scope as usize];
        let names: Vec<_> = f.params.iter().map(|p| &p.pat).collect();
        let place = |(i, pat): (usize, &&Pat)| {
            let Pat::Name(name, _) = pat else {
                return u32::MAX;
            };
            let again = |p: &&Pat| matches!(p, Pat::Name(n, _) if n == name);
            if names[i + 1..].iter().any(again) {
                return u32::MAX;
            }
            scope
                .find(*name)
                .filter(|v| v.captured)
                .map_or(u32::MAX, |v| v.slot)
        };
        names.iter().enumerate().map(place).collect()
    }
    /// The scope of the body, whose variables begin with the values of parameters that have
    /// the same names.
    fn second_scope(&mut self, f: &Func) {
        let names: Vec<_> = self.scopes.list[f.body_scope as usize]
            .vars
            .iter()
            .filter(|v| v.kind == VarKind::Var)
            .map(|v| v.name)
            .collect();
        let mut values = vec![];
        for name in names {
            let outer = self.scopes.list[f.scope as usize].find(name);
            if outer.is_some_and(|v| matches!(v.kind, VarKind::Param | VarKind::Var)) {
                let r = self.temp();
                self.load(name, Some(r));
                values.push((name, r));
            }
        }
        self.enter(f.body_scope);
        self.init_vars(f.body_scope);
        for (name, r) in values {
            self.init(name, r);
        }
    }
    /// Make the functions that a block declares.
    pub(super) fn instantiate<'a>(&mut self, body: impl Iterator<Item = &'a Stmt>) -> Out {
        let mut made: Vec<&Func> = vec![];
        for s in body {
            let mut s = s;
            while let St::Labeled(_, inner) | St::ExportDecl(inner, _) = &s.kind {
                s = inner;
            }
            if let St::Function(f, _) = &s.kind {
                made.retain(|old| old.name != f.name);
                made.push(f);
            }
        }
        for f in made {
            let Some(name) = f.name else { continue };
            let mark = self.f.next;
            let r = self.temp();
            self.at(f.start);
            self.closure(f, None, r)?;
            self.init(name, r);
            self.f.next = mark;
        }
        Ok(())
    }

    // Classes.

    pub(super) fn class(&mut self, c: &Class, name: Option<StrId>, d: R) -> Out {
        let back = self.enter(c.scope);
        let strict = std::mem::replace(&mut self.f.strict, true);
        let begin = self.f.ops.len() as u32;
        let name = match c.name.or(name) {
            Some(name) if name == names::star_default => names::default,
            Some(name) => name,
            None => names::empty,
        };
        let privates: Vec<_> = c.hidden.to_vec();
        for hidden in privates {
            if self.heap.str(hidden).get(0) == Some(u16::from(b'#')) {
                let mark = self.f.next;
                let r = self.temp();
                let k = self.name(hidden);
                self.emit(Op::NewPrivate(r, k));
                self.init(hidden, r);
                self.f.next = mark;
            }
        }
        // The constructor, and its prototype.
        let class = self.temps(2);
        let proto = class + 1;
        let parent = match &c.parent {
            Some(e) => {
                let r = self.temp();
                self.expr(e, r)?;
                self.at(e.pos);
                r
            }
            None => R::MAX,
        };
        let mut code = match &c.constructor {
            Some(f) => self.function_code(f, Some(name))?,
            None => self.plain_constructor(c, name)?,
        };
        (code.start, code.end) = (c.start, c.end);
        let k = self.add_function(Rc::new(code));
        self.emit(Op::Class(class, parent, k));
        for member in &c.members {
            let mark = self.f.next;
            self.at(member.pos);
            let home = if member.is_static { class } else { proto };
            let (f, part) = match &member.kind {
                MemberKind::Method(f) => (f, 0),
                MemberKind::Getter(f) => (f, 1),
                MemberKind::Setter(f) => (f, 2),
                MemberKind::FieldKey(hidden) => {
                    let k = self.key(&member.key)?;
                    self.init(*hidden, k);
                    self.f.next = mark;
                    continue;
                }
            };
            let k = self.key(&member.key)?;
            let r = self.member(home, &member.key, k, f, part)?;
            match (&member.key, member.hidden) {
                (_, Some(hidden)) => self.init(hidden, r),
                (PropKey::Private(_), None) => {
                    self.emit(Op::DefPrivate(class, k, r, part));
                }
                _ => {
                    self.emit(Op::DefMember(home, k, r, part));
                }
            }
            self.f.next = mark;
        }
        if let Some(own) = c.name {
            self.init(own, class);
        }
        if let Some(f) = &c.fields {
            let r = self.temp();
            self.closure(f, None, r)?;
            self.emit(Op::SetHome(r, proto));
            self.emit(Op::SetFields(class, r));
        }
        if let Some(f) = &c.statics {
            let r = self.temps(2);
            self.closure(f, None, r)?;
            self.emit(Op::SetHome(r, class));
            self.move_to(r + 1, class);
            self.emit(Op::Call(r, r, 0));
        }
        if !strict {
            self.f.heads.push((begin, self.f.ops.len() as u32));
        }
        self.f.strict = strict;
        self.leave_with(back, class, d);
        Ok(())
    }
    /// Leave a scope and take a value along.
    fn leave_with(&mut self, back: (ScopeNo, u32), r: R, d: R) {
        self.move_to(d, r);
        self.leave(back);
    }
    /// The constructor of a class that has none.
    fn plain_constructor(&mut self, c: &Class, name: StrId) -> Out<Code> {
        let kind = if c.parent.is_some() {
            FuncKind::Derived
        } else {
            FuncKind::Base
        };
        let state = State::new(self.f.scope, kind, true);
        let outer = std::mem::replace(&mut self.f, state);
        self.f.pos = c.start;
        let r = self.temp();
        if kind == FuncKind::Derived {
            self.f.keeps_args = true;
            self.emit(Op::SuperForward(r));
        } else {
            self.emit(Op::Undef(r));
        }
        self.emit(Op::Return(r));
        let code = self.finish(name, c.start, c.end);
        self.f = outer;
        code
    }
}
