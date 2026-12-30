//! The functions of the user's own, and where variables live: Vim's reference manual,
//! userfunc.txt, and eval.txt, internal-variables.
use super::{
    commands::TOO_NESTED,
    expression::{
        is_name, name, no_variables, own_script, place_of, Step, Target, NO_KEY, OUTSIDE,
    },
    script::{Thrown, BAD_EXPRESSION, THROWN, UNDEFINED},
    startup::{End, Source},
    value::{between, counted, Callee, Dict, Shared, Value, FIXED},
    Editor, Input, Result,
};
use std::{io, io::Write, rc::Rc};
use Value::{Number, Text};

pub(crate) const UNKNOWN: &str = "E117: Unknown function:";
pub(crate) const MANY: &str = "E118: Too many arguments for function:";
pub(crate) const FEW: &str = "E119: Not enough arguments for function:";
/// Vim's message has the name of the function in its middle.
pub(crate) const EXISTS: &str = "E122: Function";
const NO_DICT: &str = "E725: Calling dict function without Dictionary:";
const DEEP: &str = "E132: Function call depth is higher than 'maxfuncdepth'";
const CAPITAL: &str = "E128: Function name must start with a capital or \"s:\":";
const NO_NAME: &str = "E129: Function name required";
const NO_PARENTHESIS: &str = "E124: Missing '(':";
const BAD_ARGUMENT: &str = "E125: Illegal argument:";
const DOTTED: &str = "E1203: Dot not allowed after a list:";
const NO_END: &str = "E126: Missing :endfunction";
const NO_USUAL: &str = "E989: Non-default argument follows default argument";
const NONE_THERE: &str = "E123: Undefined function:";
pub(crate) const IN_USE: &str = "E127: Cannot redefine function";
pub(crate) const STAYS: &str = "E131: Cannot delete function";
pub(crate) const OUTSIDE_FUNCTION: &str = "E461: Illegal variable name:";
const READ_ONLY: &str = "E46: Cannot change read-only variable";
const VARIABLE_CAPITAL: &str = "E704: Funcref variable name must start with a capital:";
const NO_LIST: &str = "E689: Can only index a List, Dictionary or Blob";
const NO_SLICE: &str = "E719: Cannot slice a Dictionary";
const NOT_A_LIST: &str = "E709: [:] requires a List or Blob value";
const MORE_ITEMS: &str = "E710: List value has more items than targets";
const FEWER_ITEMS: &str = "E711: List value does not have enough items";
/// How deep functions call each other: Vim's option maxfuncdepth.
const DEPTH: usize = 100;

/// The lines of a file or of a function, each with its number.
pub(crate) type Lines = Vec<(usize, Vec<u8>)>;

