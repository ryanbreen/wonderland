//! Scripts and evals, and names that are looked up while the program runs.
use crate::{
    builtins::P,
    code::*,
    compile::Compiler,
    heap::*,
    kinds::*,
    lexer::SyntaxError,
    names,
    object::Desc,
    parser::{Ctx, Parser},
    scope::{Goal, Scopes},
    string::{Builder, JsStr},
    value::*,
    vm::Vm,
};
use std::rc::Rc;

/// A text that is not a program, and where that shows.
#[derive(Clone, Debug)]
pub struct Fault {
    pub message: String,
    pub line: u32,
    pub column: u32,
    /// The text only stops too early, and more of it could make it right.
    pub unfinished: bool,
}
/// How far a script came at once.
pub enum Ran {
    /// To its end, with the value of its last statement.
    Done(Value),
    /// To an `await`. The promise gets the value once the script is through, which takes
    /// `run_jobs` and what the host settles.
    Waits(ObjId),
}

/// Where a name was found.
#[derive(Clone, Copy)]
enum Found {
    Slot(EnvId, u32, NameKind),
    /// An object, and whether `with` put it there.
    Object(ObjId, bool),
    /// It is none of these, and may be global.
    Global,
}
fn is_special(name: StrId) -> bool {
    (names::special_this.0..=names::special_function.0).contains(&name.0)
}

impl Vm {
    // Texts to code.

