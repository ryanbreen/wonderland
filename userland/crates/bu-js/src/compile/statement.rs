//! Statements.
use super::*;

impl Compiler<'_> {
    pub(super) fn statements(&mut self, body: &[Stmt]) -> Out {
        body.iter().try_for_each(|s| self.statement(s))
    }
    fn statement(&mut self, s: &Stmt) -> Out {
        let mark = self.f.next;
        self.at(s.pos);
        self.labeled(s, vec![])?;
        self.f.next = mark;
        Ok(())
    }
    /// The value of a script or an eval is that of its last statement that has one.
    fn no_value(&mut self) {
        if let Some(d) = self.f.completion {
            self.emit(Op::Undef(d));
        }
    }
    fn block(&mut self, block: &Block) -> Out {
        let back = self.enter(block.scope);
        self.instantiate(block.body.iter())?;
        self.statements(&block.body)?;
        self.leave(back);
        Ok(())
    }
    pub(super) fn return_value(&mut self, e: &Expr) -> Out {
        let is_free = |t: &Target| {
            !matches!(
                t,
                Target::Finally { .. } | Target::Iter { .. } | Target::Loop { iter: Some(_), .. }
            )
        };
        let plain = !self.f.is_async
            && !self.f.generator
            && !matches!(
                self.f.kind,
                FuncKind::Base | FuncKind::Derived | FuncKind::Fields
            );
        if plain && self.f.strict && self.f.regions.is_empty() && self.f.targets.iter().all(is_free)
        {
            return self.tail(e);
        }
        let mut r = self.value(e)?;
        self.at(e.pos);
        if self.f.is_async && self.f.generator {
            let d = self.temp();
            self.emit(Op::Await(d, r));
            r = d;
        } else if !self.f.targets.is_empty() && self.f.regs.values().any(|at| *at == r) {
            // What runs on the way out must not change it.
            let d = self.temp();
            self.move_to(d, r);
            r = d;
        }
        self.exit(Exit::Return, r);
        Ok(())
    }
    /// A statement and the labels in front of it.
    fn labeled(&mut self, s: &Stmt, mut labels: Vec<Name>) -> Out {
        match &s.kind {
            St::Empty | St::Import(_) | St::ExportNames(_) | St::ExportFrom(_) => {}
            St::ImportNow(e, names) => {
                let module = self.value(e)?;
                for (there, here, pos) in names {
                    let mut value = module;
                    if let Some(name) = there {
                        value = self.temp();
                        let k = self.name(*name);
                        self.at(*pos);
                        self.emit(Op::GetExport(value, module, k));
                    }
                    self.init(*here, value);
                }
            }
            St::Debugger => {
                self.emit(Op::Debugger);
            }
            St::Expr(e) => match self.f.completion {
                Some(d) => {
                    self.expr(e, d)?;
                    self.dropped(e, d);
                }
                None => self.effect(e)?,
            },
            St::Decl(kind, list) => {
                for (pat, value, pos) in list {
                    self.at(*pos);
                    self.declaration(*kind, pat, value.as_ref())?;
                }
            }
            St::Function(f, both) => {
                if let (Some(name), true) = (f.name, *both) {
                    let r = self.load(name, None);
                    match self.resolve_from(name, true) {
                        Place::Global | Place::Dynamic => {
                            let k = self.name(name);
                            self.emit(Op::SetVar(r, k));
                        }
                        place => self.write_to(place, name, r),
                    }
                }
            }
            St::Class(c) => {
                let r = self.temp();
                self.class(c, None, r)?;
                if let Some(name) = c.name {
                    self.init(name, r);
                }
            }
            St::Return(None) => {
                let r = self.temp();
                self.emit(Op::Undef(r));
                self.exit(Exit::Return, r);
            }
            St::Return(Some(e)) => self.return_value(e)?,
            St::If(test, yes, no) => {
                self.no_value();
                let jumps = self.branch(test, false)?;
                self.statement(yes)?;
                match no {
                    Some(no) => {
                        let end = self.emit(Op::Jmp(0));
                        self.land(jumps);
                        self.statement(no)?;
                        self.land([end]);
                    }
                    None => self.land(jumps),
                }
            }
            St::For(init, test, step, body, scope) => {
                self.no_value();
                let back = self.enter(*scope);
                if let Some(init) = init {
                    let kept = std::mem::take(&mut self.f.completion);
                    self.statement(init)?;
                    self.f.completion = kept;
                }
                let copies = self.scopes.list[*scope as usize].env.is_some();
                if copies {
                    self.emit(Op::CopyEnv);
                }
                let start = test.as_ref().map(|_| self.emit(Op::Jmp(0)));
                self.loop_target(labels);
                let top = self.here();
                self.statement(body)?;
                self.continues();
                if copies {
                    self.emit(Op::CopyEnv);
                }
                if let Some(e) = step {
                    self.effect(e)?;
                }
                self.land(start);
                self.back_to(top, test.as_ref())?;
                self.breaks();
                self.leave(back);
            }
            St::While(test, body) => {
                self.no_value();
                let start = self.emit(Op::Jmp(0));
                self.loop_target(labels);
                let top = self.here();
                self.statement(body)?;
                self.continues();
                self.land([start]);
                self.back_to(top, Some(test))?;
                self.breaks();
            }
            St::DoWhile(body, test) => {
                self.no_value();
                self.loop_target(labels);
                let top = self.here();
                self.statement(body)?;
                self.continues();
                self.back_to(top, Some(test))?;
                self.breaks();
            }
            St::ForIn(head, from, body, scopes) => {
                self.for_each(head, from, body, *scopes, labels, None)?
            }
            St::ForOf(head, from, body, scopes, waits) => {
                self.for_each(head, from, body, *scopes, labels, Some(*waits))?
            }
            St::Block(block) => {
                if labels.is_empty() {
                    return self.block(block);
                }
                self.block_target(labels, false);
                self.block(block)?;
                self.breaks();
            }
            St::Break(name) => {
                let find = |t: &Target| match (t, name) {
                    (Target::Loop { labels, .. } | Target::Block { labels, .. }, Some(name)) => {
                        labels.contains(name)
                    }
                    (Target::Loop { .. }, None) => true,
                    (Target::Block { is_switch, .. }, None) => *is_switch,
                    _ => false,
                };
                if let Some(at) = self.f.targets.iter().rposition(find) {
                    self.exit(Exit::Break(at), 0);
                }
            }
            St::Continue(name) => {
                let find = |t: &Target| match (t, name) {
                    (Target::Loop { labels, .. }, Some(name)) => labels.contains(name),
                    (Target::Loop { .. }, None) => true,
                    _ => false,
                };
                if let Some(at) = self.f.targets.iter().rposition(find) {
                    self.exit(Exit::Continue(at), 0);
                }
            }
            St::Throw(e) => {
                let r = self.value(e)?;
                self.at(s.pos);
                self.emit(Op::Throw(r));
            }
            St::Try(body, catch, finally) => {
                self.no_value();
                match finally {
                    Some(finally) => self.finally(body, catch.as_deref(), finally)?,
                    None => self.guarded(body, catch.as_deref())?,
                }
            }
            St::Switch(value, cases, scope) => {
                self.no_value();
                let v = self.temp();
                self.expr(value, v)?;
                let back = self.enter(*scope);
                self.instantiate(cases.iter().flat_map(|c| c.1.iter()))?;
                self.block_target(labels, true);
                let mut jumps = vec![];
                for (test, _) in cases {
                    let mark = self.f.next;
                    jumps.push(match test {
                        Some(e) => {
                            let r = self.value(e)?;
                            Some(self.emit(Op::JStrictEq(v, r, 0)))
                        }
                        None => None,
                    });
                    self.f.next = mark;
                }
                let other = self.emit(Op::Jmp(0));
                let mut has_default = false;
                for ((_, body), jump) in cases.iter().zip(jumps) {
                    has_default |= jump.is_none();
                    self.land([jump.unwrap_or(other)]);
                    self.statements(body)?;
                }
                if !has_default {
                    self.land([other]);
                }
                self.breaks();
                self.leave(back);
            }
            St::Labeled(name, body) => {
                labels.push(*name);
                let own = matches!(
                    body.kind,
                    St::For(..)
                        | St::ForIn(..)
                        | St::ForOf(..)
                        | St::While(..)
                        | St::DoWhile(..)
                        | St::Block(_)
                        | St::Switch(..)
                        | St::Labeled(..)
                );
                self.at(body.pos);
                if own {
                    return self.labeled(body, labels);
                }
                self.block_target(labels, false);
                self.labeled(body, vec![])?;
                self.breaks();
            }
            St::With(object, body, scope) => {
                self.no_value();
                let r = self.value(object)?;
                self.at(object.pos);
                self.emit(Op::PushWith(r));
                let outer = std::mem::replace(&mut self.f.scope, *scope);
                self.f.pushed.push(*scope);
                self.f.targets.push(Target::Env);
                self.statement(body)?;
                self.f.targets.pop();
                self.f.pushed.pop();
                self.f.scope = outer;
                self.emit(Op::PopEnv);
            }
            St::ExportDecl(inner, _) => self.labeled(inner, vec![])?,
            St::ExportDefault(e) => {
                let r = self.temp();
                self.named(e, r, names::default)?;
                self.init(names::star_default, r);
            }
            St::Field(key, value) => {
                let this = self.this(None);
                self.field(this, key, value.as_ref())?;
            }
            St::PrivateMethod(name, hidden, part) => {
                let this = self.this(None);
                let k = self.load(*name, None);
                let f = self.load(*hidden, None);
                self.emit(Op::DefPrivate(this, k, f, *part));
            }
            St::StaticBlock(f) => {
                let r = self.temps(2);
                self.closure(f, None, r)?;
                self.emit(Op::CopyHome(r));
                self.this(Some(r + 1));
                self.emit(Op::Call(r, r, 0));
            }
        }
        Ok(())
    }
    fn declaration(&mut self, kind: DeclKind, pat: &Pat, value: Option<&Expr>) -> Out {
        let mark = self.f.next;
        let init = kind != DeclKind::Var;
        match (pat, value) {
            (Pat::Name(name, pos), Some(e)) => {
                let var = self.scopes.list[self.f.scope as usize].find(*name);
                let early = var.is_none_or(|v| v.checked);
                match self.resolve(*name) {
                    Place::Reg(r, ..) if init => {
                        self.into_local(e, r, *name, !early)?;
                        self.init(*name, r);
                    }
                    Place::Reg(r, _, false) => self.into_local(e, r, *name, false)?,
                    Place::Dynamic if !init => {
                        // The place is found before the value, which can change it.
                        let dest = self.reference(pat, &[e])?;
                        let r = self.temp();
                        self.named(e, r, *name)?;
                        self.store(dest, r);
                    }
                    _ => {
                        let r = self.temp();
                        self.named(e, r, *name)?;
                        self.at(*pos);
                        self.pattern(pat, r, init)?;
                    }
                }
            }
            (Pat::Name(name, _), None) => {
                if init {
                    let r = self.temp();
                    self.emit(Op::Undef(r));
                    self.init(*name, r);
                }
            }
            (_, Some(e)) => {
                let r = self.temp();
                self.expr(e, r)?;
                self.pattern(pat, r, init)?;
            }
            _ => {}
        }
        self.f.next = mark;
        Ok(())
    }

    // Loops.

    fn loop_target(&mut self, labels: Vec<Name>) {
        self.f.targets.push(Target::Loop {
            labels,
            breaks: vec![],
            continues: vec![],
            iter: None,
            region: 0,
        });
    }
    fn block_target(&mut self, labels: Vec<Name>, is_switch: bool) {
        self.f.targets.push(Target::Block {
            labels,
            breaks: vec![],
            is_switch,
        });
    }
    fn continues(&mut self) {
        if let Some(Target::Loop { continues, .. }) = self.f.targets.last_mut() {
            let jumps = std::mem::take(continues);
            self.land(jumps);
        }
    }
    fn breaks(&mut self) {
        if let Some(Target::Loop { breaks, .. } | Target::Block { breaks, .. }) =
            self.f.targets.pop()
        {
            self.land(breaks);
        }
    }
    fn back_to(&mut self, top: To, test: Option<&Expr>) -> Out {
        match test {
            Some(e) => {
                for jump in self.branch(e, true)? {
                    self.aim(jump, top);
                }
            }
            None => {
                self.emit(Op::Jmp(top));
            }
        }
        Ok(())
    }
    /// `for` with `in`, or with `of` and perhaps `await`.
    fn for_each(
        &mut self,
        head: &ForHead,
        from: &Expr,
        body: &Stmt,
        scopes: [ScopeNo; 2],
        labels: Vec<Name>,
        of: Option<bool>,
    ) -> Out {
        self.no_value();
        if let ForHead::Decl(DeclKind::Var, pat, Some(value)) = head {
            self.declaration(DeclKind::Var, pat, Some(value))?;
        }
        let it = self.temps(3);
        let back = self.enter(scopes[0]);
        self.expr(from, it)?;
        self.leave(back);
        self.f.next = u32::from(it) + 3;
        self.at(from.pos);
        let waits = of == Some(true);
        self.emit(match of {
            None => Op::ForIn(it, it),
            Some(false) => Op::GetIter(it, it),
            Some(true) => Op::GetAsyncIter(it, it),
        });
        let error = self.temps(2);
        let region = self.f.regions.len();
        self.f.targets.push(Target::Loop {
            labels,
            breaks: vec![],
            continues: vec![],
            iter: of.map(|waits| (it, waits)),
            region,
        });
        if of.is_some() {
            self.protect(error);
        }
        let v = self.temp();
        let top = self.here();
        self.at(from.pos);
        let done = match of {
            None => self.emit(Op::ForInNext(v, it, 0)),
            Some(false) => self.emit(Op::IterNext(v, it, 0)),
            Some(true) => {
                self.emit(Op::IterCall(v, it));
                self.emit(Op::Await(v, v));
                self.emit(Op::IterResult(v, 0))
            }
        };
        if let (Some(region), true) = (self.f.regions.last_mut(), of.is_some()) {
            region.start = self.f.ops.len();
        }
        let back = self.enter(scopes[1]);
        match head {
            ForHead::Decl(kind, pat, _) => self.pattern(pat, v, *kind != DeclKind::Var)?,
            ForHead::Pat(pat) => self.pattern(pat, v, false)?,
        }
        self.statement(body)?;
        self.leave(back);
        self.continues();
        let region = of.map(|_| self.unprotect());
        self.emit(Op::Jmp(top));
        if let Some(region) = region {
            self.handle(region);
            self.close_quietly(it, waits);
            self.emit(Op::Throw(error));
        }
        self.breaks();
        self.land([done]);
        Ok(())
    }

    // Errors.

    /// A block and its `catch`.
    fn guarded(&mut self, body: &Block, catch: Option<&Catch>) -> Out {
        let Some(catch) = catch else {
            return self.block(body);
        };
        let error = self.temps(2);
        self.protect(error);
        self.block(body)?;
        let region = self.unprotect();
        let end = self.emit(Op::Jmp(0));
        self.handle(region);
        self.no_value();
        let back = self.enter(catch.scope);
        if let Some(pat) = &catch.param {
            self.pattern(pat, error, true)?;
        }
        self.block(&catch.body)?;
        self.leave(back);
        self.land([end]);
        Ok(())
    }
    fn finally(&mut self, body: &Block, catch: Option<&Catch>, finally: &Block) -> Out {
        // How the block ended: 0 at its end, 1 with an error, and more for the ways out.
        let kind = self.temps(2);
        let error = self.temps(2);
        self.f.targets.push(Target::Finally {
            kind,
            exits: vec![],
            jumps: vec![],
        });
        self.protect(error);
        self.guarded(body, catch)?;
        let region = self.unprotect();
        let Some(Target::Finally { exits, jumps, .. }) = self.f.targets.pop() else {
            return Ok(());
        };
        self.emit(Op::Int(kind, 0));
        let normal = self.emit(Op::Jmp(0));
        self.handle(region);
        self.emit(Op::Int(kind, 1));
        self.move_to(kind + 1, error);
        self.land(jumps);
        self.land([normal]);
        let kept = self.f.completion.map(|d| {
            let r = self.temp();
            self.move_to(r, d);
            (d, r)
        });
        self.no_value();
        self.block(finally)?;
        if let Some((d, r)) = kept {
            self.move_to(d, r);
        }
        let mut next = vec![];
        for (i, exit) in exits.iter().enumerate() {
            let there = self.emit(Op::JIs(kind, i as u16 + 2, 0));
            next.push((there, *exit));
        }
        let end = self.emit(Op::JIs(kind, 0, 0));
        self.emit(Op::Throw(kind + 1));
        for (there, exit) in next {
            self.land([there]);
            self.exit(exit, kind + 1);
        }
        self.land([end]);
        Ok(())
    }
}