#[derive(Clone, Debug)]
pub(crate) struct Param {
    pub name: Vec<u8>,
    /// The expression for its value where a call has none.
    pub usual: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
pub(crate) enum Body {
    Lines(Rc<Lines>),
    Expression(Vec<u8>),
}

#[derive(Clone, Debug)]
pub(crate) struct Function {
    pub name: Vec<u8>,
    pub params: Vec<Param>,
    /// Whether it takes more arguments than it has names for.
    pub more: bool,
    pub abort: bool,
    pub range: bool,
    pub dict: bool,
    pub closure: bool,
    pub body: Body,
    /// The number of the script that made it, and which reading of it did.
    pub script: usize,
    pub read: usize,
    /// The variables around a function without a name, or one with "closure".
    pub outer: Option<Rc<Frame>>,
}

impl Function {
    pub fn named(name: &[u8]) -> Self {
        Self {
            name: name.to_vec(),
            params: Vec::new(),
            more: false,
            abort: false,
            range: false,
            dict: false,
            closure: false,
            body: Body::Lines(Rc::default()),
            script: 0,
            read: 0,
            outer: None,
        }
    }
    /// How a listing starts with it.
    fn head(&self) -> Vec<u8> {
        let mut out = [b"function ", &self.name[..], b"("].concat();
        for (i, param) in self.params.iter().enumerate() {
            out.extend(if i > 0 { &b", "[..] } else { b"" });
            out.extend(&param.name);
            if let Some(usual) = &param.usual {
                out.extend([b" = ", &usual[..]].concat());
            }
        }
        if self.more {
            out.extend(if self.params.is_empty() {
                &b"..."[..]
            } else {
                b", ..."
            });
        }
        out.push(b')');
        for (on, word) in [
            (self.abort, " abort"),
            (self.range, " range"),
            (self.dict, " dict"),
            (self.closure, " closure"),
        ] {
            out.extend(if on { word.as_bytes() } else { b"" });
        }
        out
    }
}

/// The variables of a function that runs.
#[derive(Debug)]
pub(crate) struct Frame {
    pub locals: Rc<Dict>,
    args: Rc<Dict>,
    /// Those around a function without a name, which finds its arguments by their names alone.
    outer: Option<Rc<Frame>>,
    bare: bool,
}
impl Frame {
    /// Give the variables away, and return the frame around it if nothing else has that.
    pub(crate) fn end(self, to: &mut Vec<Value>) -> Option<Self> {
        to.extend([self.locals, self.args].map(Value::Dict));
        self.outer.and_then(Rc::into_inner)
    }
}

/// Whether commands of files and functions define a function by this line, or list some.
pub(crate) fn defines(args: &[u8]) -> bool {
    let args = args.trim_ascii_start();
    !args.starts_with(b"/") && args.contains(&b'(')
}

impl Editor {
    /// The number of a file whose commands run, for the names of its own.
    pub(crate) fn number_of_script(&mut self, name: &[u8]) -> usize {
        let known = self.scripts.iter().position(|script| script == name);
        known.unwrap_or_else(|| {
            self.scripts.push(name.to_vec());
            self.scripts.len() - 1
        }) + 1
    }
    pub(crate) fn name_lambda(&mut self) -> Vec<u8> {
        self.lambdas += 1;
        format!("<lambda>{}", self.lambdas).into_bytes()
    }
    /// The whole name of a function: one of a script has the number of that.
    pub(crate) fn function_name(&self, name: &[u8]) -> Vec<u8> {
        let own = match name {
            [b's', b':', rest @ ..] => rest,
            _ if own_script(name) && name[1..4].eq_ignore_ascii_case(b"sid") => &name[5..],
            _ if own_script(name) => return [b"<SNR>", &name[5..]].concat(),
            _ => return name.strip_prefix(b"g:").unwrap_or(name).to_vec(),
        };
        [format!("<SNR>{}_", self.script).as_bytes(), own].concat()
    }
    /// A function by its whole name. One whose name has a # comes from a file of the folder
    /// ~/.vim/autoload.
    pub(crate) fn find_function(
        &mut self,
        name: &[u8],
        out: &mut dyn Write,
    ) -> Result<Option<Rc<Function>>> {
        if let Some(function) = self.functions.get(name) {
            return Ok(Some(function.clone()));
        }
        let Some(at) = name.iter().rposition(|&b| b == b'#') else {
            return Ok(None);
        };
        let file = String::from_utf8_lossy(&name[..at]).replace('#', "/");
        self.read_autoload(&format!("autoload/{file}.vim"), out)?;
        Ok(self.functions.get(name).cloned())
    }
    pub(crate) fn is_of_dict(&self, callee: &Callee) -> bool {
        let known = callee.function.as_ref();
        known
            .or_else(|| self.functions.get(&callee.name))
            .is_some_and(|function| function.dict)
    }