    /// Parse and compile a text.
    fn compile(
        &mut self,
        source: &Rc<Source>,
        ctx: Ctx,
        goal: Goal,
        info: &EvalInfo,
    ) -> Result<Rc<Code>, SyntaxError> {
        self.measure_stack();
        let parser = Parser::new(&mut self.heap, source.text.clone(), ctx)?;
        let mut program = parser.program()?;
        let goal = match goal {
            Goal::Eval { direct, .. } => Goal::Eval {
                direct,
                strict: program.strict,
            },
            goal => goal,
        };
        let scopes = Scopes::program(&mut program, goal, info.privates.clone())?;
        let info = EvalInfo {
            strict: program.strict,
            ..info.clone()
        };
        let drops = self.dropped.is_some();
        let compiler = Compiler::new(&mut self.heap, scopes, source.clone(), info, drops);
        let code = compiler.program(&program, goal)?;
        self.heap.add_code(&code);
        Ok(code)
    }
    pub(crate) fn compile_module(
        &mut self,
        source: &Rc<Source>,
    ) -> Res<(Rc<Code>, crate::ast::Program)> {
        self.measure_stack();
        let made = (|| {
            let ctx = Ctx {
                strict: true,
                awaits: true,
                module: true,
                ..Ctx::default()
            };
            let parser = Parser::new(&mut self.heap, source.text.clone(), ctx)?;
            let mut program = parser.program()?;
            let scopes = Scopes::program(&mut program, Goal::Module, vec![])?;
            let drops = self.dropped.is_some();
            let info = outside(true);
            let compiler = Compiler::new(&mut self.heap, scopes, source.clone(), info, drops);
            let code = compiler.program(&program, Goal::Module)?;
            self.heap.add_code(&code);
            Ok((code, program))
        })();
        made.map_err(|e| self.syntax_error(&e, source))
    }
    /// Run a script and give the value of its last statement. The name is for errors. The
    /// value stays until the host runs something else, and with `Vm::keep` for longer.
    pub fn run_script(&mut self, name: &str, text: impl Into<JsStr>) -> Res {
        self.forget_temps(0);
        self.run_text(name, text)
    }
    /// Run a script while another one waits for it, as a page does for one that a script adds.
    pub fn run_text_inside(&mut self, name: &str, text: &str) -> Res {
        self.run_text(name, text)
    }
    /// Run a script that may use `await` outside its functions. With `again` it is a line of a
    /// prompt, which may declare what an earlier line declared with `let`, `const`, or `class`,
    /// and may import. The names of an import are constants with what the module exports by then.
    pub fn start(&mut self, name: &str, text: impl Into<JsStr>, again: bool) -> Res<Ran> {
        self.forget_temps(0);
        let source = Source::new(name, text.into());
        let mark = self.heap.temps.len();
        let r = self.start_source(&source, again);
        self.heap.temps.truncate(mark);
        self.heap.temps.push(match r {
            Ok(Ran::Done(v)) | Err(v) => v,
            Ok(Ran::Waits(p)) => Value::Obj(p),
        });
        r
    }
    fn start_source(&mut self, source: &Rc<Source>, again: bool) -> Res<Ran> {
        let code = match self.compile_waiting(source, again) {
            Ok(code) => code,
            Err(e) => return Err(self.syntax_error(&e, source)),
        };
        if again {
            self.forget_globals(&code);
        }
        self.declare_globals(&code)?;
        if !code.is_async {
            let this = Value::Obj(self.global());
            let r = self.run_code(code, EnvId::NONE, this, ObjId::NONE);
            return r.map(Ran::Done);
        }
        let promise = self.new_promise();
        self.heap.temps.push(Value::Obj(promise));
        let gen = self.start_script(&code, Value::Obj(promise));
        self.resume(gen, crate::generator::NEXT, Value::Undefined)?;
        Ok(match self.promise_result(promise) {
            Some(Ok(v)) => Ran::Done(v),
            Some(Err(e)) => {
                self.handle_promise(promise);
                return Err(e);
            }
            None => Ran::Waits(promise),
        })
    }
    /// A script in which `await` is a keyword, or its name if it cannot be read that way.
    fn compile_waiting(
        &mut self,
        source: &Rc<Source>,
        line: bool,
    ) -> Result<Rc<Code>, SyntaxError> {
        let ctx = Ctx {
            awaits: true,
            line,
            ..Ctx::default()
        };
        let info = outside(false);
        self.compile(source, ctx, Goal::Script, &info).or_else(|e| {
            match source.text.find(&"await".into(), 0).is_some() {
                true => self
                    .compile(source, Ctx::default(), Goal::Script, &info)
                    .map_err(|_| e),
                false => Err(e),
            }
        })
    }
    /// Whether a text is a script that `start` would run.
    pub fn check(&mut self, text: impl Into<JsStr>) -> Result<(), Fault> {
        self.check_as(text.into(), false)
    }
    /// The same for a line of a prompt, which `start` runs with `again`.
    pub fn check_line(&mut self, text: impl Into<JsStr>) -> Result<(), Fault> {
        self.check_as(text.into(), true)
    }
    fn check_as(&mut self, text: JsStr, line: bool) -> Result<(), Fault> {
        let source = Source::new("", text.clone());
        let e = match self.compile_waiting(&source, line) {
            Ok(_) => return Ok(()),
            Err(e) => e,
        };
        let end = text.to_units();
        let end = end.iter().rposition(|u| !crate::string::is_space(*u));
        let open = ["a comment has no end", "a template has no end"];
        let (line, column) = source.place(e.pos);
        Err(Fault {
            unfinished: e.pos as usize > end.unwrap_or(0) || open.contains(&&*e.message),
            message: e.message,
            line,
            column,
        })
    }
    /// Take back the global variables of earlier lines that this one declares again.
    fn forget_globals(&mut self, code: &Rc<Code>) {
        let d = &code.declared;
        let functions = d.functions.iter().map(|f| f.0);
        let names = d.lexical.iter().map(|l| l.0).chain(d.vars.iter().copied());
        let names: Vec<_> = names.chain(functions).collect();
        let realm = &mut self.realms[self.realm as usize];
        for name in &names {
            if let Some((at, _)) = realm.lexical.remove(name) {
                // Code that remembers this place finds it empty, and looks again.
                realm.values[at as usize] = Value::Empty;
            }
        }
        for (name, _) in &d.lexical {
            // A `var` of the same name lies in the global object, and only gets out of the way.
            let key = self.heap.key_of(*name);
            let global = self.global();
            if self
                .own_plain(global, key)
                .is_some_and(|p| p.1 & (W | E | C) == W | E)
            {
                self.heap.remove_prop(global, key);
            }
        }
    }
    /// Forget the global variables that have no value, because the line that declares them ended
    /// in an error before that.
    pub fn forget_unset(&mut self) {
        let realm = &mut self.realms[self.realm as usize];
        let values = &realm.values;
        realm
            .lexical
            .retain(|_, (at, _)| !values[*at as usize].is_empty());
    }
    fn run_text(&mut self, name: &str, text: impl Into<JsStr>) -> Res {
        let source = Source::new(name, text.into());
        let mark = self.heap.temps.len();
        let r = self.run_source(&source);
        self.heap.temps.truncate(mark);
        let (Ok(v) | Err(v)) = r;
        self.heap.temps.push(v);
        r
    }
    /// The function that a text of the engine's own describes.
    pub(crate) fn internal(&mut self, text: &str) -> Res<ObjId> {
        match self.run_text("native", text)? {
            Value::Obj(f) => Ok(f),
            _ => self.type_error("the text is no function"),
        }
    }
    fn run_source(&mut self, source: &Rc<Source>) -> Res {
        let code = self
            .compile(source, Ctx::default(), Goal::Script, &outside(false))
            .map_err(|e| self.syntax_error(&e, source))?;
        self.declare_globals(&code)?;
        let this = Value::Obj(self.global());
        self.run_code(code, EnvId::NONE, this, ObjId::NONE)
    }
    /// What `eval` does when it is called by another name.
    pub(crate) fn indirect_eval(&mut self, text: Value) -> Res {
        self.eval(text, EnvId::NONE, false, &outside(false))
    }
    pub(crate) fn direct_eval(&mut self, text: Value, env: EnvId, info: &EvalInfo) -> Res {
        self.eval(text, env, true, info)
    }
    fn eval(&mut self, text: Value, env: EnvId, direct: bool, info: &EvalInfo) -> Res {
        let Value::Str(s) = text else {
            return Ok(text);
        };
        self.may_eval()?;
        let source = Source::new("eval", self.heap.str(s));
        let ctx = Ctx {
            strict: info.strict,
            super_member: info.super_member,
            super_call: info.super_call,
            new_target: info.new_target,
            no_arguments: info.no_arguments,
            ..Ctx::default()
        };
        let goal = Goal::Eval {
            direct,
            strict: info.strict,
        };
        let code = self
            .compile(&source, ctx, goal, info)
            .map_err(|e| self.syntax_error(&e, &source))?;
        // The environment of the text itself, which its functions see.
        let (mut inner, mut pc) = (env, 0);
        if let Some(Op::PushEnv(k)) = code.ops.first() {
            let info = &code.envs[*k as usize];
            inner = self.heap.env(env, info.count as usize, info.names.clone());
            self.heap.temps.push(Value::Env(inner));
            pc = 1;
        }
        if !code.strict {
            self.declare_eval(&code, env, inner)?;
        }
        let this = Value::Obj(self.global());
        self.run_code_from(code, inner, this, ObjId::NONE, pc)
    }

