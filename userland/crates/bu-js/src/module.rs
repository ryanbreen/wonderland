//! Modules: loading, linking, and running them (section 16.2.1).
use crate::{
    ast::{Program, Request, St},
    builtins::sym,
    code::*,
    generator::NEXT,
    heap::*,
    kinds::*,
    names,
    scope::declared_names,
    string::JsStr,
    value::*,
    vm::Vm,
};
use std::rc::Rc;

/// A module is known by its place in the list.
type No = usize;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Debug)]
enum Status {
    New,
    Linked,
    Evaluating,
    Waiting,
    Evaluated,
}
/// What an export stands for.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    Local(No, StrId),
    Namespace(No),
}
enum Resolved {
    Nothing,
    Ambiguous,
    Found(Target),
}

struct Module {
    name: String,
    /// The type that an import asked for, such as `json`.
    form: Option<String>,
    source: Option<Rc<Source>>,
    code: Option<Rc<Code>>,
    requests: Vec<Request>,
    loaded: Vec<No>,
    /// The request, the name there or None for all, and the name here.
    imports: Vec<(usize, Option<StrId>, StrId)>,
    /// Names that others see, and the variables here.
    locals: Vec<(StrId, StrId)>,
    /// Names that others see, and where those come from.
    passed: Vec<(StrId, usize, Option<StrId>)>,
    stars: Vec<usize>,
    env: EnvId,
    gen: ObjId,
    meta: Value,
    namespace: Value,
    status: Status,
    low: usize,
    pending: usize,
    /// When it began to wait, or None when it does not.
    order: Option<u64>,
    error: Option<Value>,
    root: No,
    promise: Value,
    parents: Vec<No>,
}
#[derive(Default)]
pub struct Modules {
    list: Vec<Module>,
    /// Those whose text `requests` has read, and that nobody has loaded yet.
    read: Vec<Module>,
    orders: u64,
}
impl Modules {
    pub fn trace(&self, m: &mut Marker) {
        for module in self.list.iter().chain(&self.read) {
            let mut name = |s: StrId| m.value(Value::Str(s));
            for r in &module.requests {
                name(r.specifier);
                r.attributes.iter().for_each(|a| {
                    name(a.0);
                    name(a.1);
                });
            }
            for (_, there, here) in &module.imports {
                there.iter().for_each(|n| name(*n));
                name(*here);
            }
            for (out, here) in &module.locals {
                name(*out);
                name(*here);
            }
            for (out, _, there) in &module.passed {
                name(*out);
                there.iter().for_each(|n| name(*n));
            }
            if let Some(code) = &module.code {
                m.code(code);
            }
            m.env(module.env);
            m.object(module.gen);
            m.value(module.meta);
            m.value(module.namespace);
            m.value(module.promise);
            module.error.iter().for_each(|e| m.value(*e));
        }
    }
}

/// The text of a file, without the mark that some begin with.
fn decode(bytes: &[u8]) -> JsStr {
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{FEFF}').unwrap_or(&text).into()
}

impl Vm {
    // For the host.

    /// Load, link, and run a module. The promise that comes back is settled when the module
    /// and all that it needs have run, which may take `run_jobs`.
    pub fn run_module(&mut self, name: &str, text: impl Into<JsStr>) -> Res<ObjId> {
        self.forget_temps(0);
        self.measure_stack();
        self.depth += 1;
        let r = self.run_module_text(name, text);
        self.depth -= 1;
        let r = self.for_host(r);
        self.forget_temps(0);
        self.heap.temps.push(match r {
            Ok(p) => Value::Obj(p),
            Err(e) => e,
        });
        r
    }
    fn run_module_text(&mut self, name: &str, text: impl Into<JsStr>) -> Res<ObjId> {
        let source = Source::new(name, text.into());
        let no = self.add_module(name.to_owned(), &source)?;
        self.load_all(no)?;
        self.link(no)?;
        self.evaluate(no)
    }

    // Loading.