    /// The variables of a scope by its letter, for this file, window, page, or script.
    fn scope(&self, letter: u8) -> Rc<Dict> {
        let number = match letter {
            b'b' => self.number,
            b'w' => self.window_id,
            b't' => self.tab,
            b's' => self.script,
            _ => 0,
        };
        let mut scopes = self.scopes.borrow_mut();
        scopes
            .entry((letter, number))
            .or_insert_with(no_variables)
            .clone()
    }
    /// The variables of a file or a window by its number.
    pub(crate) fn scope_of(&self, letter: u8, number: usize) -> Rc<Dict> {
        let mut scopes = self.scopes.borrow_mut();
        scopes
            .entry((letter, number))
            .or_insert_with(no_variables)
            .clone()
    }
    /// The variables that a name is among, and the name there.
    fn place_of_variable<'a>(&self, name: &'a [u8]) -> Option<(Rc<Dict>, &'a [u8])> {
        let frame = self.frames.last();
        Some(match name {
            [b'a', b':', rest @ ..] => (frame?.args.clone(), rest),
            [b'l', b':', rest @ ..] => (frame?.locals.clone(), rest),
            [letter, b':', rest @ ..] => (self.scope(*letter), rest),
            name => {
                let mut around = frame;
                while let Some(frame) = around {
                    let scopes = match frame.bare {
                        true => [&frame.args, &frame.locals],
                        false => [&frame.locals, &frame.locals],
                    };
                    for scope in scopes {
                        if scope.items.borrow().contains_key(name) {
                            return Some((scope.clone(), name));
                        }
                    }
                    around = frame.outer.as_ref();
                }
                match frame {
                    Some(frame) => (frame.locals.clone(), name),
                    None => (self.scope(b'g'), name),
                }
            }
        })
    }
    pub(crate) fn variable(&self, name: &[u8]) -> Option<Value> {
        if let Some(name) = name.strip_prefix(b"v:") {
            return self.own_variable(name);
        }
        let (scope, rest) = self.place_of_variable(name)?;
        if rest.is_empty() {
            return Some(Value::Dict(scope));
        }
        let found = scope.items.borrow().get(rest).cloned();
        // Vim's reference manual, v:version: the oldest ones have their names also without v:.
        found.or_else(|| match name {
            b"version" | b"errmsg" | b"shell_error" | b"count" => self.own_variable(name),
            _ => None,
        })
    }
    pub(crate) fn has_variable(&self, name: &[u8]) -> bool {
        self.variable(name).is_some()
    }
    pub(crate) fn forget_variable(&mut self, name: &[u8]) -> bool {
        let Some((scope, rest)) = self.place_of_variable(name) else {
            return false;
        };
        self.locked.remove(&(Rc::as_ptr(&scope), rest.to_vec()));
        self.lead(name, None);
        let gone = scope.items.borrow_mut().remove(rest);
        gone.is_some()
    }
    /// The variables that hold the keys of <Leader> do so for the mappings that come after.
    fn lead(&mut self, name: &[u8], keys: Option<Vec<u8>>) {
        let plain = name.strip_prefix(b"g:").unwrap_or(name);
        let which = match plain {
            b"mapleader" => 0,
            b"maplocalleader" => 1,
            _ => return,
        };
        if self.frames.is_empty() || name.starts_with(b"g:") {
            self.maps.set_leader(which, keys);
        }
    }
    /// Give a variable a value.
    pub(crate) fn set_variable(&mut self, name: &[u8], value: Value) -> Result<()> {
        if let Some(own) = name.strip_prefix(b"v:") {
            if own == b"errmsg" || own == b"warningmsg" || own == b"statusmsg" {
                self.own_variables.insert(own.to_vec(), value);
                return Ok(());
            }
            let known = self.own_variable(own).is_some();
            let error = if known { READ_ONLY } else { OUTSIDE_FUNCTION };
            return Err(self.blame_quoted(name, error));
        }
        if name.starts_with(b"a:") {
            let error = match self.frames.is_empty() {
                true => OUTSIDE_FUNCTION,
                false => READ_ONLY,
            };
            return Err(self.blame_quoted(name, error));
        }
        let plain = name.get(2..).filter(|_| name[1] == b':').unwrap_or(name);
        if plain.first().is_some_and(u8::is_ascii_digit) {
            return Err(self.blame(name, UNDEFINED));
        }
        if plain.is_empty() || own_script(name) {
            return Err(self.blame(name, OUTSIDE_FUNCTION));
        }
        // Vim's reference manual, Funcref: one of a function has a capital, but for w:, t:, b:,
        // and s:.
        let free = name.len() > 1 && name[1] == b':' && b"wtbs".contains(&name[0]);
        if let Value::Function(_) = &value {
            if !free && !plain[0].is_ascii_uppercase() && !plain.contains(&b'#') {
                return Err(self.blame(name, VARIABLE_CAPITAL));
            }
        }
        let Some((scope, rest)) = self.place_of_variable(name) else {
            return Err(self.blame(name, OUTSIDE_FUNCTION));
        };
        if self.locked.contains(&(Rc::as_ptr(&scope), rest.to_vec())) {
            return Err(self.blame(name, FIXED));
        }
        self.lead(name, value.text().ok());
        // What it was goes away when nobody has the scope any more: it can hold that.
        let old = scope.items.borrow_mut().insert(rest.to_vec(), value);
        drop(old);
        Ok(())
    }
    fn blame_quoted(&mut self, name: &[u8], error: &'static str) -> &'static str {
        match error {
            READ_ONLY => {
                self.blame(&[b"\"", name, b"\""].concat(), READ_ONLY);
                super::script::LOCKED
            }
            _ => self.blame(name, error),
        }
    }
    /// :lockvar and :const, and :unlockvar.
    pub(crate) fn lock_variable(&mut self, name: &[u8], on: bool, depth: usize) -> Result<()> {
        let there = self
            .place_of_variable(name)
            .filter(|_| self.has_variable(name));
        let Some((scope, rest)) = there else {
            return match on {
                true => Err(self.blame(name, UNDEFINED)),
                false => Ok(()),
            };
        };
        let key = (Rc::as_ptr(&scope), rest.to_vec());
        if let Some(value) = scope.items.borrow().get(rest) {
            value.lock(on, depth)?;
        }
        match on {
            true => self.locked.insert(key),
            false => self.locked.remove(&key),
        };
        Ok(())
    }

    /// What holds the last item of a target, for a command that changes it or takes it away.
    fn holder(&mut self, target: &Target) -> Result<Value> {
        let whole = self.variable(&target.name);
        let mut value = whole.ok_or_else(|| self.blame(&target.name, UNDEFINED))?;
        for step in &target.steps[..target.steps.len() - 1] {
            let Step::Item(key) = step else {
                return Err("E708: [:] must come last");
            };
            value = self.item_of(&value, key)?;
        }
        Ok(value)
    }
    fn item_of(&mut self, value: &Value, key: &Value) -> Result<Value> {
        match value {
            Value::List(list) => {
                let (n, items) = (key.index()?, list.items.borrow());
                let item = place_of(n, items.len()).map(|at| items[at].clone());
                item.ok_or_else(|| self.blame(n.to_string().as_bytes(), OUTSIDE))
            }
            Value::Dict(dict) => {
                let key = key.text()?;
                let item = dict.items.borrow().get(&key).cloned();
                item.ok_or_else(|| self.blame(&[b"\"", &key[..], b"\""].concat(), NO_KEY))
            }
            _ => Err(NO_LIST),
        }
    }
    /// What a target holds, if anything.
    pub(crate) fn held(&mut self, target: &Target) -> Result<Option<Value>> {
        let Some(last) = target.steps.last() else {
            return Ok(self.variable(&target.name));
        };
        let holder = self.holder(target)?;
        match (last, &holder) {
            (Step::Item(key), Value::Dict(dict)) => {
                Ok(dict.items.borrow().get(&key.text()?).cloned())
            }
            (Step::Item(key), _) => self.item_of(&holder, key).map(Some),
            (Step::Items(..), _) => Err(NO_LIST),
        }
    }
    pub(crate) fn put(&mut self, target: &Target, value: Value) -> Result<()> {
        let Some(last) = target.steps.last() else {
            return self.set_variable(&target.name, value);
        };
        let holder = self.holder(target)?;
        let locked = |editor: &mut Self| editor.blame(&target.text, FIXED);
        match (last, &holder) {
            (Step::Item(key), Value::Dict(dict)) => {
                let key = key.text()?;
                let there = dict.items.borrow().contains_key(&key);
                if if there {
                    dict.fixed.get()
                } else {
                    dict.locked.get()
                } {
                    return Err(locked(self));
                }
                if let Value::Function(_) = value {
                    // One of a scope is a variable, which has a capital.
                    if Rc::ptr_eq(dict, &self.scope(b'g'))
                        && !key.first().is_some_and(u8::is_ascii_uppercase)
                    {
                        return Err(self.blame(&key, VARIABLE_CAPITAL));
                    }
                }
                let old = dict.items.borrow_mut().insert(key, value);
                drop(old);
            }
            (_, Value::List(_)) if target.dotted => {
                return Err(self.blame(&target.text, DOTTED));
            }
            (Step::Item(key), Value::List(list)) => {
                let n = key.index()?;
                if list.fixed.get() {
                    return Err(locked(self));
                }
                let Some(at) = place_of(n, list.items.borrow().len()) else {
                    return Err(self.blame(n.to_string().as_bytes(), OUTSIDE));
                };
                let old = std::mem::replace(&mut list.items.borrow_mut()[at], value);
                drop(old);
            }
            (&Step::Items(from, to), Value::List(list)) => {
                let Value::List(new) = &value else {
                    return Err(NOT_A_LIST);
                };
                if list.fixed.get() {
                    return Err(locked(self));
                }
                let mut new = new.items.borrow().clone();
                let length = list.items.borrow().len();
                let Some(start) = place_of(from, length) else {
                    return Err(self.blame(from.to_string().as_bytes(), OUTSIDE));
                };
                if let Some(to) = to.filter(|&to| counted(to, length) < start as i64) {
                    return Err(self.blame(to.to_string().as_bytes(), OUTSIDE));
                }
                let wanted = to.map(|to| {
                    let end = counted(to, length).saturating_add(1);
                    usize::try_from(end).unwrap_or(0).saturating_sub(start)
                });
                // Measured: the items that there are, or have a place, go in all the same.
                let more = wanted.is_some_and(|count| new.len() > count);
                new.truncate(wanted.unwrap_or(usize::MAX));
                let fewer = wanted.unwrap_or(length - start) > new.len();
                let end = (start + new.len()).min(length);
                if start + new.len() > length {
                    if let Err(error) = list.grows() {
                        return Err(self.blame(&target.text, error));
                    }
                }
                let old: Vec<_> = list.items.borrow_mut().splice(start..end, new).collect();
                drop(old);
                if more {
                    return Err(MORE_ITEMS);
                }
                if fewer {
                    return Err(FEWER_ITEMS);
                }
            }
            (Step::Items(..), Value::Dict(_)) => return Err(NO_SLICE),
            _ => return Err(NO_LIST),
        }
        Ok(())
    }
    /// :unlet with a name or an item. Fails if it is not there, and with `force` only if it is
    /// locked.
    pub(crate) fn take_away(&mut self, target: &Target, force: bool) -> Result<()> {
        let Some(last) = target.steps.last() else {
            return match self.forget_variable(&target.name) || force {
                true => Ok(()),
                false => Err(self.blame(
                    &[b"\"", &target.name[..], b"\""].concat(),
                    super::script::NO_VARIABLE,
                )),
            };
        };
        let holder = self.holder(target)?;
        match (last, &holder) {
            (Step::Item(key), Value::Dict(dict)) => {
                dict.open()
                    .map_err(|error| self.blame(&target.text, error))?;
                let key = key.text()?;
                let old = dict.items.borrow_mut().remove(&key);
                if old.is_none() {
                    return Err(self.blame(&[b"\"", &key[..], b"\""].concat(), NO_KEY));
                }
            }
            (step, Value::List(list)) => {
                list.open()
                    .map_err(|error| self.blame(&target.text, error))?;
                let length = list.items.borrow().len();
                let (from, to) = match step {
                    Step::Item(key) => {
                        let n = key.index()?;
                        (n, Some(n))
                    }
                    &Step::Items(from, to) => (from, to),
                };
                let Some(start) = place_of(from, length) else {
                    return Err(self.blame(from.to_string().as_bytes(), OUTSIDE));
                };
                let end = between(from, to.unwrap_or(-1), length).end;
                list.moved(start, end - start, 0);
                let old: Vec<_> = list.items.borrow_mut().drain(start..end).collect();
                drop(old);
            }
            _ => return Err(NO_LIST),
        }
        Ok(())
    }

    /// Read a file of the user's own that has functions, once.
    fn read_autoload(&mut self, place: &str, out: &mut dyn Write) -> Result<()> {
        for file in self.own_files(&[place]) {
            use std::os::unix::ffi::OsStrExt;
            let name = file.as_os_str().as_bytes();
            if self.scripts.iter().any(|script| script == name) {
                continue;
            }
            let mut nobody = io::empty();
            self.source_own(name, &mut Input::typed(&mut nobody), out)?;
        }
        Ok(())
    }

    /// Run a function with its arguments. `own` is the dictionary that it was found in.
    pub(crate) fn run_function(
        &mut self,
        function: &Rc<Function>,
        given: Vec<Value>,
        own: Option<Rc<Dict>>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let row = self.buffer.current().max(1);
        self.run_over(
            function,
            given,
            own,
            self.called_for.unwrap_or((row, row)),
            out,
        )
    }
    fn run_over(
        &mut self,
        function: &Rc<Function>,
        given: Vec<Value>,
        own: Option<Rc<Dict>>,
        lines: (usize, usize),
        out: &mut dyn Write,
    ) -> Result<Value> {
        let least = function.params.iter().filter(|param| param.usual.is_none());
        if given.len() < least.count() {
            return Err(self.blame(&function.name, FEW));
        }
        if given.len() > function.params.len() && !function.more {
            // A function without a name does not mind what it has no name for.
            if let Body::Lines(_) = function.body {
                return Err(self.blame(&function.name, MANY));
            }
        }
        if self.frames.len() >= DEPTH {
            return Err(DEEP);
        }
        if function.dict && own.is_none() {
            return Err(self.blame(&function.name, NO_DICT));
        }
        let (args, locals) = (no_variables(), no_variables());
        if let Some(own) = own.filter(|_| matches!(function.body, Body::Lines(_))) {
            locals
                .items
                .borrow_mut()
                .insert(b"self".to_vec(), Value::Dict(own));
        }
        let bare = matches!(function.body, Body::Expression(_));
        let frame = Rc::new(Frame {
            locals: locals.clone(),
            args: args.clone(),
            outer: function.outer.clone(),
            bare,
        });
        let called_for = self.called_for.take();
        self.frames.push(frame);
        let script = std::mem::replace(&mut self.script, function.script);
        let mut given = given.into_iter();
        let mut result = Ok(Number(0));
        for param in &function.params {
            let usual = param.usual.as_deref();
            let value = match (given.next(), usual) {
                (Some(Value::Special(super::value::Special::None)), Some(usual))
                | (None, Some(usual)) => match self.whole_value(usual, out) {
                    Ok(value) => value,
                    Err(error) => {
                        result = Err(error);
                        break;
                    }
                },
                (value, _) => value.unwrap_or(Number(0)),
            };
            args.items.borrow_mut().insert(param.name.clone(), value);
        }
        let rest: Vec<_> = given.collect();
        if !bare {
            let mut args = args.items.borrow_mut();
            for (i, value) in rest.iter().take(20).enumerate() {
                args.insert((i + 1).to_string().into_bytes(), value.clone());
            }
            args.insert(b"0".to_vec(), rest.len().into());
            args.insert(b"000".to_vec(), rest.into());
            args.insert(b"firstline".to_vec(), lines.0.into());
            args.insert(b"lastline".to_vec(), lines.1.into());
        }
        if result.is_ok() {
            result = match &function.body {
                Body::Expression(body) => self.whole_value(body, out),
                Body::Lines(body) => self.run_body(function, body, out),
            };
        }
        self.script = script;
        self.frames.pop();
        self.called_for = called_for;
        if !self.locked.is_empty() {
            self.locked
                .retain(|(scope, _)| *scope != Rc::as_ptr(&locals));
        }
        result
    }
    fn run_body(
        &mut self,
        function: &Function,
        lines: &Rc<Lines>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        self.sources.push(Source {
            function: true,
            ..Source::other(&function.name)
        });
        let branches = std::mem::take(&mut self.branches);
        let (trying, ended) = (self.trying, std::mem::take(&mut self.ended));
        let returned = self.returned.take();
        // Vim's reference manual, function-search-undo.
        let (pattern, given) = (self.last_pattern.clone(), self.pattern_given.take());
        let mut nobody = io::empty();
        let input = &mut Input::typed(&mut nobody);
        let result = self.run_all(lines, (0, None), None, function.abort, input, out);
        self.last_pattern = self.pattern_given.clone().unwrap_or(pattern);
        self.pattern_given = self.pattern_given.take().or(given);
        let value = std::mem::replace(&mut self.returned, returned);
        let open = !self.ended && self.branches.last().is_some();
        let result = match (result, self.branches.last()) {
            (Ok(End::Done), Some(branch)) if open => {
                let error = branch.missing();
                self.wrong_line(error, out).map(|()| End::Done)
            }
            (result, _) => result,
        };
        (self.branches, self.trying, self.ended) = (branches, trying, ended);
        self.sources.pop();
        Ok(match (result?, value) {
            // Measured: a function that ends because of an error has -1.
            (End::Aborted, _) => {
                self.gave_up = true;
                Number(-1)
            }
            (_, value) => value.unwrap_or(Number(0)),
        })
    }

    /// :call, with the lines that it is for.
    pub(crate) fn call_over<'a>(
        &mut self,
        range: Option<(usize, usize)>,
        args: &'a [u8],
        out: &mut dyn Write,
    ) -> Result<&'a [u8]> {
        let args = args.trim_ascii_start();
        if args.is_empty() {
            return Err("Argument required");
        }
        let Some((low, high)) = range else {
            return self.evaluate(args, false, out).map(|(_, rest)| rest);
        };
        self.buffer.check(low.max(1), high)?;
        let whole = self.function_name(name(&mut &args[..]));
        let ranged = self
            .find_function(&whole, out)?
            .is_some_and(|function| function.range);
        let mut rest = args;
        for row in low.max(1)..=if ranged { low } else { high } {
            self.checkpoint()?;
            // Measured: the function can take the next line away, or go to another file, where
            // the numbers go on.
            self.buffer.lend();
            if row > self.buffer.rows() {
                return Err(super::ADDRESS);
            }
            self.buffer.focus(row);
            (self.cursor, self.typed) = (0, true);
            self.called_for = Some((low, high));
            let result = self.evaluate(args, false, out);
            self.called_for = None;
            // The cursor is still there if the function has not moved it.
            self.typed |= self.buffer.current() == row;
            rest = result?.1;
        }
        Ok(rest)
    }

    /// :function. The lines of a new one come from `more`, each with its number.
    pub(crate) fn define_function(
        &mut self,
        args: &[u8],
        mut more: impl FnMut() -> Option<(usize, Vec<u8>)>,
        out: &mut dyn Write,
    ) -> Result<Vec<u8>> {
        let force = args.starts_with(b"!");
        let mut s = args[usize::from(force)..].trim_ascii_start();
        // The lines go away with it, whatever is wrong with the first one.
        let mut lines = Vec::new();
        let mut rest = Vec::new();
        let (mut depth, mut ended) = (0, false);
        while let Some((row, line)) = more() {
            let (word, tail) = word_of(&line);
            let is = |full: &[u8], least: usize| word.len() >= least && full.starts_with(word);
            if is(b"endfunction", 4) {
                if depth == 0 {
                    let tail = tail.trim_ascii_start();
                    rest = tail.strip_prefix(b"|").unwrap_or_default().to_vec();
                    ended = true;
                    break;
                }
                depth -= 1;
            } else if is(b"function", 2) && defines(tail) {
                depth += 1;
            }
            lines.push((row, line));
        }
        let target = match own_script(s) {
            true => Target {
                name: name(&mut s).to_vec(),
                steps: Vec::new(),
                text: Vec::new(),
                dotted: false,
            },
            false => self.target(&mut s, out).map_err(|error| match error {
                BAD_EXPRESSION => NO_NAME,
                error => error,
            })?,
        };
        let s = s.trim_ascii_start();
        let Some(mut s) = s.strip_prefix(b"(") else {
            return Err(self.blame(s, NO_PARENTHESIS));
        };
        let mut function = Function::named(&target.name);
        loop {
            s = s.trim_ascii_start();
            if let Some(tail) = s.strip_prefix(b")") {
                s = tail;
                break;
            }
            if let Some(tail) = s.strip_prefix(b"...") {
                function.more = true;
                s = tail.trim_ascii_start();
                s = s
                    .strip_prefix(b")")
                    .ok_or_else(|| self.blame(s, BAD_ARGUMENT))?;
                break;
            }
            let count = s.iter().take_while(|b| is_name(b)).count();
            let bad = count == 0 || s[0].is_ascii_digit();
            if bad || matches!(&s[..count], b"firstline" | b"lastline") {
                return Err(self.blame(s, BAD_ARGUMENT));
            }
            let (param, tail) = s.split_at(count);
            s = tail.trim_ascii_start();
            let mut usual = None;
            if let Some(tail) = s.strip_prefix(b"=") {
                let tail = tail.trim_ascii_start();
                let after = self.evaluate(tail, true, out)?.1;
                usual = Some(tail[..tail.len() - after.len()].trim_ascii_end().to_vec());
                s = after.trim_ascii_start();
            } else if function.params.iter().any(|param| param.usual.is_some()) {
                return Err(NO_USUAL);
            }
            let name = param.to_vec();
            function.params.push(Param { name, usual });
            s = s.strip_prefix(b",").unwrap_or(s);
        }
        loop {
            s = s.trim_ascii_start();
            let word;
            (word, s) = s.split_at(s.iter().take_while(|b| b.is_ascii_alphabetic()).count());
            match word {
                b"abort" => function.abort = true,
                b"range" => function.range = true,
                b"dict" => function.dict = true,
                b"closure" => function.closure = true,
                b"" if s.is_empty() || s.starts_with(b"\"") => break,
                word => {
                    let s = [word, s].concat();
                    return Err(self.blame(&s, "Trailing characters"));
                }
            }
        }
        if !ended {
            return Err(NO_END);
        }
        (function.script, function.read) = (self.script, self.reading);
        function.body = Body::Lines(Rc::new(lines));
        if function.closure {
            function.outer = self.frames.last().cloned();
        }
        if !target.steps.is_empty() {
            // One of a dictionary has a number for its name.
            self.numbered_functions += 1;
            function.name = self.numbered_functions.to_string().into_bytes();
            function.dict = true;
            if self.held(&target)?.is_some() && !force {
                return Err("E717: Dictionary entry already exists");
            }
            let callee = Callee {
                name: function.name.clone(),
                function: Some(Rc::new(function)),
                given: Vec::new(),
                own: None,
            };
            self.put(&target, Value::Function(Rc::new(callee)))?;
            return Ok(rest);
        }
        let whole = self.function_name(&target.name);
        let plain = whole.first().is_some_and(u8::is_ascii_uppercase) || own_script(&whole);
        if !plain && !whole.contains(&b'#')
            || target.name.get(1) == Some(&b':') && !b"sg".contains(&target.name[0])
        {
            return Err(self.blame(&target.name, CAPITAL));
        }
        if let Some(old) = self.functions.get(&whole) {
            // A script that is read again makes its functions again.
            let again = (old.script, self.script > 0) == (self.script, true);
            if !force && !(again && old.read != self.reading) {
                return Err(self.blame(&whole, EXISTS));
            }
            if self.runs(&whole) {
                return Err(self.blame(&whole, IN_USE));
            }
        }
        function.name.clone_from(&whole);
        self.functions.insert(whole, Rc::new(function));
        Ok(rest)
    }
    /// :function without lines, which lists some.
    pub(crate) fn list_functions(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        let args = args.trim_ascii();
        let mut text = Vec::new();
        if args.is_empty() || args.starts_with(b"/") {
            let pattern = match args.strip_prefix(b"/") {
                Some(pattern) => {
                    Some(self.script_pattern(pattern.strip_suffix(b"/").unwrap_or(pattern), false)?)
                }
                None => None,
            };
            for (name, function) in &self.functions {
                let found = pattern.as_ref().map(|pattern| pattern.find_in(name, 1));
                if found.is_none_or(|found| matches!(found, Ok(Some(_)))) {
                    text.extend([&function.head()[..], b"\n"].concat());
                }
            }
        } else {
            let whole = self.function_name(name(&mut &args[..]));
            let Some(function) = self.find_function(&whole, out)? else {
                return Err(self.blame(args, NONE_THERE));
            };
            text.extend([b"   ", &function.head()[..], b"\n"].concat());
            if let Body::Lines(lines) = &function.body {
                for (row, line) in lines.iter() {
                    text.extend(format!("{row:<3}").bytes());
                    let line = if line.is_empty() { &b" "[..] } else { line };
                    text.extend([line, b"\n"].concat());
                }
            }
            text.extend(b"   endfunction\n");
        }
        match text.strip_suffix(b"\n") {
            Some(text) => self.echo(text, false, out),
            None => Ok(()),
        }
    }
    /// Whether a function is one of those that run.
    fn runs(&self, name: &[u8]) -> bool {
        let mut sources = self.sources.iter();
        sources.any(|source| source.function && source.name == name)
    }
    pub(crate) fn delete_function(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        let force = args.starts_with(b"!");
        let mut s = args[usize::from(force)..].trim_ascii();
        if !own_script(s) {
            let target = self.target(&mut s, out)?;
            if !target.steps.is_empty() {
                return self.take_away(&target, force);
            }
            s = &args[usize::from(force)..];
        }
        let name = s.trim_ascii();
        let whole = self.function_name(name);
        if self.runs(&whole) {
            return Err(self.blame(&whole, STAYS));
        }
        match self.functions.remove(&whole).is_some() || force {
            true => Ok(()),
            false => Err(self.blame(name, UNKNOWN)),
        }
    }
    /// The value that function() and funcref() make.
    pub(crate) fn callee(
        &mut self,
        given: &[Value],
        bound: bool,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let mut callee = match &given[0] {
            Value::Function(callee) => (**callee).clone(),
            name => {
                let text = name.text()?;
                let whole = self.function_name(&text);
                let lower = whole.first().is_some_and(u8::is_ascii_lowercase);
                let plain = lower && !whole.contains(&b'#');
                let known = self.find_function(&whole, out)?;
                let there = match plain {
                    true => super::builtin::is_known(&whole),
                    // Vim's reference manual, function(): one of autoload need not be there.
                    false => known.is_some() || whole.contains(&b'#'),
                };
                if !there {
                    return Err(self.blame(&text, "E700: Unknown function:"));
                }
                Callee {
                    name: whole,
                    function: known.filter(|_| bound),
                    given: Vec::new(),
                    own: None,
                }
            }
        };
        for value in &given[1..] {
            match value {
                Value::List(list) => callee.given.extend(list.items.borrow().iter().cloned()),
                Value::Dict(own) => callee.own = Some(own.clone()),
                _ => return Err("E923: Second argument of function() must be a list or a dict"),
            }
        }
        Ok(Value::Function(Rc::new(callee)))
    }
    /// The value of v: with a name, if there is one.
    fn own_variable(&self, name: &[u8]) -> Option<Value> {
        use super::{script, value::Special};
        if let Some(value) = self.own_variables.get(name) {
            return Some(value.clone());
        }
        let caught = self.caught.as_ref();
        Some(match name {
            b"version" => Number(script::VERSION),
            b"versionlong" => Number(script::VERSION * 10_000 + script::PATCH),
            b"true" => Value::Special(Special::True),
            b"false" => Value::Special(Special::False),
            b"null" => Value::Special(Special::Null),
            b"none" => Value::Special(Special::None),
            b"progname" | b"progpath" => {
                use std::os::unix::ffi::OsStrExt;
                let own = std::env::args_os().next().unwrap_or_default();
                let start = own.as_bytes().iter().rposition(|&b| b == b'/');
                Text(match name {
                    b"progname" => own.as_bytes()[start.map_or(0, |at| at + 1)..].to_vec(),
                    _ => own.as_bytes().to_vec(),
                })
            }
            b"exception" => Text(caught.map_or(Vec::new(), |caught| caught.text.clone())),
            b"throwpoint" => Text(caught.map_or(Vec::new(), |caught| caught.place.clone())),
            b"count" => Number(self.given.0 as i64),
            b"count1" => Number(self.given.0.max(1) as i64),
            b"operator" => Text(self.given.2.clone()),
            // No session is ever loaded.
            b"errmsg" | b"this_session" => Text(Vec::new()),
            b"shell_error" => Number(0),
            b"register" => Text(vec![self.given.1.unwrap_or(b'"')]),
            b"hlsearch" => self.flag("hlsearch").into(),
            b"vim_did_enter" => (!self.starting && !self.opening).into(),
            b"servername" => Text(Vec::new()),
            b"lang" | b"ctype" | b"lc_time" => {
                let name = ["LC_ALL", "LC_CTYPE", "LANG"]
                    .iter()
                    .find_map(std::env::var_os);
                Text(name.map_or(b"C".to_vec(), |name| name.into_encoded_bytes()))
            }
            b"foldstart" | b"foldend" | b"foldlevel" | b"lnum" => Number(0),
            b"folddashes" => Text(Vec::new()),
            b"numbermax" => Number(i64::MAX),
            b"numbermin" => Number(i64::MIN),
            b"numbersize" => Number(64),
            b"maxcol" => Number(i64::from(i32::MAX)),
            b"t_number" => Number(0),
            b"t_string" => Number(1),
            b"t_func" => Number(2),
            b"t_list" => Number(3),
            b"t_dict" => Number(4),
            b"t_float" => Number(5),
            b"t_bool" => Number(6),
            b"t_none" => Number(7),
            b"" => Value::Dict(Shared::new(self.own_variables.clone())),
            _ => return None,
        })
    }
    /// Turn an error of a command into an exception, if commands try something now.
    pub(crate) fn caught_error(&mut self, error: &'static str, command: &[u8]) -> &'static str {
        let ends = matches!(error, THROWN | super::REFUSED | "Interrupted");
        let muted = self.muted.is_some_and(|tries| self.trying <= tries);
        if self.trying == 0 || muted || ends {
            return error;
        }
        let before = self.own_variables.get(&b"errmsg"[..]).cloned();
        let about = self.explain(error);
        // An error that something catches is none.
        match before {
            Some(before) => self.own_variables.insert(b"errmsg".to_vec(), before),
            None => self.own_variables.remove(&b"errmsg"[..]),
        };
        // The name of a file comes after what is wrong with it.
        let named = about.strip_prefix(b"\"").and_then(|about| {
            let end = about.windows(3).position(|part| part == b"\" E")?;
            Some([&about[end + 2..], b" (", &about[..end], b")"].concat())
        });
        let about = named.unwrap_or(about);
        let name = match command {
            b"" => b"Vim:".to_vec(),
            // Measured: the command that is one too many is not named.
            _ if error == TOO_NESTED => b"Vim:".to_vec(),
            command => [b"Vim(", command, b"):"].concat(),
        };
        let place = self.throw_place();
        self.thrown = Some(Thrown {
            text: [&name[..], &about].concat(),
            place,
            error: Some(error),
        });
        THROWN
    }
}

/// The name of a line's command, and what comes after it.
pub(crate) fn word_of(line: &[u8]) -> (&[u8], &[u8]) {
    let blank = |b: &&u8| matches!(b, b' ' | b'\t' | b':');
    let line = &line[line.iter().take_while(blank).count()..];
    line.split_at(line.iter().take_while(|b| b.is_ascii_alphabetic()).count())
}