    // Declarations.

    fn repeated<T>(&mut self, name: StrId) -> Res<T> {
        let name = self.heap.peek(name);
        self.throw(ErrorKind::Syntax, format_args!("{name} is declared twice"))
    }
    fn can_declare_function(&mut self, global: ObjId, key: Key) -> Res<bool> {
        Ok(match self.get_own(global, key)? {
            None => self.is_extensible(global)?,
            Some(p) => p.attrs & C != 0 || !p.is_accessor() && p.attrs & (W | E) == W | E,
        })
    }
    fn can_declare_var(&mut self, global: ObjId, key: Key) -> Res<bool> {
        Ok(self.get_own(global, key)?.is_some() || self.is_extensible(global)?)
    }
    fn cannot_declare<T>(&mut self, key: Key) -> Res<T> {
        let name = self.key_text(key);
        self.type_error(format_args!("{name} cannot be declared"))
    }
    /// What a script declares (section 16.1.7).
    fn declare_globals(&mut self, code: &Rc<Code>) -> Res<()> {
        let d = &code.declared;
        let global = self.global();
        for (name, _) in &d.lexical {
            if self.here().lexical.contains_key(name) {
                return self.repeated(*name);
            }
            let key = self.heap.key_of(*name);
            if self.get_own(global, key)?.is_some_and(|p| p.attrs & C == 0) {
                return self.repeated(*name);
            }
        }
        self.declare_global_vars(code, EnvId::NONE, false, |vm| {
            let realm = &mut vm.realms[vm.realm as usize];
            for (name, constant) in &d.lexical {
                realm
                    .lexical
                    .insert(*name, (realm.values.len() as u32, *constant));
                realm.values.push(Value::Empty);
            }
            if !d.lexical.is_empty() {
                // A place that remembers a global property of this name must look again.
                let global = realm.global;
                vm.heap.own_shape(global);
            }
        })
    }
    /// The variables and functions of a script or an eval that are global.
    fn declare_global_vars(
        &mut self,
        code: &Rc<Code>,
        env: EnvId,
        deletable: bool,
        then: impl FnOnce(&mut Vm),
    ) -> Res<()> {
        let d = &code.declared;
        let global = self.global();
        let attrs = if deletable { C } else { 0 };
        for name in d.vars.iter().chain(d.functions.iter().map(|f| &f.0)) {
            if self.here().lexical.contains_key(name) {
                return self.repeated(*name);
            }
        }
        for (name, _) in d.functions.iter().rev() {
            let key = self.heap.key_of(*name);
            if !self.can_declare_function(global, key)? {
                return self.cannot_declare(key);
            }
        }
        for name in &d.vars {
            let key = self.heap.key_of(*name);
            let is_function = d.functions.iter().any(|f| f.0 == *name);
            if !is_function && !self.can_declare_var(global, key)? {
                return self.cannot_declare(key);
            }
        }
        let mut vars = vec![];
        for name in &d.hoisted {
            let key = self.heap.key_of(*name);
            if !self.here().lexical.contains_key(name)
                && !d.lexical.iter().any(|l| l.0 == *name)
                && self.can_declare_var(global, key)?
            {
                vars.push(*name);
            }
        }
        then(self);
        vars.extend(
            d.vars
                .iter()
                .filter(|v| !d.functions.iter().any(|f| f.0 == **v)),
        );
        for (name, at) in &d.functions {
            let key = self.heap.key_of(*name);
            let f = Value::Obj(self.new_function(&code.funcs[*at as usize], env));
            let old = self.get_own(global, key)?;
            let desc = if old.is_none_or(|p| p.attrs & C != 0) {
                Desc::data(f, W | E | attrs)
            } else {
                Desc {
                    value: Some(f),
                    ..Desc::default()
                }
            };
            self.define_or_throw(global, key, &desc)?;
            self.put(global, key, f)?;
        }
        for name in vars {
            let key = self.heap.key_of(name);
            if self.get_own(global, key)?.is_none() && self.is_extensible(global)? {
                let desc = Desc::data(Value::Undefined, W | E | attrs);
                self.define_or_throw(global, key, &desc)?;
            }
        }
        Ok(())
    }
    /// What a sloppy eval declares in the code around it (section 19.2.1.3).
    fn declare_eval(&mut self, code: &Rc<Code>, env: EnvId, inner: EnvId) -> Res<()> {
        let d = &code.declared;
        if d.vars.is_empty() && d.functions.is_empty() && d.hoisted.is_empty() {
            return Ok(());
        }
        let mut hoisted = d.hoisted.clone();
        let mut at = env;
        while at != EnvId::NONE {
            let e = &self.heap.envs[at.at()];
            if let Some(names) = e.names.clone() {
                let hides = |name: &StrId| {
                    names.vars.iter().any(|(n, kind)| {
                        n == name
                            && (names.closed
                                || matches!(
                                    kind,
                                    NameKind::Let | NameKind::Const | NameKind::Import
                                ))
                    })
                };
                let all = d.vars.iter().chain(d.functions.iter().map(|f| &f.0));
                for name in all {
                    if hides(name) {
                        return self.repeated(*name);
                    }
                }
                hoisted.retain(|name| !hides(name));
                if names.function {
                    break;
                }
            }
            at = self.heap.envs[at.at()].parent;
        }
        if at == EnvId::NONE {
            if hoisted.len() != d.hoisted.len() {
                // Something around hides the rest, which stay in their blocks.
                let hidden = d.hoisted.iter().filter(|h| !hoisted.contains(h)).copied();
                return self.declare_hidden(code, inner, hidden.collect());
            }
            return self.declare_global_vars(code, inner, true, |_| {});
        }
        for name in d.vars.iter().chain(&hoisted) {
            if !self.has_var(at, *name) {
                self.add_var(at, *name, Value::Undefined);
            }
        }
        for (name, i) in &d.functions {
            let f = Value::Obj(self.new_function(&code.funcs[*i as usize], inner));
            if self.has_var(at, *name) {
                self.set_var(env, *name, f)?;
            } else {
                self.add_var(at, *name, f);
            }
        }
        Ok(())
    }
    /// Global variables of an eval, but for functions of blocks that something hides.
    fn declare_hidden(&mut self, code: &Rc<Code>, inner: EnvId, hidden: Vec<StrId>) -> Res<()> {
        let missing: Vec<StrId> = hidden
            .into_iter()
            .filter(|name| {
                let global = self.global();
                self.own_raw(global, Key::Str(*name)).is_none()
            })
            .collect();
        self.declare_global_vars(code, inner, true, |_| {})?;
        let global = self.global();
        for name in missing {
            self.delete(global, Key::Str(name))?;
        }
        Ok(())
    }
    fn has_var(&mut self, env: EnvId, name: StrId) -> bool {
        let e = &self.heap.envs[env.at()];
        let named = |n: &(StrId, NameKind)| n.0 == name && n.1 != NameKind::Own;
        let known = e.names.as_ref().is_some_and(|n| n.vars.iter().any(named));
        let object = e.object;
        known || object != ObjId::NONE && self.own_raw(object, Key::Str(name)).is_some()
    }
    fn add_var(&mut self, env: EnvId, name: StrId, v: Value) {
        if self.heap.envs[env.at()].object == ObjId::NONE {
            let o = self.alloc_with(ObjId::NONE, Kind::Ordinary);
            self.heap.envs[env.at()].object = o;
        }
        let object = self.heap.envs[env.at()].object;
        let key = self.heap.key_of(name);
        self.heap.add_prop(object, key, v, WEC);
    }