    fn new_module(&mut self, name: String) -> Module {
        Module {
            name,
            form: None,
            source: None,
            code: None,
            requests: vec![],
            loaded: vec![],
            imports: vec![],
            locals: vec![],
            passed: vec![],
            stars: vec![],
            env: EnvId::NONE,
            gen: ObjId::NONE,
            meta: Value::Undefined,
            namespace: Value::Undefined,
            status: Status::New,
            low: 0,
            pending: 0,
            order: None,
            error: None,
            root: 0,
            promise: Value::Undefined,
            parents: vec![],
        }
    }
    fn add_module(&mut self, name: String, source: &Rc<Source>) -> Res<No> {
        let same = |m: &Module| m.name == name && m.source.as_ref().is_some_and(|s| s.text == source.text);
        let m = match self.modules.read.iter().position(same) {
            Some(at) => self.modules.read.swap_remove(at),
            None => self.read_module(name, source)?,
        };
        for r in &m.requests {
            if !self.attributes_fit(r) {
                let text = "an import has an attribute that is not known";
                return self.throw(ErrorKind::Syntax, text);
            }
        }
        self.modules.list.push(m);
        Ok(self.modules.list.len() - 1)
    }
    fn read_module(&mut self, name: String, source: &Rc<Source>) -> Res<Module> {
        let (code, program) = self.compile_module(source)?;
        let mut m = self.new_module(name);
        list_names(&program, &mut m);
        m.source = Some(source.clone());
        m.code = Some(code);
        Ok(m)
    }
    fn attributes_fit(&mut self, r: &Request) -> bool {
        r.attributes
            .iter()
            .all(|(k, v)| self.heap.str(*k).is("type") && self.heap.str(*v).is("json"))
    }
    /// A module with one value, which is its default export.
    fn add_json(&mut self, name: String, text: &JsStr) -> Res<No> {
        let v = crate::builtins::json::parse(self, text)?;
        let list = Names {
            vars: vec![(names::default, NameKind::Const)],
            function: false,
            closed: false,
        };
        let env = self.heap.env(EnvId::NONE, 1, Some(Rc::new(list)));
        self.heap.envs[env.at()].vars[0] = v;
        let mut m = self.new_module(name);
        m.form = Some("json".into());
        m.locals = vec![(names::default, names::default)];
        m.env = env;
        self.modules.list.push(m);
        Ok(self.modules.list.len() - 1)
    }
    /// Find a module by what an import says.
    fn load(&mut self, r: &Request, asker: &str) -> Res<No> {
        let specifier = self.heap.str(r.specifier).to_text();
        let form = r.attributes.first().map(|a| self.heap.str(a.1).to_text());
        let found = self.host.module(&specifier, asker, form.as_deref());
        let (name, bytes) = match found {
            Ok(found) => (found.name, found.text),
            Err(why) => {
                return self.type_error(format_args!("module {specifier} cannot be loaded: {why}"))
            }
        };
        let known = |m: &Module| m.name == name && m.form == form;
        if let Some(no) = self.modules.list.iter().position(known) {
            return Ok(no);
        }
        let text = decode(&bytes);
        if form.is_some() {
            return self.add_json(name, &text);
        }
        let source = Source::new(&name, text);
        self.add_module(name, &source)
    }
    /// Load everything that a module needs.
    fn load_all(&mut self, no: No) -> Res<()> {
        let mut todo = vec![no];
        let mut seen = vec![no];
        while let Some(no) = todo.pop() {
            let m = &self.modules.list[no];
            let name = m.name.clone();
            let requests = m.requests.clone();
            for r in requests.iter().skip(m.loaded.len()) {
                let found = self.load(r, &name)?;
                self.modules.list[no].loaded.push(found);
            }
            for next in &self.modules.list[no].loaded {
                if !seen.contains(next) {
                    seen.push(*next);
                    todo.push(*next);
                }
            }
        }
        Ok(())
    }

    // Linking.

