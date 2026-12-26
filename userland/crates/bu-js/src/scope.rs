//! Where each name is declared, and which variables outlive the registers of a function,
//! because a closure, an eval, or a `with` sees them. Early errors about names are here too.
use crate::{
    ast::*,
    heap::{Map, NameKind},
    lexer::{fail, Parsed},
    names,
    parser::names_of,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScopeKind {
    /// The top of a function: its parameters and, unless those have expressions, its body.
    Function,
    /// The top of an arrow function, whose `this` is that of the code around it.
    Arrow,
    /// The body of a function whose parameters have expressions.
    Body,
    Block,
    Catch,
    Switch,
    Class,
    With,
    /// A script, whose names are properties of the global object or global variables.
    Script,
    Module,
    Eval,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VarKind {
    Var,
    Param,
    Let,
    Const,
    /// A function in a block.
    BlockFunction,
    /// The name of a function expression in itself.
    Own,
    Import,
    /// `this`, `new.target`, and the function itself, under names that no program can write.
    Special,
    /// The parameter of a catch that is a plain name, which `var` can repeat.
    Catch,
}
impl VarKind {
    pub fn is_lexical(self) -> bool {
        matches!(
            self,
            VarKind::Let | VarKind::Const | VarKind::BlockFunction | VarKind::Import
        )
    }
    /// Whether reading it can come before its declaration.
    pub fn has_dead_zone(self) -> bool {
        matches!(self, VarKind::Let | VarKind::Const | VarKind::Import)
    }
    pub fn name_kind(self) -> NameKind {
        match self {
            VarKind::Let | VarKind::BlockFunction => NameKind::Let,
            VarKind::Const => NameKind::Const,
            VarKind::Own => NameKind::Own,
            VarKind::Import => NameKind::Import,
            _ => NameKind::Var,
        }
    }
}
pub struct Var {
    pub name: Name,
    pub kind: VarKind,
    /// It lives in the environment of its scope.
    pub captured: bool,
    /// Its place there.
    pub slot: u32,
    /// Something may read it before its declaration.
    pub checked: bool,
    /// Whether it has no value before its declaration.
    pub zone: bool,
    /// The pass has gone past its declaration.
    live: bool,
}
pub struct Scope {
    pub kind: ScopeKind,
    pub parent: Option<ScopeNo>,
    pub vars: Vec<Var>,
    pub map: Map<Name, u32>,
    /// Its variables are looked up by name while the program runs.
    pub dynamic: bool,
    /// A sloppy eval can add variables to it.
    pub grows: bool,
    /// How many variables its environment has, or None when it has no environment.
    pub env: Option<u32>,
    pub strict: bool,
}
impl Scope {
    pub fn find(&self, name: Name) -> Option<&Var> {
        self.map.get(&name).map(|i| &self.vars[*i as usize])
    }
    /// Whether a function ends here, for the code inside it.
    pub fn is_function(&self) -> bool {
        matches!(self.kind, ScopeKind::Function | ScopeKind::Arrow)
    }
    pub fn is_var_scope(&self) -> bool {
        matches!(
            self.kind,
            ScopeKind::Function
                | ScopeKind::Arrow
                | ScopeKind::Body
                | ScopeKind::Script
                | ScopeKind::Module
                | ScopeKind::Eval
        )
    }
}

pub struct Scopes {
    pub list: Vec<Scope>,
    at: ScopeNo,
    /// Direct eval: names that are nowhere here may be in the code around it.
    pub direct: bool,
    /// The private names that the code around an eval knows.
    privates: Vec<Name>,
}

/// What a program is, for its names.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Goal {
    Script,
    Module,
    /// Whether it is direct, and whether its variables stay inside.
    Eval {
        direct: bool,
        strict: bool,
    },
}

impl Scopes {
    fn new() -> Self {
        Self {
            list: vec![],
            at: 0,
            direct: false,
            privates: vec![],
        }
    }
    pub fn program(program: &mut Program, goal: Goal, privates: Vec<Name>) -> Parsed<Self> {
        let mut s = Self::new();
        s.privates = privates;
        let kind = match goal {
            Goal::Script => ScopeKind::Script,
            Goal::Module => ScopeKind::Module,
            Goal::Eval { direct, .. } => {
                s.direct = direct;
                ScopeKind::Eval
            }
        };
        program.scope = s.push(kind, program.strict);
        if goal == Goal::Module {
            s.declare(names::special_this, VarKind::Special, 0)?;
        }
        let own_vars = !matches!(goal, Goal::Eval { strict: false, .. });
        if own_vars {
            for (name, pos) in &program.vars {
                s.declare_var(*name, *pos)?;
            }
        }
        if !program.strict {
            for name in s.hoist(&mut program.body, &[])? {
                if own_vars {
                    s.declare_var(name, 0)?;
                } else {
                    program.vars.push((name, 0));
                }
            }
        }
        s.declarations(&program.body, own_vars)?;
        if !own_vars {
            // A `var` cannot pass a `let` of the same text on its way out.
            for (name, pos) in &program.vars {
                if s.list[0].find(*name).is_some_and(|v| v.kind.is_lexical()) {
                    return fail("this name is declared twice", *pos);
                }
            }
        }
        s.statements(&mut program.body)?;
        if goal == Goal::Module {
            s.check_exports(&program.body)?;
            s.list[0].vars.iter_mut().for_each(|v| v.captured = true);
        }
        s.finish();
        Ok(s)
    }
    /// A function on its own, as the `Function` constructor makes it.
    pub fn function_alone(f: &mut Func) -> Parsed<Self> {
        let mut s = Self::new();
        s.push(ScopeKind::Script, false);
        s.function(f)?;
        s.finish();
        Ok(s)
    }
    fn push(&mut self, kind: ScopeKind, strict: bool) -> ScopeNo {
        let parent = (!self.list.is_empty()).then_some(self.at);
        self.list.push(Scope {
            kind,
            parent,
            vars: vec![],
            map: Map::default(),
            dynamic: false,
            grows: false,
            env: None,
            strict,
        });
        self.at = self.list.len() as ScopeNo - 1;
        self.at
    }
    fn enter(&mut self, kind: ScopeKind) -> ScopeNo {
        let strict = self.scope().strict;
        self.push(kind, strict)
    }
    fn leave(&mut self) {
        self.at = self.scope().parent.unwrap_or(0);
    }
    fn scope(&mut self) -> &mut Scope {
        &mut self.list[self.at as usize]
    }
    /// Give each captured variable its place.
    fn finish(&mut self) {
        for scope in &mut self.list {
            let mut count = 0;
            for var in &mut scope.vars {
                if scope.dynamic {
                    var.captured = true;
                }
                if var.captured {
                    var.slot = count;
                    count += 1;
                }
            }
            let has_env = count > 0 || scope.kind == ScopeKind::With || scope.grows;
            // The names of a script are those of the global object.
            if has_env && scope.kind != ScopeKind::Script {
                scope.env = Some(count);
            }
        }
    }

    // Declarations.

    fn declare(&mut self, name: Name, kind: VarKind, pos: u32) -> Parsed<()> {
        let is_strict = self.scope().strict;
        let scope = self.scope();
        if let Some(old) = scope.find(name) {
            let functions = kind == VarKind::BlockFunction && old.kind == kind && !is_strict;
            if (kind.is_lexical() || old.kind.is_lexical()) && !functions {
                return fail("this name is declared twice", pos);
            }
            return Ok(());
        }
        let at = scope.vars.len() as u32;
        scope.map.insert(name, at);
        scope.vars.push(Var {
            name,
            kind,
            captured: false,
            slot: 0,
            checked: false,
            zone: kind.has_dead_zone(),
            live: !kind.has_dead_zone() && kind != VarKind::Special,
        });
        Ok(())
    }
    fn declare_var(&mut self, name: Name, pos: u32) -> Parsed<()> {
        self.declare(name, VarKind::Var, pos)
    }
    /// What the statements of a block declare. At the top of a function, functions are
    /// variables like those of `var`.
    fn declarations(&mut self, body: &[Stmt], top: bool) -> Parsed<()> {
        for s in body {
            let mut s = s;
            while let St::Labeled(_, inner) = &s.kind {
                s = inner;
            }
            if let St::ExportDecl(inner) = &s.kind {
                s = inner;
            }
            match &s.kind {
                St::Decl(kind @ (DeclKind::Let | DeclKind::Const), list) => {
                    let kind = match kind {
                        DeclKind::Const => VarKind::Const,
                        _ => VarKind::Let,
                    };
                    for (pat, ..) in list {
                        self.declare_pattern(pat, kind)?;
                    }
                }
                St::Class(class) => {
                    if let Some(name) = class.name {
                        self.declare(name, VarKind::Let, s.pos)?;
                    }
                }
                St::Function(f, _) => {
                    let Some(name) = f.name else { continue };
                    let kind = self.scope().kind;
                    if kind == ScopeKind::Eval && !top {
                        // The variable is one of the code around the eval.
                        let clash = self.scope().find(name).is_some();
                        if clash {
                            return fail("this name is declared twice", s.pos);
                        }
                    } else if top && kind != ScopeKind::Module {
                        self.declare(name, VarKind::Var, s.pos)?;
                    } else {
                        let plain = !f.is_async && !f.generator;
                        if !plain && self.scope().find(name).is_some() {
                            return fail("this name is declared twice", s.pos);
                        }
                        self.declare(name, VarKind::BlockFunction, s.pos)?;
                    }
                }
                St::Import(import) => {
                    for (_, name, pos) in &import.names {
                        self.declare(*name, VarKind::Import, *pos)?;
                    }
                }
                St::ExportDefault(_) => {
                    self.declare(names::star_default, VarKind::Let, s.pos)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn declare_pattern(&mut self, pat: &Pat, kind: VarKind) -> Parsed<()> {
        let mut list = vec![];
        names_of(pat, &mut list);
        for (name, pos) in list {
            self.declare(name, kind, pos)?;
        }
        Ok(())
    }
    /// The functions in blocks of a sloppy body that are variables of the function as well
    /// (section B.3.2). `taken` has the names of its parameters.
    fn hoist(&mut self, body: &mut [Stmt], taken: &[Name]) -> Parsed<Vec<Name>> {
        let mut found = vec![];
        let mut lexical = vec![];
        lexical_names(body, &mut lexical);
        // Functions at the top are variables already, and hide nothing.
        let tops: Vec<Name> = lexical
            .iter()
            .filter(|(_, function)| !function)
            .map(|(name, _)| *name)
            .collect();
        let mut stack = vec![tops];
        for s in body {
            hoist_nested(s, &mut stack, taken, &mut found);
        }
        Ok(found)
    }
    /// Every name that a module exports exists, and no two exports have one name.
    fn check_exports(&mut self, body: &[Stmt]) -> Parsed<()> {
        let mut seen = vec![];
        let mut add = |name, pos| {
            if seen.contains(&name) {
                return fail("a module exports this name twice", pos);
            }
            seen.push(name);
            Ok(())
        };
        for s in body {
            match &s.kind {
                St::ExportNames(list) => {
                    for (from, to) in list {
                        if self.list[0].find(*from).is_none() {
                            return fail("a module exports what it does not declare", s.pos);
                        }
                        add(*to, s.pos)?;
                    }
                }
                St::ExportFrom(from) => {
                    for (_, to) in &from.names {
                        add(*to, s.pos)?;
                    }
                }
                St::ExportDecl(inner) => {
                    for name in declared_names(inner) {
                        let name = if name == names::star_default {
                            names::default
                        } else {
                            name
                        };
                        add(name, s.pos)?;
                    }
                }
                St::ExportDefault(_) => add(names::default, s.pos)?,
                _ => {}
            }
        }
        Ok(())
    }

    // References.

    fn reference(&mut self, name: Name) {
        let mut at = self.at as usize;
        let mut outside = false;
        let mut dynamic = false;
        loop {
            let scope = &mut self.list[at];
            if let Some(i) = scope.map.get(&name) {
                let var = &mut scope.vars[*i as usize];
                var.captured |= outside || dynamic;
                var.checked |= !var.live || outside || scope.kind == ScopeKind::Switch;
                scope.dynamic |= dynamic;
                return;
            }
            if scope.kind == ScopeKind::Function && (name == names::arguments || is_special(name)) {
                scope.map.insert(name, scope.vars.len() as u32);
                scope.vars.push(Var {
                    name,
                    kind: if name == names::arguments {
                        VarKind::Var
                    } else {
                        VarKind::Special
                    },
                    captured: outside || dynamic,
                    slot: 0,
                    checked: true,
                    zone: false,
                    live: true,
                });
                scope.dynamic |= dynamic;
                return;
            }
            dynamic |= scope.kind == ScopeKind::With || scope.grows;
            outside |= scope.is_function();
            match scope.parent {
                Some(parent) => at = parent as usize,
                None => return,
            }
        }
    }
    /// A direct eval sees every variable around it.
    fn eval_call(&mut self) {
        for name in [
            names::arguments,
            names::special_this,
            names::special_target,
            names::special_function,
        ] {
            self.reference(name);
        }
        let mut at = Some(self.at);
        while let Some(i) = at {
            let scope = &mut self.list[i as usize];
            scope.dynamic = true;
            scope.vars.iter_mut().for_each(|v| v.checked = true);
            at = scope.parent;
        }
    }
    fn private(&mut self, name: Name, pos: u32) -> Parsed<()> {
        let mut at = Some(self.at);
        while let Some(i) = at {
            if self.list[i as usize].map.contains_key(&name) {
                self.reference(name);
                return Ok(());
            }
            at = self.list[i as usize].parent;
        }
        if self.privates.contains(&name) {
            return Ok(());
        }
        fail("no class around this has such a private name", pos)
    }
    fn set_live(&mut self, name: Name) {
        let scope = self.scope();
        if let Some(i) = scope.map.get(&name) {
            scope.vars[*i as usize].live = true;
        }
    }
    fn set_pattern_live(&mut self, pat: &Pat) {
        let mut list = vec![];
        names_of(pat, &mut list);
        list.iter().for_each(|(name, _)| self.set_live(*name));
    }

    // The walk.

    fn block(&mut self, block: &mut Block) -> Parsed<()> {
        block.scope = self.enter(ScopeKind::Block);
        self.declarations(&block.body, false)?;
        self.statements(&mut block.body)?;
        self.leave();
        Ok(())
    }
    fn statements(&mut self, body: &mut [Stmt]) -> Parsed<()> {
        body.iter_mut().try_for_each(|s| self.statement(s))
    }
    /// A `var` cannot pass a variable of a block with the same name.
    fn check_var(&mut self, name: Name, pos: u32) -> Parsed<()> {
        let mut at = self.at;
        loop {
            let scope = &self.list[at as usize];
            if scope.find(name).is_some_and(|v| v.kind.is_lexical())
                || scope.kind == ScopeKind::Catch
                    && scope.find(name).is_some_and(|v| v.kind != VarKind::Catch)
            {
                return fail("this name is declared twice", pos);
            }
            if scope.is_var_scope() {
                return Ok(());
            }
            at = scope.parent.unwrap_or(0);
        }
    }
    fn statement(&mut self, s: &mut Stmt) -> Parsed<()> {
        let pos = s.pos;
        match &mut s.kind {
            St::Empty | St::Debugger | St::Break(_) | St::Continue(_) => {}
            St::Import(_) | St::ExportNames(_) | St::ExportFrom(_) => {}
            St::Expr(e) | St::Throw(e) => self.expr(e)?,
            St::Decl(kind, list) => {
                for (pat, value, _) in list {
                    if *kind == DeclKind::Var {
                        let mut names = vec![];
                        names_of(pat, &mut names);
                        for (name, pos) in names {
                            self.check_var(name, pos)?;
                        }
                    }
                    if let Some(value) = value {
                        self.expr(value)?;
                    }
                    self.pattern(pat)?;
                    if *kind != DeclKind::Var {
                        self.set_pattern_live(pat);
                    }
                }
            }
            St::Function(f, _) => {
                if let Some(name) = f.name {
                    self.reference(name);
                }
                self.function(f)?;
            }
            St::Class(class) => {
                self.class(class)?;
                if let Some(name) = class.name {
                    self.reference(name);
                    self.set_live(name);
                }
            }
            St::Return(value) => {
                if let Some(e) = value {
                    self.expr(e)?;
                }
            }
            St::If(test, yes, no) => {
                self.expr(test)?;
                self.statement(yes)?;
                if let Some(no) = no {
                    self.statement(no)?;
                }
            }
            St::For(init, test, step, body, scope) => {
                *scope = self.enter(ScopeKind::Block);
                if let Some(init) = init {
                    self.declarations(std::slice::from_ref(init), false)?;
                    self.statement(init)?;
                }
                for e in [test, step].into_iter().flatten() {
                    self.expr(e)?;
                }
                self.statement(body)?;
                self.leave();
            }
            St::ForIn(head, from, body, scopes) => {
                self.for_each(head, from, body, scopes, false)?
            }
            St::ForOf(head, from, body, scopes, _) => {
                self.for_each(head, from, body, scopes, true)?
            }
            St::While(test, body) => {
                self.expr(test)?;
                self.statement(body)?;
            }
            St::DoWhile(body, test) => {
                self.statement(body)?;
                self.expr(test)?;
            }
            St::Block(block) => self.block(block)?,
            St::Try(body, catch, finally) => {
                self.block(body)?;
                if let Some(catch) = catch {
                    catch.scope = self.enter(ScopeKind::Catch);
                    if let Some(pat) = &mut catch.param {
                        let kind = match pat {
                            Pat::Name(..) => VarKind::Catch,
                            _ => VarKind::Param,
                        };
                        let mut names = vec![];
                        names_of(pat, &mut names);
                        for (name, pos) in &names {
                            if self.scope().find(*name).is_some() {
                                return fail("this name is declared twice", *pos);
                            }
                            self.declare(*name, kind, *pos)?;
                        }
                        self.pattern(pat)?;
                        let mut own = vec![];
                        lexical_names(&catch.body.body, &mut own);
                        for (name, _) in own {
                            if self.scope().find(name).is_some() {
                                return fail("this name is declared twice", pos);
                            }
                        }
                    }
                    self.block(&mut catch.body)?;
                    self.leave();
                }
                if let Some(finally) = finally {
                    self.block(finally)?;
                }
            }
            St::Switch(value, cases, scope) => {
                self.expr(value)?;
                *scope = self.enter(ScopeKind::Switch);
                for (_, body) in cases.iter() {
                    self.declarations(body, false)?;
                }
                for (test, body) in cases {
                    if let Some(test) = test {
                        self.expr(test)?;
                    }
                    self.statements(body)?;
                }
                self.leave();
            }
            St::Labeled(_, body) => self.statement(body)?,
            St::With(object, body, scope) => {
                self.expr(object)?;
                *scope = self.enter(ScopeKind::With);
                self.statement(body)?;
                self.leave();
            }
            St::ExportDecl(inner) => self.statement(inner)?,
            St::ExportDefault(e) => {
                self.expr(e)?;
                self.set_live(names::star_default);
            }
            St::Field(key, value) => {
                self.reference(names::special_this);
                self.key(key)?;
                if let PropKey::Private(name) = key {
                    self.private(*name, pos)?;
                }
                if let Some(value) = value {
                    self.expr(value)?;
                }
            }
            St::PrivateMethod(name, hidden, _) => {
                self.reference(names::special_this);
                self.reference(*name);
                self.reference(*hidden);
            }
            St::StaticBlock(f) => {
                self.reference(names::special_this);
                self.function(f)?;
            }
        }
        Ok(())
    }
    fn for_each(
        &mut self,
        head: &mut ForHead,
        from: &mut Expr,
        body: &mut Stmt,
        scopes: &mut [ScopeNo; 2],
        is_of: bool,
    ) -> Parsed<()> {
        // While the expression runs, the names of the loop are there and have no value.
        let kind = match head {
            ForHead::Decl(DeclKind::Let, ..) => Some(VarKind::Let),
            ForHead::Decl(DeclKind::Const, ..) => Some(VarKind::Const),
            _ => None,
        };
        scopes[0] = self.enter(ScopeKind::Block);
        if let (Some(kind), ForHead::Decl(_, pat, _)) = (kind, &*head) {
            self.declare_pattern(pat, kind)?;
        }
        if let ForHead::Decl(DeclKind::Var, pat, value) = head {
            if let Some(value) = value {
                self.expr(value)?;
            }
            let mut names = vec![];
            names_of(pat, &mut names);
            for (name, pos) in names {
                self.check_var(name, pos)?;
                // Section B.3.4 lets `var` repeat the name of a catch, but not here.
                let mut at = self.at;
                while is_of && !self.list[at as usize].is_var_scope() {
                    let scope = &self.list[at as usize];
                    if scope.find(name).is_some_and(|v| v.kind == VarKind::Catch) {
                        return fail("this name is declared twice", pos);
                    }
                    at = scope.parent.unwrap_or(0);
                }
            }
        }
        self.expr(from)?;
        self.leave();
        scopes[1] = self.enter(ScopeKind::Block);
        match head {
            ForHead::Decl(_, pat, _) => {
                if let Some(kind) = kind {
                    self.declare_pattern(pat, kind)?;
                }
                self.pattern(pat)?;
                self.set_pattern_live(pat);
            }
            ForHead::Pat(pat) => self.pattern(pat)?,
        }
        self.statement(body)?;
        self.leave();
        Ok(())
    }
    /// The expressions in a pattern, and the names that it writes to.
    fn pattern(&mut self, pat: &mut Pat) -> Parsed<()> {
        match pat {
            Pat::Name(name, _) => self.reference(*name),
            Pat::Expr(e) => self.expr(e)?,
            Pat::Array(elems, rest, _) => {
                for elem in elems.iter_mut().flatten() {
                    self.element(elem)?;
                }
                if let Some(rest) = rest {
                    self.pattern(rest)?;
                }
            }
            Pat::Object(props, rest, _) => {
                for (key, elem) in props {
                    self.key(key)?;
                    self.element(elem)?;
                }
                if let Some(rest) = rest {
                    self.pattern(rest)?;
                }
            }
        }
        Ok(())
    }
    fn element(&mut self, elem: &mut PatElem) -> Parsed<()> {
        if let Some(default) = &mut elem.default {
            self.expr(default)?;
        }
        self.pattern(&mut elem.pat)
    }

    fn key(&mut self, key: &mut PropKey) -> Parsed<()> {
        match key {
            PropKey::Computed(e) => self.expr(e),
            _ => Ok(()),
        }
    }
    fn elems(&mut self, elems: &mut [Elem]) -> Parsed<()> {
        for elem in elems {
            if let Elem::One(e) | Elem::Spread(e) = elem {
                self.expr(e)?;
            }
        }
        Ok(())
    }
    fn expr(&mut self, e: &mut Expr) -> Parsed<()> {
        // The left side of a long sum is deep, so it is a loop.
        let mut e = e;
        let mut rights = vec![];
        while matches!(e.kind, Ex::Binary(..) | Ex::Logical(..)) {
            let (Ex::Binary(_, a, b) | Ex::Logical(_, a, b)) = &mut e.kind else {
                return Ok(());
            };
            rights.push(b);
            e = a;
        }
        self.expr_inner(e)?;
        while let Some(b) = rights.pop() {
            self.expr(b)?;
        }
        Ok(())
    }
    fn expr_inner(&mut self, e: &mut Expr) -> Parsed<()> {
        let pos = e.pos;
        match &mut e.kind {
            Ex::Null | Ex::Bool(_) | Ex::Num(_) | Ex::Str(_) | Ex::Big(_) | Ex::RegExp(..) => {}
            Ex::ImportMeta => {}
            Ex::Template(_, values) | Ex::Comma(values) => {
                values.iter_mut().try_for_each(|e| self.expr(e))?
            }
            Ex::Tagged(tag, _, values) => {
                self.expr(tag)?;
                values.iter_mut().try_for_each(|e| self.expr(e))?;
            }
            Ex::Name(name) => self.reference(*name),
            Ex::This => self.reference(names::special_this),
            Ex::NewTarget => self.reference(names::special_target),
            Ex::Import(a, b) => {
                self.expr(a)?;
                if let Some(b) = b {
                    self.expr(b)?;
                }
            }
            Ex::Array(elems) => self.elems(elems)?,
            Ex::Object(props) => {
                for prop in props {
                    match prop {
                        Prop::Value(key, e) => {
                            self.key(key)?;
                            self.expr(e)?;
                        }
                        Prop::Short(name, _) => self.reference(*name),
                        Prop::ShortDefault(name, _, e) => {
                            self.reference(*name);
                            self.expr(e)?;
                        }
                        Prop::Method(key, f) | Prop::Getter(key, f) | Prop::Setter(key, f) => {
                            self.key(key)?;
                            self.function(f)?;
                        }
                        Prop::Spread(e) | Prop::Proto(e) => self.expr(e)?,
                    }
                }
            }
            Ex::Function(f) => self.function(f)?,
            Ex::Class(class) => self.class(class)?,
            Ex::Unary(_, e) | Ex::Await(e) | Ex::Paren(e) | Ex::Chain(e) => self.expr(e)?,
            Ex::Update(_, _, e) => self.expr(e)?,
            Ex::Binary(..) | Ex::Logical(..) => self.expr(e)?,
            Ex::Assign(_, pat, value) => {
                if let Pat::Name(..) | Pat::Expr(_) = **pat {
                    self.pattern(pat)?;
                    self.expr(value)?;
                } else {
                    self.expr(value)?;
                    self.pattern(pat)?;
                }
            }
            Ex::Cond(a, b, c) => {
                self.expr(a)?;
                self.expr(b)?;
                self.expr(c)?;
            }
            Ex::Call(callee, args, optional) => {
                self.expr(callee)?;
                self.elems(args)?;
                if matches!(callee.kind, Ex::Name(names::eval)) && !*optional {
                    self.eval_call();
                }
            }
            Ex::New(callee, args) => {
                self.expr(callee)?;
                self.elems(args)?;
            }
            Ex::Member(object, ..) => self.expr(object)?,
            Ex::Index(object, key, _) => {
                self.expr(object)?;
                self.expr(key)?;
            }
            Ex::Private(object, name, _) => {
                self.private(*name, pos)?;
                self.expr(object)?;
            }
            Ex::PrivateIn(name, object) => {
                self.private(*name, pos)?;
                self.expr(object)?;
            }
            Ex::SuperMember(_) => {
                self.reference(names::special_this);
                self.reference(names::special_function);
            }
            Ex::SuperIndex(key) => {
                self.reference(names::special_this);
                self.reference(names::special_function);
                self.expr(key)?;
            }
            Ex::SuperCall(args) => {
                self.reference(names::special_this);
                self.reference(names::special_function);
                self.reference(names::special_target);
                self.elems(args)?;
            }
            Ex::Yield(value, _) => {
                if let Some(value) = value {
                    self.expr(value)?;
                }
            }
        }
        Ok(())
    }

    // Functions and classes.

    pub fn function(&mut self, f: &mut Func) -> Parsed<()> {
        let kind = if f.is_arrow() {
            ScopeKind::Arrow
        } else {
            ScopeKind::Function
        };
        f.scope = self.push(kind, f.strict);
        f.body_scope = f.scope;
        self.scope().grows = f.evals && !f.strict;
        if f.kind == FuncKind::Derived {
            // It has no value before `super()`.
            self.reference(names::special_this);
            self.scope().vars.iter_mut().for_each(|v| v.zone = true);
        }
        let mut params = vec![];
        f.params.iter().for_each(|p| names_of(&p.pat, &mut params));
        f.rest.iter().for_each(|p| names_of(p, &mut params));
        let plain = f.simple();
        for (name, pos) in &params {
            self.declare(*name, VarKind::Param, *pos)?;
        }
        let taken: Vec<Name> = params.iter().map(|p| p.0).collect();
        let expressions = has_expressions(f);
        if expressions {
            for var in &mut self.scope().vars {
                if var.kind == VarKind::Param {
                    (var.zone, var.live) = (true, false);
                }
            }
        }
        for p in &mut f.params {
            self.element(p)?;
            self.set_pattern_live(&p.pat);
        }
        if let Some(rest) = &mut f.rest {
            self.pattern(rest)?;
            self.set_pattern_live(rest);
        }
        if expressions {
            let grows = self.scope().grows;
            f.body_scope = self.enter(ScopeKind::Body);
            self.scope().strict = f.strict;
            self.scope().grows = grows;
            // The names of the body that repeat a parameter begin with its value.
            for (name, _) in &f.vars {
                if taken.contains(name) || *name == names::arguments {
                    self.at = f.scope;
                    self.reference(*name);
                    self.at = f.body_scope;
                }
            }
        }
        for (name, pos) in &f.vars {
            self.declare(*name, VarKind::Var, *pos)?;
        }
        if !f.strict {
            for name in self.hoist(&mut f.body, &taken)? {
                self.declare_var(name, 0)?;
            }
        }
        self.declarations(&f.body, true)?;
        if expressions {
            // A `let` of the body cannot repeat a parameter either.
            for (name, pos) in &params {
                if self
                    .scope()
                    .find(*name)
                    .is_some_and(|v| v.kind.is_lexical())
                {
                    return fail("this name is declared twice", *pos);
                }
            }
        }
        if let (Some(name), true) = (f.name, f.expression) {
            let top = &mut self.list[f.scope as usize];
            if f.kind == FuncKind::Normal && top.find(name).is_none() {
                let at = std::mem::replace(&mut self.at, f.scope);
                self.declare(name, VarKind::Own, f.start)?;
                self.at = at;
            }
        }
        // Sloppy code can write to a parameter through `arguments`.
        if !f.strict && plain {
            self.sloppy_arguments(f, &taken)?;
        } else {
            self.statements(&mut f.body)?;
        }
        if expressions {
            self.leave();
        }
        self.leave();
        Ok(())
    }
    fn sloppy_arguments(&mut self, f: &mut Func, params: &[Name]) -> Parsed<()> {
        self.statements(&mut f.body)?;
        let scope = self.scope();
        let implicit = scope
            .find(names::arguments)
            .is_some_and(|v| v.kind == VarKind::Var);
        if implicit && !f.is_arrow() {
            for name in params {
                if let Some(i) = scope.map.get(name) {
                    scope.vars[*i as usize].captured = true;
                }
            }
        }
        Ok(())
    }
    fn class(&mut self, class: &mut Class) -> Parsed<()> {
        class.scope = self.enter(ScopeKind::Class);
        self.scope().strict = true;
        if let Some(name) = class.name {
            self.declare(name, VarKind::Const, class.start)?;
        }
        for name in &class.hidden {
            self.declare(*name, VarKind::Special, class.start)?;
        }
        if let Some(parent) = &mut class.parent {
            self.expr(parent)?;
        }
        if let Some(f) = &mut class.constructor {
            self.function(f)?;
        }
        for member in &mut class.members {
            self.key(&mut member.key)?;
            if let PropKey::Private(name) = member.key {
                self.reference(name);
            }
            match &mut member.kind {
                MemberKind::Method(f) | MemberKind::Getter(f) | MemberKind::Setter(f) => {
                    self.function(f)?
                }
                MemberKind::FieldKey(_) => {}
            }
        }
        for f in [&mut class.fields, &mut class.statics]
            .into_iter()
            .flatten()
        {
            self.function(f)?;
        }
        self.leave();
        Ok(())
    }
}

fn is_special(name: Name) -> bool {
    [
        names::special_this,
        names::special_target,
        names::special_function,
    ]
    .contains(&name)
}

/// Whether the parameters have a scope of their own, apart from the body.
pub fn has_expressions(f: &Func) -> bool {
    fn inside(pat: &Pat) -> bool {
        match pat {
            Pat::Name(..) => false,
            Pat::Expr(_) => true,
            Pat::Array(elems, rest, _) => {
                elems.iter().flatten().any(element) || rest.as_deref().is_some_and(inside)
            }
            Pat::Object(props, rest, _) => {
                let one = |(key, elem): &(PropKey, PatElem)| {
                    matches!(key, PropKey::Computed(_)) || element(elem)
                };
                props.iter().any(one) || rest.as_deref().is_some_and(inside)
            }
        }
    }
    fn element(elem: &PatElem) -> bool {
        elem.default.is_some() || inside(&elem.pat)
    }
    f.params.iter().any(element) || f.rest.as_ref().is_some_and(inside)
}

/// What a declaration of a module declares.
pub fn declared_names(s: &Stmt) -> Vec<Name> {
    match &s.kind {
        St::Decl(_, list) => {
            let mut names = vec![];
            list.iter().for_each(|(pat, ..)| names_of(pat, &mut names));
            names.into_iter().map(|n| n.0).collect()
        }
        St::Function(f, _) => f.name.into_iter().collect(),
        St::Class(class) => class.name.into_iter().collect(),
        _ => vec![],
    }
}

/// The names that a list of statements declares for its block, and whether each is that of
/// a function.
fn lexical_names(body: &[Stmt], out: &mut Vec<(Name, bool)>) {
    for s in body {
        let mut s = s;
        while let St::Labeled(_, inner) = &s.kind {
            s = inner;
        }
        match &s.kind {
            St::Decl(DeclKind::Let | DeclKind::Const, list) => {
                let mut names = vec![];
                list.iter().for_each(|(pat, ..)| names_of(pat, &mut names));
                out.extend(names.iter().map(|n| (n.0, false)));
            }
            St::Class(class) => out.extend(class.name.map(|n| (n, false))),
            St::Function(f, _) => out.extend(f.name.map(|n| (n, true))),
            _ => {}
        }
    }
}
/// Look for functions in the blocks of a statement. `stack` has the names that the blocks
/// around it declare.
fn hoist_nested(s: &mut Stmt, stack: &mut Vec<Vec<Name>>, taken: &[Name], out: &mut Vec<Name>) {
    let mut block = |body: &mut [Stmt], stack: &mut Vec<Vec<Name>>| {
        let mut names = vec![];
        lexical_names(body, &mut names);
        for s in body.iter_mut() {
            let mut s = s;
            while matches!(s.kind, St::Labeled(..)) {
                let St::Labeled(_, inner) = &mut s.kind else {
                    return;
                };
                s = inner;
            }
            if let St::Function(f, both) = &mut s.kind {
                let Some(name) = f.name else { continue };
                let hidden = stack.iter().any(|names| names.contains(&name));
                if !f.is_async && !f.generator && !hidden && !taken.contains(&name) {
                    *both = true;
                    if !out.contains(&name) {
                        out.push(name);
                    }
                }
            }
        }
        stack.push(names.into_iter().map(|n| n.0).collect());
        for s in body.iter_mut() {
            hoist_nested(s, stack, taken, out);
        }
        stack.pop();
    };
    let of_pattern = |pat: &Pat| {
        let mut names = vec![];
        names_of(pat, &mut names);
        names.into_iter().map(|n| n.0).collect::<Vec<_>>()
    };
    match &mut s.kind {
        St::Block(b) => block(&mut b.body, stack),
        St::If(_, yes, no) => {
            hoist_nested(yes, stack, taken, out);
            if let Some(no) = no {
                hoist_nested(no, stack, taken, out);
            }
        }
        St::For(init, _, _, body, _) => {
            let names = match init.as_deref() {
                Some(Stmt {
                    kind: St::Decl(DeclKind::Let | DeclKind::Const, list),
                    ..
                }) => list.iter().flat_map(|(pat, ..)| of_pattern(pat)).collect(),
                _ => vec![],
            };
            stack.push(names);
            hoist_nested(body, stack, taken, out);
            stack.pop();
        }
        St::ForIn(head, _, body, _) | St::ForOf(head, _, body, ..) => {
            stack.push(match &**head {
                ForHead::Decl(DeclKind::Let | DeclKind::Const, pat, _) => of_pattern(pat),
                _ => vec![],
            });
            hoist_nested(body, stack, taken, out);
            stack.pop();
        }
        St::While(_, body) | St::DoWhile(body, _) | St::Labeled(_, body) | St::With(_, body, _) => {
            hoist_nested(body, stack, taken, out)
        }
        St::Try(body, catch, finally) => {
            block(&mut body.body, stack);
            if let Some(catch) = catch {
                // A plain name can be repeated (section B.3.4), and a pattern cannot.
                stack.push(match &catch.param {
                    Some(pat @ (Pat::Array(..) | Pat::Object(..))) => of_pattern(pat),
                    _ => vec![],
                });
                block(&mut catch.body.body, stack);
                stack.pop();
            }
            if let Some(finally) = finally {
                block(&mut finally.body, stack);
            }
        }
        St::Switch(_, cases, _) => {
            let mut names = vec![];
            cases.iter().for_each(|c| lexical_names(&c.1, &mut names));
            for (_, body) in cases.iter_mut() {
                for s in body.iter_mut() {
                    let St::Function(f, both) = &mut s.kind else {
                        continue;
                    };
                    let Some(name) = f.name else { continue };
                    let hidden = stack.iter().any(|names| names.contains(&name));
                    if !f.is_async && !f.generator && !hidden && !taken.contains(&name) {
                        *both = true;
                        if !out.contains(&name) {
                            out.push(name);
                        }
                    }
                }
            }
            stack.push(names.into_iter().map(|n| n.0).collect());
            for (_, body) in cases {
                for s in body {
                    hoist_nested(s, stack, taken, out);
                }
            }
            stack.pop();
        }
        _ => {}
    }
}