    // Lookups.

    fn lookup(&mut self, env: EnvId, name: StrId) -> Res<Found> {
        let key = self.heap.key_of(name);
        let mut at = env;
        while at != EnvId::NONE {
            let e = &self.heap.envs[at.at()];
            let object = e.object;
            match &e.names {
                Some(names) => {
                    // Of two with one name, the last one counts.
                    let slot = names.vars.iter().rposition(|n| n.0 == name);
                    let kind = slot.map(|i| (i as u32, names.vars[i].1));
                    if let Some((i, kind)) = kind.filter(|k| k.1 != NameKind::Own) {
                        return Ok(Found::Slot(at, i, kind));
                    }
                    if object != ObjId::NONE && self.own_raw(object, key).is_some() {
                        return Ok(Found::Object(object, false));
                    }
                    if let Some((i, kind)) = kind {
                        return Ok(Found::Slot(at, i, kind));
                    }
                }
                None if object != ObjId::NONE && !is_special(name) => {
                    if self.shows(object, key)? {
                        return Ok(Found::Object(object, true));
                    }
                }
                None => {}
            }
            at = self.heap.envs[at.at()].parent;
        }
        Ok(Found::Global)
    }
    /// Whether `with` finds a name in its object.
    fn shows(&mut self, o: ObjId, key: Key) -> Res<bool> {
        if !self.has(o, key)? {
            return Ok(false);
        }
        let hidden = Key::Sym(self.sym(crate::builtins::sym::unscopables));
        if let Value::Obj(list) = self.get(o, hidden)? {
            let v = self.get(list, key)?;
            return Ok(!self.truthy(v));
        }
        Ok(true)
    }
    fn global_value(&mut self, name: StrId, strict: bool) -> Res<Option<Value>> {
        match name {
            names::special_this => return Ok(Some(Value::Obj(self.global()))),
            _ if is_special(name) => return Ok(Some(Value::Undefined)),
            _ => {}
        }
        let _ = strict;
        let realm = self.here();
        if let Some((at, _)) = realm.lexical.get(&name) {
            let v = realm.values[*at as usize];
            if v.is_empty() {
                return self.no_value_yet(name);
            }
            return Ok(Some(v));
        }
        let global = realm.global;
        let key = self.heap.key_of(name);
        if !self.has(global, key)? {
            return Ok(None);
        }
        self.get(global, key).map(Some)
    }
    fn found_value(&mut self, found: Found, name: StrId, strict: bool) -> Res<Option<Value>> {
        match found {
            Found::Slot(env, i, _) => {
                let place = self.heap.envs[env.at()].vars[i as usize];
                if place.is_empty() {
                    return self.no_value_yet(name);
                }
                self.read_ref(place, name).map(Some)
            }
            Found::Object(o, _) => {
                let key = self.heap.key_of(name);
                if !self.has(o, key)? {
                    return Ok(if strict { None } else { Some(Value::Undefined) });
                }
                self.get(o, key).map(Some)
            }
            Found::Global => self.global_value(name, strict),
        }
    }
    /// The value of a name, and the `this` for a call of it.
    pub(crate) fn get_dynamic(
        &mut self,
        env: EnvId,
        name: StrId,
        strict: bool,
    ) -> Res<(Value, Value)> {
        let found = self.lookup(env, name)?;
        match self.found_value(found, name, strict)? {
            Some(v) => {
                let this = match found {
                    Found::Object(o, true) => Value::Obj(o),
                    _ => Value::Undefined,
                };
                Ok((v, this))
            }
            None => self.not_defined(name),
        }
    }
    pub(crate) fn typeof_dynamic(&mut self, env: EnvId, name: StrId, strict: bool) -> Res {
        let found = self.lookup(env, name)?;
        let v = self.found_value(found, name, strict)?;
        Ok(Value::Str(self.type_of(v.unwrap_or(Value::Undefined))))
    }
    /// Where a name is now, for a write that comes later: a variable, an object, undefined
    /// for the global object, and null for nowhere.
    pub(crate) fn resolve_dynamic(&mut self, env: EnvId, name: StrId, strict: bool) -> Res {
        Ok(match self.lookup(env, name)? {
            Found::Slot(env, i, _) => Value::Ref(env, i),
            Found::Object(o, _) => Value::Obj(o),
            Found::Global => {
                let global = self.global();
                let key = self.heap.key_of(name);
                let known =
                    !strict || self.here().lexical.contains_key(&name) || self.has(global, key)?;
                if known {
                    Value::Undefined
                } else {
                    Value::Null
                }
            }
        })
    }
    fn found_at(&self, place: Value) -> Found {
        match place {
            Value::Ref(env, i) => {
                let names = &self.heap.envs[env.at()].names;
                let kind = names.as_ref().and_then(|n| n.vars.get(i as usize));
                Found::Slot(env, i, kind.map_or(NameKind::Var, |n| n.1))
            }
            Value::Obj(o) => Found::Object(o, true),
            _ => Found::Global,
        }
    }
    pub(crate) fn get_resolved(&mut self, place: Value, name: StrId, strict: bool) -> Res {
        if let Value::Null = place {
            return self.not_defined(name);
        }
        match self.found_value(self.found_at(place), name, strict)? {
            Some(v) => Ok(v),
            None => self.not_defined(name),
        }
    }
    pub(crate) fn set_resolved(
        &mut self,
        place: Value,
        name: StrId,
        v: Value,
        strict: bool,
    ) -> Res<()> {
        if let Value::Null = place {
            return self.not_defined(name);
        }
        match self.found_at(place) {
            Found::Slot(env, i, kind) => {
                let old = self.heap.envs[env.at()].vars[i as usize];
                if old.is_empty() {
                    return self.no_value_yet(name);
                }
                let fixed = match kind {
                    NameKind::Const | NameKind::Import => true,
                    NameKind::Own => {
                        if !strict {
                            return Ok(());
                        }
                        true
                    }
                    _ => false,
                };
                if fixed {
                    let name = self.heap.peek(name);
                    return self.type_error(format_args!("{name} is constant"));
                }
                self.heap.envs[env.at()].vars[i as usize] = v;
                Ok(())
            }
            Found::Object(o, _) => {
                let key = self.heap.key_of(name);
                if !self.has(o, key)? && strict {
                    return self.not_defined(name);
                }
                self.set_of(Value::Obj(o), key, v, strict)
            }
            Found::Global => {
                let ic = Ic {
                    key: self.heap.key_of(name),
                    seen: std::cell::Cell::new(Seen::NOTHING),
                };
                self.set_global(&ic, v, strict)
            }
        }
    }
    pub(crate) fn delete_dynamic(&mut self, env: EnvId, name: StrId) -> Res<bool> {
        let key = self.heap.key_of(name);
        match self.lookup(env, name)? {
            Found::Slot(..) => Ok(false),
            Found::Object(o, _) => self.delete(o, key),
            Found::Global => {
                if self.here().lexical.contains_key(&name) {
                    return Ok(false);
                }
                let global = self.global();
                self.delete(global, key)
            }
        }
    }
    /// Write to a variable of `var` of the nearest function, past the blocks around.
    pub(crate) fn set_var(&mut self, env: EnvId, name: StrId, v: Value) -> Res<()> {
        let mut at = env;
        while at != EnvId::NONE {
            let e = &self.heap.envs[at.at()];
            if let Some(names) = e.names.as_ref().filter(|n| n.function) {
                let slot = names
                    .vars
                    .iter()
                    .rposition(|n| n.0 == name && n.1 != NameKind::Own);
                if let Some(i) = slot {
                    self.heap.envs[at.at()].vars[i] = v;
                    return Ok(());
                }
                let object = e.object;
                let key = self.heap.key_of(name);
                if object != ObjId::NONE && self.own_raw(object, key).is_some() {
                    return self.put(object, key, v);
                }
                return Ok(());
            }
            at = e.parent;
        }
        let global = self.global();
        let key = self.heap.key_of(name);
        // A function of a block that could not become a variable leaves no trace.
        if self.own_raw(global, key).is_some()
            || !matches!(self.heap.o(global).kind, Kind::Ordinary)
        {
            self.set_of(Value::Obj(global), key, v, false)?;
        }
        Ok(())
    }
    /// Give `this` its value, from an eval in the constructor of a derived class.
    pub(crate) fn bind_this(&mut self, env: EnvId, this: Value) -> Res<()> {
        if let Found::Slot(env, i, _) = self.lookup(env, names::special_this)? {
            let place = &mut self.heap.envs[env.at()].vars[i as usize];
            if !place.is_empty() {
                return self.throw(ErrorKind::Reference, "super() was called twice");
            }
            *place = this;
        }
        Ok(())
    }