    fn link(&mut self, no: No) -> Res<()> {
        let mut all = vec![no];
        let mut at = 0;
        while at < all.len() {
            for next in &self.modules.list[all[at]].loaded {
                if !all.contains(next) {
                    all.push(*next);
                }
            }
            at += 1;
        }
        all.retain(|no| self.modules.list[*no].status == Status::New);
        // Each has its variables and functions before any looks at another.
        for no in &all {
            if self.modules.list[*no].env != EnvId::NONE {
                continue;
            }
            if let Some(code) = self.modules.list[*no].code.clone() {
                let gen = self.start_module(&code, Value::Undefined);
                self.modules.list[*no].gen = gen;
                self.resume(gen, NEXT, Value::Undefined)?;
                self.modules.list[*no].env = self.saved_env(gen);
            }
        }
        for no in &all {
            for i in 0..self.modules.list[*no].passed.len() {
                let name = self.modules.list[*no].passed[i].0;
                self.resolve_or_throw(*no, name)?;
            }
            for i in 0..self.modules.list[*no].imports.len() {
                let m = &self.modules.list[*no];
                let (request, there, here) = m.imports[i];
                let (from, env) = (m.loaded[request], m.env);
                let place = match there {
                    None => self.namespace(from)?,
                    Some(name) => {
                        let target = self.resolve_or_throw(from, name)?;
                        self.place_of(target)?
                    }
                };
                if let Some(slot) = self.slot(env, here) {
                    self.heap.envs[env.at()].vars[slot as usize] = place;
                }
            }
        }
        for no in all {
            self.modules.list[no].status = Status::Linked;
        }
        Ok(())
    }
    fn slot(&self, env: EnvId, name: StrId) -> Option<u32> {
        let names = self.heap.envs[env.at()].names.as_ref()?;
        let at = names.vars.iter().position(|n| n.0 == name)?;
        Some(at as u32)
    }
    fn place_of(&mut self, target: Target) -> Res {
        match target {
            Target::Namespace(no) => self.namespace(no),
            Target::Local(no, name) => {
                let env = self.modules.list[no].env;
                let slot = self.slot(env, name);
                Ok(slot.map_or(Value::Undefined, |slot| Value::Ref(env, slot)))
            }
        }
    }
    fn resolve_or_throw(&mut self, no: No, name: StrId) -> Res<Target> {
        let what = match self.resolve_export(no, name, &mut vec![]) {
            Resolved::Found(target) => return Ok(target),
            Resolved::Nothing => "does not export",
            Resolved::Ambiguous => "has two exports for",
        };
        let name = self.heap.peek(name);
        let module = self.modules.list[no].name.clone();
        self.throw(
            ErrorKind::Syntax,
            format_args!("module {module} {what} {name}"),
        )
    }
    /// The value that an export of a module has now.
    pub(crate) fn export_value(&mut self, namespace: Value, name: StrId) -> Res {
        let known = |module: &Module| module.namespace == namespace;
        let (Some(no), Value::Obj(o)) = (self.modules.list.iter().position(known), namespace)
        else {
            return Ok(Value::Undefined);
        };
        self.resolve_or_throw(no, name)?;
        let key = self.heap.key_of(name);
        self.get(o, key)
    }
    fn resolve_export(&self, no: No, name: StrId, seen: &mut Vec<(No, StrId)>) -> Resolved {
        if seen.contains(&(no, name)) {
            return Resolved::Nothing;
        }
        seen.push((no, name));
        let m = &self.modules.list[no];
        if let Some((_, here)) = m.locals.iter().find(|l| l.0 == name) {
            return Resolved::Found(Target::Local(no, *here));
        }
        if let Some((_, request, there)) = m.passed.iter().find(|p| p.0 == name) {
            let from = m.loaded[*request];
            return match there {
                None => Resolved::Found(Target::Namespace(from)),
                Some(there) => self.resolve_export(from, *there, seen),
            };
        }
        if name == names::default {
            return Resolved::Nothing;
        }
        let mut found = None;
        for request in &m.stars {
            match self.resolve_export(m.loaded[*request], name, seen) {
                Resolved::Nothing => {}
                Resolved::Ambiguous => return Resolved::Ambiguous,
                Resolved::Found(target) => match found {
                    None => found = Some(target),
                    Some(old) if old == target => {}
                    Some(_) => return Resolved::Ambiguous,
                },
            }
        }
        found.map_or(Resolved::Nothing, Resolved::Found)
    }
    fn export_names(&self, no: No, seen: &mut Vec<No>, out: &mut Vec<StrId>) {
        if seen.contains(&no) {
            return;
        }
        seen.push(no);
        let m = &self.modules.list[no];
        let own = m.locals.iter().map(|l| l.0);
        out.extend(own.chain(m.passed.iter().map(|p| p.0)));
        for request in &m.stars {
            let mut more = vec![];
            self.export_names(m.loaded[*request], seen, &mut more);
            for name in more {
                if name != names::default && !out.contains(&name) {
                    out.push(name);
                }
            }
        }
    }
    /// The object that `import * as` gives (section 10.4.6).
    fn namespace(&mut self, no: No) -> Res {
        if let v @ Value::Obj(_) = self.modules.list[no].namespace {
            return Ok(v);
        }
        let mut found = vec![];
        self.export_names(no, &mut vec![], &mut found);
        let mut list: Vec<(JsStr, StrId)> = found.iter().map(|n| (self.heap.str(*n), *n)).collect();
        list.sort();
        let kind = Kind::Namespace(Box::new(Namespace { exports: vec![] }));
        let o = self.alloc_with(ObjId::NONE, kind);
        let v = Value::Obj(o);
        self.modules.list[no].namespace = v;
        let tag = Key::Sym(self.sym(sym::toStringTag));
        let text = self.text("Module");
        self.heap.add_prop(o, tag, text, 0);
        self.heap.m(o).flags |= FROZEN_SHUT;
        for (_, name) in list {
            if let Resolved::Found(target) = self.resolve_export(no, name, &mut vec![]) {
                let place = self.place_of(target)?;
                let key = match self.heap.str(name).index() {
                    Some(i) => Key::Idx(i),
                    None => Key::Str(name),
                };
                if let Kind::Namespace(n) = &mut self.heap.m(o).kind {
                    n.exports.push((key, place));
                }
            }
        }
        Ok(v)
    }

    // Running.

    fn evaluate(&mut self, no: No) -> Res<ObjId> {
        let mut no = no;
        if self.modules.list[no].status >= Status::Waiting {
            if self.modules.list[no].error.is_none() {
                no = self.modules.list[no].root;
            }
            if let Value::Obj(p) = self.modules.list[no].promise {
                return Ok(p);
            }
        }
        let p = self.new_promise_object();
        self.modules.list[no].promise = Value::Obj(p);
        let mut stack = vec![];
        match self.evaluate_inner(no, &mut stack, 0) {
            Ok(_) => {
                if self.modules.list[no].order.is_none() {
                    self.resolve_promise(p, Value::Undefined);
                }
            }
            Err(Value::Empty) => return Err(Value::Empty),
            Err(e) => {
                for m in stack {
                    self.modules.list[m].status = Status::Evaluated;
                    self.modules.list[m].error = Some(e);
                }
                self.reject_promise(p, e);
            }
        }
        Ok(p)
    }
    fn evaluate_inner(&mut self, no: No, stack: &mut Vec<No>, index: usize) -> Res<usize> {
        let m = &mut self.modules.list[no];
        match m.status {
            Status::Waiting | Status::Evaluated => return m.error.map_or(Ok(index), Err),
            Status::Evaluating => return Ok(index),
            _ => {}
        }
        if stack.len() > 5000 {
            return self.range_error("too many modules inside modules");
        }
        m.status = Status::Evaluating;
        (m.low, m.pending, m.root) = (index, 0, no);
        let mut next = index + 1;
        stack.push(no);
        for request in 0..self.modules.list[no].loaded.len() {
            let mut other = self.modules.list[no].loaded[request];
            next = self.evaluate_inner(other, stack, next)?;
            if self.modules.list[other].status == Status::Evaluating {
                let low = self.modules.list[other].low;
                let m = &mut self.modules.list[no];
                m.low = m.low.min(low);
            } else {
                other = self.modules.list[other].root;
                if let Some(e) = self.modules.list[other].error {
                    return Err(e);
                }
            }
            if self.modules.list[other].order.is_some() {
                self.modules.list[no].pending += 1;
                self.modules.list[other].parents.push(no);
            }
        }
        let m = &mut self.modules.list[no];
        let waits = m.code.as_ref().is_some_and(|c| c.is_async);
        if m.pending > 0 || waits {
            self.modules.orders += 1;
            m.order = Some(self.modules.orders);
            if m.pending == 0 {
                self.run_waiting(no)?;
            }
        } else {
            self.run_plain(no)?;
        }
        if self.modules.list[no].low == index {
            while let Some(other) = stack.pop() {
                let m = &mut self.modules.list[other];
                m.status = if m.order.is_none() {
                    Status::Evaluated
                } else {
                    Status::Waiting
                };
                m.root = no;
                if other == no {
                    break;
                }
            }
        }
        Ok(next)
    }
    fn run_plain(&mut self, no: No) -> Res<()> {
        let gen = self.modules.list[no].gen;
        if gen != ObjId::NONE {
            self.resume(gen, NEXT, Value::Undefined)?;
        }
        Ok(())
    }
    /// Run a module that awaits outside its functions.
    fn run_waiting(&mut self, no: No) -> Res<()> {
        let p = self.new_promise_object();
        let data = vec![Value::from(no)];
        let done = self.closure(module_done, 0, data.clone());
        let failed = self.closure(module_failed, 1, data);
        self.then_call(p, done, failed);
        let gen = self.modules.list[no].gen;
        self.set_gen_promise(gen, Value::Obj(p));
        self.resume(gen, NEXT, Value::Undefined)?;
        Ok(())
    }
    fn settle_module(&mut self, no: No, r: Res) {
        let m = &mut self.modules.list[no];
        (m.status, m.order) = (Status::Evaluated, None);
        if let Err(e) = r {
            m.error = Some(e);
        }
        if let Value::Obj(p) = m.promise {
            self.settle_promise(p, r);
        }
    }
    fn module_fulfilled(&mut self, no: No) -> Res<()> {
        if self.modules.list[no].status == Status::Evaluated {
            return Ok(());
        }
        self.settle_module(no, Ok(Value::Undefined));
        let mut ready = vec![];
        self.gather(no, &mut ready);
        ready.sort_by_key(|no| self.modules.list[*no].order);
        for no in ready {
            let m = &self.modules.list[no];
            if m.status == Status::Evaluated {
                continue;
            }
            if m.code.as_ref().is_some_and(|c| c.is_async) {
                self.run_waiting(no)?;
                continue;
            }
            match self.run_plain(no) {
                Ok(()) => self.settle_module(no, Ok(Value::Undefined)),
                Err(Value::Empty) => return Err(Value::Empty),
                Err(e) => self.module_rejected(no, e),
            }
        }
        Ok(())
    }
    /// The modules that waited for this one and now can run.
    fn gather(&mut self, no: No, ready: &mut Vec<No>) {
        for parent in self.modules.list[no].parents.clone() {
            let root = self.modules.list[parent].root;
            if ready.contains(&parent) || self.modules.list[root].error.is_some() {
                continue;
            }
            let m = &mut self.modules.list[parent];
            m.pending = m.pending.saturating_sub(1);
            if m.pending == 0 {
                ready.push(parent);
                if !self.modules.list[parent]
                    .code
                    .as_ref()
                    .is_some_and(|c| c.is_async)
                {
                    self.gather(parent, ready);
                }
            }
        }
    }
    fn module_rejected(&mut self, no: No, e: Value) {
        if self.modules.list[no].status == Status::Evaluated {
            return;
        }
        self.settle_module(no, Err(e));
        for parent in self.modules.list[no].parents.clone() {
            self.module_rejected(parent, e);
        }
    }