    // The constructor of functions.

    /// A function from texts (section 20.2.1.1.1).
    pub(crate) fn function_from(&mut self, c: &Call, is_async: bool, generator: bool) -> Res {
        self.may_eval()?;
        let mut params = Builder::new();
        let count = c.argc.saturating_sub(1);
        for i in 0..count {
            if i > 0 {
                params.text(",");
            }
            let text = self.to_str(c.arg(self, i))?;
            params.push(&text);
        }
        let params = params.finish();
        let body = if c.argc == 0 {
            JsStr::empty()
        } else {
            self.to_str(c.arg(self, count))?
        };
        let mut lines = Builder::new();
        lines.text("\n");
        lines.push(&body);
        lines.text("\n");
        let body = lines.finish();
        let mut text = Builder::new();
        text.text(if is_async {
            "async function"
        } else {
            "function"
        });
        text.text(if generator {
            "* anonymous("
        } else {
            " anonymous("
        });
        text.push(&params);
        text.text("\n) {");
        text.push(&body);
        text.text("}");
        let source = Source::new("Function", text.finish());
        self.measure_stack();
        let made = (|| {
            let ctx = Ctx {
                yields: generator,
                awaits: is_async,
                returns: true,
                new_target: true,
                ..Ctx::default()
            };
            Parser::check_parts(&mut self.heap, params, body, ctx)?;
            let parser = Parser::new(&mut self.heap, source.text.clone(), Ctx::default())?;
            let mut f = parser.only_function()?;
            f.expression = false;
            let scopes = Scopes::function_alone(&mut f)?;
            let drops = self.dropped.is_some();
            let info = outside(false);
            let compiler = Compiler::new(&mut self.heap, scopes, source.clone(), info, drops);
            compiler.function_alone(&f)
        })();
        let code = made.map_err(|e| self.syntax_error(&e, &source))?;
        self.heap.add_code(&code);
        let p = match (is_async, generator) {
            (false, false) => P::Function,
            (true, false) => P::AsyncFunction,
            (false, true) => P::GeneratorFunction,
            (true, true) => P::AsyncGeneratorFunction,
        };
        let proto = self.proto_for(c, p)?;
        let f = self.new_function(&code, EnvId::NONE);
        if self.heap.proto(f) != proto {
            self.set_proto(f, Some(proto))?;
        }
        Ok(Value::Obj(f))
    }
}

/// What code outside all functions may do.
fn outside(strict: bool) -> EvalInfo {
    EvalInfo {
        strict,
        super_member: false,
        super_call: false,
        new_target: false,
        no_arguments: false,
        privates: vec![],
    }
}