    // What the instructions do.

    pub(crate) fn import_meta(&mut self, source: &Rc<Source>) -> Value {
        let same = |m: &Module| m.source.as_ref().is_some_and(|s| Rc::ptr_eq(s, source));
        let Some(no) = self.modules.list.iter().position(same) else {
            return Value::Undefined;
        };
        if self.modules.list[no].meta.is_undefined() {
            let o = self.alloc_with(ObjId::NONE, Kind::Ordinary);
            let name = self.modules.list[no].name.clone();
            let name = self.text(name);
            self.heap.add_prop(o, Key::Str(names::url), name, WEC);
            self.modules.list[no].meta = Value::Obj(o);
        }
        self.modules.list[no].meta
    }
    /// What a text that would be a module asks for: the specifiers, and the types of those that
    /// are no scripts. A host that cannot wait for a file in `Host::module` gets them before.
    pub fn requests(&mut self, name: &str, text: impl Into<JsStr>) -> Res<Vec<(String, Option<String>)>> {
        let source = Source::new(name, text.into());
        let m = self.read_module(name.to_owned(), &source)?;
        let text = |vm: &mut Self, s: StrId| vm.heap.str(s).to_text();
        let each = m.requests.iter().map(|r| {
            let form = r.attributes.first().map(|a| text(self, a.1));
            (text(self, r.specifier), form)
        });
        let all = each.collect();
        self.modules.read.retain(|r| r.name != name);
        self.modules.read.push(m);
        Ok(all)
    }
    /// Let the host take `import()` over. It settles the promise, or gives it back to
    /// `import_now` once `Host::module` has all files.
    pub fn on_import(&mut self, f: impl Fn(&mut Vm, &str, &str, ObjId) + 'static) {
        self.importer = Some(Rc::new(f));
    }
    pub fn import_now(&mut self, specifier: &str, asker: &str, promise: ObjId) {
        let specifier = self.heap.string(specifier);
        let r = Request {
            specifier,
            attributes: vec![],
        };
        let no = self.load(&r, asker);
        let no = no.and_then(|no| self.load_all(no).map(|()| no));
        match no {
            Ok(no) => self.import_loaded(promise, no),
            Err(e) => self.reject_promise(promise, e),
        }
    }
    fn import_loaded(&mut self, p: ObjId, no: No) {
        let loaded = self.new_promise_object();
        self.resolve_promise(loaded, Value::Undefined);
        let data = vec![Value::Obj(p), Value::from(no)];
        let done = self.closure(import_loaded, 0, data);
        self.then_call(loaded, done, done);
    }
    /// `import(specifier, options)`
    pub(crate) fn import_call(&mut self, specifier: Value, options: Value) -> Res {
        let p = self.new_promise_object();
        if let (Some(f), true) = (self.importer.clone(), options.is_undefined()) {
            let specifier = match self.to_text(specifier) {
                Ok(s) => s,
                Err(Value::Empty) => return Err(Value::Empty),
                Err(e) => {
                    self.reject_promise(p, e);
                    return Ok(Value::Obj(p));
                }
            };
            let asker = self.asker();
            f(self, &specifier, &asker, p);
            return Ok(Value::Obj(p));
        }
        match self.import_start(specifier, options) {
            Ok(no) => self.import_loaded(p, no),
            Err(Value::Empty) => return Err(Value::Empty),
            Err(e) => self.reject_promise(p, e),
        }
        Ok(Value::Obj(p))
    }
    fn import_start(&mut self, specifier: Value, options: Value) -> Res<No> {
        let specifier = self.to_string(specifier)?;
        let mut r = Request {
            specifier,
            attributes: vec![],
        };
        if !options.is_undefined() {
            let Value::Obj(o) = options else {
                return self.type_error("the options of an import are an object");
            };
            match self.get(o, Key::Str(names::with))? {
                Value::Undefined => {}
                Value::Obj(with) => {
                    for key in self.own_keys(with)? {
                        let shows = self.get_own(with, key)?.is_some_and(|p| p.attrs & E != 0);
                        if let (true, false) = (shows, matches!(key, Key::Sym(_))) {
                            let v = self.get(with, key)?;
                            let Value::Str(v) = v else {
                                return self.type_error("an attribute of an import is a string");
                            };
                            if let Value::Str(key) = self.key_value(key) {
                                r.attributes.push((key, v));
                            }
                        }
                    }
                }
                _ => return self.type_error("the attributes of an import are an object"),
            }
        }
        if !self.attributes_fit(&r) {
            return self.type_error("an import has an attribute that is not known");
        }
        let asker = self.asker();
        let no = self.load(&r, &asker)?;
        self.load_all(no)?;
        Ok(no)
    }
    /// The name of the text that runs. One that `eval` or `Function` made has none of its own.
    fn asker(&self) -> String {
        let name = |f: &crate::vm::Frame| f.code.source.name.clone();
        let named = |n: &String| n != "eval" && n != "Function";
        let asker = self.frames.iter().rev().map(name).find(named);
        asker.unwrap_or_default()
    }
}

/// The imports and exports that the statements of a module say.
fn list_names(program: &Program, m: &mut Module) {
    let request = |r: &Request, list: &mut Vec<Request>| {
        list.iter().position(|old| old == r).unwrap_or_else(|| {
            list.push(r.clone());
            list.len() - 1
        })
    };
    for s in &program.body {
        match &s.kind {
            St::Import(import) => {
                let no = request(&import.request, &mut m.requests);
                let imports = import
                    .names
                    .iter()
                    .map(|(there, here, _)| (no, *there, *here));
                m.imports.extend(imports);
            }
            St::ExportFrom(from) => {
                let no = request(&from.request, &mut m.requests);
                if from.star {
                    m.stars.push(no);
                }
                let passed = from.names.iter().map(|(there, out)| (*out, no, *there));
                m.passed.extend(passed);
            }
            St::ExportNames(list) => m
                .locals
                .extend(list.iter().map(|(here, out)| (*out, *here))),
            St::ExportDecl(inner, default) => {
                for name in declared_names(inner) {
                    let out = if *default { names::default } else { name };
                    m.locals.push((out, name));
                }
            }
            St::ExportDefault(_) => m.locals.push((names::default, names::star_default)),
            _ => {}
        }
    }
    // What is imported and exported again belongs to the other module.
    let mut kept = vec![];
    for (out, here) in std::mem::take(&mut m.locals) {
        match m.imports.iter().find(|i| i.2 == here) {
            Some((no, there, _)) => m.passed.push((out, *no, *there)),
            None => kept.push((out, here)),
        }
    }
    m.locals = kept;
}

fn held_module(vm: &Vm, c: &Call, i: usize) -> No {
    match vm.held(c, i) {
        Value::Num(n) => n as No,
        _ => 0,
    }
}
fn module_done(vm: &mut Vm, c: &Call) -> Res {
    vm.module_fulfilled(held_module(vm, c, 0))?;
    Ok(Value::Undefined)
}
fn module_failed(vm: &mut Vm, c: &Call) -> Res {
    vm.module_rejected(held_module(vm, c, 0), c.arg(vm, 0));
    Ok(Value::Undefined)
}
/// The modules of an `import()` are there: link and run them.
fn import_loaded(vm: &mut Vm, c: &Call) -> Res {
    let no = held_module(vm, c, 1);
    let r = match vm.link(no) {
        Ok(()) => vm.evaluate(no),
        Err(e) => Err(e),
    };
    match r {
        Ok(p) => {
            let data = vec![vm.held(c, 0), Value::from(no)];
            let done = vm.closure(import_done, 0, data.clone());
            let failed = vm.closure(import_failed, 1, data);
            vm.then_call(p, done, failed);
        }
        Err(Value::Empty) => return Err(Value::Empty),
        Err(e) => {
            if let Value::Obj(p) = vm.held(c, 0) {
                vm.reject_promise(p, e);
            }
        }
    }
    Ok(Value::Undefined)
}
fn import_done(vm: &mut Vm, c: &Call) -> Res {
    let v = vm.namespace(held_module(vm, c, 1))?;
    if let Value::Obj(p) = vm.held(c, 0) {
        vm.resolve_promise(p, v);
    }
    Ok(Value::Undefined)
}
fn import_failed(vm: &mut Vm, c: &Call) -> Res {
    if let Value::Obj(p) = vm.held(c, 0) {
        vm.reject_promise(p, c.arg(vm, 0));
    }
    Ok(Value::Undefined)
}
