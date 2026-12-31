//! The functions of the user's own, and where variables live: Vim's reference manual,
//! userfunc.txt, and eval.txt, internal-variables.
use super::{
    commands::TOO_NESTED,
    expression::{
        after_blanks, is_name, name, no_variables, own_script, place_of, Step, Target,
        BLOB_OUTSIDE, NO_KEY, OUTSIDE, SAME_NAME,
    },
    interrupt::{self, INTERRUPTED},
    script::{Thrown, THROWN, UNDEFINED},
    startup::{End, Source},
    value::{between, counted, list_key, Callee, Change, Dict, List, Shared, Special, Value, FIXED},
    vim9::Closure,
    Editor, Input, Result,
};
use std::{
    cell::{OnceCell, RefCell},
    io,
    io::Write,
    rc::Rc,
};
use Value::{Number, Text};

pub(crate) const UNKNOWN: &str = "E117: Unknown function:";
pub(crate) const MANY: &str = "E118: Too many arguments for function:";
/// How many arguments a function takes at most: Vim's reference manual, E740.
const MOST: usize = 20;
pub(crate) const FEW: &str = "E119: Not enough arguments for function:";
/// Vim's message has the name of the function in its middle.
pub(crate) const EXISTS: &str = "E122: Function";
const NO_DICT: &str = "E725: Calling dict function without Dictionary:";
const DEEP: &str = "E132: Function call depth is higher than 'maxfuncdepth'";
const CAPITAL: &str = "E128: Function name must start with a capital or \"s:\":";
const NO_NAME: &str = "E129: Function name required";
const NO_PARENTHESIS: &str = "E124: Missing '(':";
const BAD_ARGUMENT: &str = "E125: Illegal argument:";
/// The text of the message is all in the detail.
pub(crate) const WHOLE: &str = "%s";
pub(crate) const WRONG_ARGUMENT: &str = "E475: Invalid argument:";
const COLON: &str = "E884: Function name cannot contain a colon:";
const NO_PARENTHESES: &str = "E107: Missing parentheses:";
const TOP_CLOSURE: &str = "E932: Closure function should not be at top level:";
const OTHER_FILE: &str = "E746: Function name does not match script file name:";
pub(crate) const ONLY_NAME_FIXED: &str = "E1122: Variable is locked:";
const FUNCTION_THERE: &str = "E705: Variable name conflicts with existing function:";
const NO_REMOVAL: &str = "E795: Cannot delete variable";
const NOT_DEFERRED: &str = "E193: defer not inside a function";
const BOUND_DEFERRED: &str = "E1300: Cannot use a partial with dictionary for :defer";
const NO_OLD_FILES: &str = "E963: Setting v:oldfiles to value with wrong type";
const BYTES_WRONG: &str = "E972: Blob value does not have the right number of bytes";
const NO_END: &str = "E126: Missing :endfunction";
const NO_USUAL: &str = "E989: Non-default argument follows default argument";
const NONE_THERE: &str = "E123: Undefined function:";
pub(crate) const IN_USE: &str = "E127: Cannot redefine function";
pub(crate) const STAYS: &str = "E131: Cannot delete function";
pub(crate) const OUTSIDE_FUNCTION: &str = "E461: Illegal variable name:";
const READ_ONLY: &str = "E46: Cannot change read-only variable";
const VARIABLE_CAPITAL: &str = "E704: Funcref variable name must start with a capital:";
pub(crate) const NO_SLICE: &str = "E719: Cannot slice a Dictionary";
pub(crate) const NOT_A_LIST: &str = "E709: [:] requires a List or Blob value";
const MORE_ITEMS: &str = "E710: List value has more items than targets";
const FEWER_ITEMS: &str = "E711: List value does not have enough items";
/// How deep functions call each other at most, whatever the option maxfuncdepth says: there is
/// no more room for them.
pub(crate) const DEEPEST: usize = 1000;

/// How many items a slice from a place to another one has, also those that are not there yet.
fn places(start: usize, to: i64, length: usize) -> usize {
    let end = counted(to, length).saturating_add(1);
    usize::try_from(end).unwrap_or(0).saturating_sub(start)
}

/// The place of an item that a command changes. Measured: a number too far before the first item
/// means that one.
fn reached(n: i64, length: usize) -> Option<usize> {
    place_of(n, length).or((n < 0 && length > 0).then_some(0))
}
/// The variable with the number of changes of a file.
const CHANGES: &[u8] = b"b:changedtick";
const MORE_TEXT: &str = "E488: Trailing characters:";
pub(crate) const ARGUMENT_REQUIRED: &str = "E471: Argument required:";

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
    /// One of Vim9 script.
    Nine(Rc<Closure>),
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
    /// The line of the script that it starts in.
    pub row: usize,
    /// The variables around a function without a name, or one with "closure".
    pub outer: Option<Rc<Frame>>,
    /// Whether a script of the sandbox made it, so that it runs there whoever calls it.
    pub boxed: bool,
}

/// What :defer keeps: a function, its arguments, and whether that was in the sandbox.
#[derive(Debug)]
pub(crate) struct Deferred {
    function: Value,
    given: Vec<Value>,
    boxed: bool,
}

/// Whether something writes, or only finds out whether it could.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Turn {
    Checks,
    Writes,
}

impl Function {
    pub fn named(name: &[u8]) -> Self {
        Self {
            boxed: false,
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
            row: 0,
            outer: None,
        }
    }
    /// How a listing starts with it.
    fn head(&self) -> Vec<u8> {
        if let Some(def) = super::vim9::def_of(self) {
            return def.heading();
        }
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
    /// The arguments with a:. A function without a name has its named ones among the others,
    /// and these only when something asks for them.
    args: OnceCell<Rc<Dict>>,
    /// The arguments that have no name, and the lines that a call is for.
    rest: RefCell<Vec<Value>>,
    lines: (usize, usize),
    /// The variables around a function without a name, or one with "closure".
    outer: Option<Rc<Frame>>,
    /// What :defer keeps for the end of the function.
    deferred: RefCell<Vec<Deferred>>,
}
impl Frame {
    /// That of a function that has no variables here.
    pub(crate) fn none() -> Rc<Self> {
        Rc::new(Self {
            locals: no_variables(),
            args: OnceCell::new(),
            rest: RefCell::default(),
            lines: (0, 0),
            outer: None,
            deferred: RefCell::default(),
        })
    }
    /// Give the variables away, and return the frame around it if nothing else has that.
    pub(crate) fn end(self, to: &mut Vec<Value>) -> Option<Self> {
        to.push(Value::Dict(self.locals));
        to.extend(self.args.into_inner().map(Value::Dict));
        to.append(&mut self.rest.into_inner());
        for kept in self.deferred.into_inner() {
            to.push(kept.function);
            to.extend(kept.given);
        }
        self.outer.and_then(Rc::into_inner)
    }
    /// The values that it holds, and the frame around it. Nothing if something changes them.
    pub(crate) fn held(&self) -> Option<(Vec<Value>, Option<&Rc<Self>>)> {
        let mut all = vec![Value::Dict(self.locals.clone())];
        all.extend(self.args.get().cloned().map(Value::Dict));
        all.extend(self.rest.try_borrow().ok()?.iter().cloned());
        for kept in self.deferred.try_borrow().ok()?.iter() {
            all.push(kept.function.clone());
            all.extend(kept.given.iter().cloned());
        }
        Some((all, self.outer.as_ref()))
    }
    fn args(&self) -> &Rc<Dict> {
        self.args.get_or_init(|| {
            let args = no_variables();
            self.give_rest(&mut args.items.borrow_mut());
            args
        })
    }
    fn give_rest(&self, args: &mut std::collections::BTreeMap<Vec<u8>, Value>) {
        let rest = self.rest.take();
        for (i, value) in rest.iter().take(20).enumerate() {
            args.insert((i + 1).to_string().into_bytes(), value.clone());
        }
        args.insert(b"0".to_vec(), rest.len().into());
        args.insert(b"000".to_vec(), rest.into());
        args.insert(b"firstline".to_vec(), self.lines.0.into());
        args.insert(b"lastline".to_vec(), self.lines.1.into());
    }
}

/// Whether commands of files and functions define a function by this line, or list some.
pub(crate) fn defines(args: &[u8]) -> bool {
    let args = args.trim_ascii_start();
    !args.starts_with(b"/") && args.contains(&b'(')
}

/// What :let makes of an item with a sign such as +=.
pub(crate) enum Made {
    New(Value),
    /// The list or the blob itself gets more items, and so whoever else has it sees that.
    Grows(Value, Value),
}

impl Editor {
    /// Run code that a script kept for later: a function, a call of :defer, or the expression
    /// of an option. All of that comes through here, and what a script of the sandbox kept runs
    /// in the sandbox, whoever asks for it.
    pub fn run_stored<T>(&mut self, boxed: bool, run: impl FnOnce(&mut Self) -> T) -> T {
        self.sandboxes += usize::from(boxed);
        // Vim9 script reads the names of its own functions where it stores them.
        let new = self.speak(None);
        let result = run(self);
        self.speak(new);
        self.sandboxes -= usize::from(boxed);
        result
    }
    /// Whether what a script keeps now runs in the sandbox later.
    pub fn is_boxed(&self) -> bool {
        self.sandboxes > 0
    }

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
            _ => {
                let own = self.own_function(name);
                return own.unwrap_or_else(|| name.strip_prefix(b"g:").unwrap_or(name).to_vec());
            }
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
        match self.known_function(name, out)? {
            None if self.ask_for("FuncUndefined", name, out)? => {
                Ok(self.functions.get(name).cloned())
            }
            known => Ok(known),
        }
    }
    /// The same without asking the commands of an event for it.
    pub(crate) fn known_function(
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
    /// The value of a variable. One of a file of autoload has that file read first, if it is not
    /// there yet: Vim's reference manual, autoload.
    pub(crate) fn variable_or_loaded(
        &mut self,
        name: &[u8],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let value = self.variable(name);
        let own = name.strip_prefix(b"g:").unwrap_or(name);
        let Some(at) = own
            .iter()
            .rposition(|&b| b == b'#')
            .filter(|_| value.is_none())
        else {
            return Ok(value);
        };
        let file = String::from_utf8_lossy(&own[..at]).replace('#', "/");
        self.read_autoload(&format!("autoload/{file}.vim"), out)?;
        Ok(self.variable(name))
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
        let (pick, name): (fn(&Frame) -> &Rc<Dict>, _) = match name {
            [b'a', b':', rest @ ..] => (Frame::args, rest),
            [b'l', b':', rest @ ..] => (|frame| &frame.locals, rest),
            [letter, b':', rest @ ..] => return Some((self.scope(*letter), rest)),
            _ if frame.is_none() => return Some((self.scope(b'g'), name)),
            _ => (|frame| &frame.locals, name),
        };
        let frame = frame?;
        let mut around = Some(frame).filter(|_| !name.is_empty());
        while let Some(frame) = around {
            let scope = pick(frame);
            if scope.items.borrow().contains_key(name) {
                return Some((scope.clone(), name));
            }
            around = frame.outer.as_ref();
        }
        Some((pick(frame).clone(), name))
    }
    pub(crate) fn variable(&self, name: &[u8]) -> Option<Value> {
        if let Some(name) = name.strip_prefix(b"v:") {
            return self.own_variable(name);
        }
        let changes = || Number(self.change_tick());
        if name == CHANGES {
            return Some(changes());
        }
        if let Some(value) = self.value_of_new(name) {
            return Some(value);
        }
        let (scope, rest) = self.place_of_variable(name)?;
        if rest.is_empty() {
            if name == b"b:" {
                let mut items = scope.items.borrow_mut();
                items.insert(CHANGES[2..].to_vec(), changes());
            }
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
        scope.loosen(rest);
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
    /// Fail for a variable of v: that nothing can change.
    pub(crate) fn can_be_set(&mut self, name: &[u8]) -> Result<()> {
        let fixed = name
            .strip_prefix(b"v:")
            .is_some_and(|own| !SETTABLE.contains(&own) && self.own_variable(own).is_some());
        match fixed || name == CHANGES {
            true => Err(self.blame_quoted(name, READ_ONLY)),
            false => Ok(()),
        }
    }
    /// Give a variable a value.
    pub(crate) fn set_variable(&mut self, name: &[u8], value: Value) -> Result<()> {
        self.set_or_check(name, value, Turn::Writes)
    }
    fn set_or_check(&mut self, name: &[u8], value: Value, turn: Turn) -> Result<()> {
        if let Some(own) = name.strip_prefix(b"v:") {
            if matches!(value, Value::Function(_)) && self.own_variable(own).is_some() {
                return Err(self.blame(name, VARIABLE_CAPITAL));
            }
            let value = match own {
                b"errmsg" | b"warningmsg" | b"statusmsg" | b"this_session" | b"char"
                | b"swapchoice" | b"swapcommand" | b"fcs_choice" => Text(value.text()?),
                b"searchforward" | b"hlsearch" | b"mouse_win" | b"mouse_winid" | b"mouse_lnum"
                | b"mouse_col" | b"lnum" | b"foldstart" | b"foldend" | b"foldlevel"
                | b"testing" => Number(value.number()?),
                b"folddashes" | b"scrollstart" => Text(value.text()?),
                b"completed_item" => match value {
                    Value::Dict(_) => value,
                    _ => return Err(self.blame_quoted(name, READ_ONLY)),
                },
                b"oldfiles" => match value {
                    Value::List(_) => value,
                    _ => return Err(NO_OLD_FILES),
                },
                b"errors" => match value {
                    Value::List(_) => value,
                    _ => return Err("E963: Setting v:errors to value with wrong type"),
                },
                _ => {
                    let known = self.own_variable(own).is_some();
                    let error = if known { READ_ONLY } else { OUTSIDE_FUNCTION };
                    return Err(self.blame_quoted(name, error));
                }
            };
            if turn == Turn::Writes {
                self.own_variables.insert(own.to_vec(), value);
            }
            return Ok(());
        }
        if name.starts_with(b"a:") || name == CHANGES {
            let error = match self.frames.is_empty() && name != CHANGES {
                true => OUTSIDE_FUNCTION,
                false => READ_ONLY,
            };
            return Err(self.blame_quoted(name, error));
        }
        let plain = name.get(2..).filter(|_| name[1] == b':').unwrap_or(name);
        if plain.first().is_some_and(u8::is_ascii_digit) {
            let error = if plain == name {
                UNDEFINED
            } else {
                OUTSIDE_FUNCTION
            };
            return Err(self.blame(name, error));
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
            if !free && self.functions.contains_key(plain) && !self.has_variable(name) {
                return Err(self.blame(name, FUNCTION_THERE));
            }
        }
        if let Some(result) = self.set_of_new(name, &value, turn == Turn::Writes) {
            return result;
        }
        let Some((scope, rest)) = self.place_of_variable(name) else {
            return Err(self.blame(name, OUTSIDE_FUNCTION));
        };
        self.set_among(&scope, name, rest, value, turn)
    }
    /// Give a variable of a scope a value. `name` is all of its name, and `rest` the one there.
    fn set_among(
        &mut self,
        scope: &Rc<Dict>,
        name: &[u8],
        rest: &[u8],
        value: Value,
        turn: Turn,
    ) -> Result<()> {
        let kept = scope.allows(Change::Key(rest)).is_err();
        if kept && scope.items.borrow().contains_key(rest) {
            let alone = self.locked.get(&(Rc::as_ptr(scope), rest.to_vec()));
            let alone = alone.is_some_and(|alone| *alone);
            return Err(self.blame(name, if alone { ONLY_NAME_FIXED } else { FIXED }));
        }
        if turn == Turn::Checks {
            return Ok(());
        }
        if rest.ends_with(b"leader") {
            self.lead(name, value.text().ok());
        }
        scope.takes([&value]);
        // What it was goes away when nobody has the scope any more: it can hold that.
        let mut items = scope.items.borrow_mut();
        let old = match items.get_mut(rest) {
            Some(held) => Some(std::mem::replace(held, value)),
            None => items.insert(rest.to_vec(), value),
        };
        drop(items);
        drop(old);
        Ok(())
    }
    /// Give a variable of a file, a window, or a page a value, for setbufvar() and the like.
    pub(crate) fn set_variable_of(
        &mut self,
        (letter, number): (u8, usize),
        name: &[u8],
        value: Value,
    ) -> Result<()> {
        let whole = [&[letter, b':'], name].concat();
        if whole == CHANGES {
            return Err(self.blame_quoted(&whole, READ_ONLY));
        }
        if name.is_empty() {
            return Err(self.blame(&whole, OUTSIDE_FUNCTION));
        }
        if name[0].is_ascii_digit() {
            return Err(self.blame(name, OUTSIDE_FUNCTION));
        }
        let scope = self.scope_of(letter, number);
        self.set_among(&scope, &whole, name, value, Turn::Writes)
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
        if let Some(var) = self.var_named(name) {
            let plain = name.strip_prefix(b"s:").unwrap_or(name);
            return self.lock_slot(&var.slot, plain, on, depth);
        }
        let there = self.place_of_variable(name);
        if let Some((scope, b"")) = there {
            return Value::Dict(scope).lock(on, depth);
        }
        let there = there.filter(|(scope, rest)| scope.items.borrow().contains_key(*rest));
        let Some((scope, rest)) = there else {
            return Ok(());
        };
        let key = (Rc::as_ptr(&scope), rest.to_vec());
        if let Some(value) = scope.items.borrow().get(rest) {
            value.lock(on, depth)?;
        }
        scope.fix(rest, on);
        match on {
            true => self.locked.insert(key, depth == 0),
            false => self.locked.remove(&key),
        };
        Ok(())
    }
    /// Fail for a locked variable that has its name in brackets, such as g:['name'].
    fn is_free(&mut self, target: &Target, dict: &Dict, name: &[u8]) -> Result<()> {
        let scope = target.steps.len() == 1 && target.name.ends_with(b":");
        match scope && dict.fixes(name) {
            true => Err(self.blame(&target.text, ONLY_NAME_FIXED)),
            false => Ok(()),
        }
    }
    /// The same for a target, which can be an item.
    pub(crate) fn lock_target(&mut self, target: &Target, on: bool, depth: usize) -> Result<()> {
        let Some(last) = target.steps.last() else {
            return self.lock_variable(&target.name, on, depth);
        };
        let holder = self.holder(target)?;
        match (last, &holder) {
            (Step::Item(key), Value::Dict(dict)) => {
                let name = key.text()?;
                let item = dict.items.borrow().get(&name).cloned();
                let Some(item) = item else {
                    return Err(self.no_key(target, target.steps.len() - 1, &name));
                };
                self.is_free(target, dict, &name)?;
                dict.fix(&name, on);
                item.lock(on, depth)
            }
            (step, Value::List(list)) => {
                let length = list.items.borrow().len();
                let (from, to) = match step {
                    Step::Item(key) => {
                        let n = key.index()?;
                        (n, Some(n))
                    }
                    &Step::Items(from, to) => (from, to),
                };
                let Some(start) = reached(from, length) else {
                    return Err(self.blame(from.to_string().as_bytes(), OUTSIDE));
                };
                for at in start..between(from, to.unwrap_or(-1), length).end {
                    list.fix(&list_key(at), on);
                    let item = list.items.borrow().get(at).cloned();
                    item.map_or(Ok(()), |item| item.lock(on, depth))?;
                }
                Ok(())
            }
            _ => Err(self.wrong_holder(&holder, target, target.steps.len() - 1)),
        }
    }
    /// What islocked() says of a text.
    pub(crate) fn is_locked(&mut self, text: &[u8], out: &mut dyn Write) -> Result<i64> {
        let mut s = text;
        if s.first()
            .is_some_and(|b| !is_name(b) && *b != b'{' || b.is_ascii_digit())
        {
            return Err(self.blame(s, WRONG_ARGUMENT));
        }
        if s.is_empty() || matches!(s, [b'a' | b'l', b':']) {
            return Ok(-1);
        }
        let target = self.target(&mut s, out)?;
        if !s.is_empty() {
            self.detail = s.to_vec();
            return Err(MORE_TEXT);
        }
        let Some(last) = target.steps.last() else {
            if let Some(var) = self.var_named(&target.name) {
                return Ok(self.keeps_var(&var).into());
            }
            let Some(value) = self.variable(&target.name) else {
                return Ok(-1);
            };
            if target.name.ends_with(b":") || target.name.starts_with(b"v:") {
                return Ok(0);
            }
            let place = self.place_of_variable(&target.name);
            let named = place.is_some_and(|(scope, rest)| scope.fixes(rest));
            return Ok((named || value.is_locked()).into());
        };
        let holder = self.holder(&target)?;
        Ok(match (last, &holder) {
            (Step::Item(key), Value::Dict(dict)) => {
                let key = key.text()?;
                let item = dict.items.borrow().get(&key).cloned();
                let item =
                    item.ok_or_else(|| self.blame(&super::expression::quoted(&key), NO_KEY))?;
                (dict.fixes(&key) || item.is_locked()).into()
            }
            (Step::Item(key), Value::List(list)) => {
                let item = self.item_of(&holder, key, &target, target.steps.len() - 1)?;
                let at = reached(key.index()?, list.items.borrow().len()).unwrap_or(0);
                (list.fixes_at(at) || item.is_locked()).into()
            }
            (Step::Items(..), _) => return Err("E786: Range not allowed"),
            _ => return Err(self.wrong_holder(&holder, &target, target.steps.len() - 1)),
        })
    }

    /// What holds the last item of a target, for a command that changes it or takes it away.
    pub(crate) fn holder(&mut self, target: &Target) -> Result<Value> {
        let whole = match self.var_named(&target.name) {
            Some(var) => Some(var.value()),
            None => self.variable_or_loaded(&target.name, &mut io::sink())?,
        };
        let mut value = whole.ok_or_else(|| self.blame(&target.name, UNDEFINED))?;
        for (at, step) in target.steps[..target.steps.len() - 1].iter().enumerate() {
            let Step::Item(key) = step else {
                return Err(NOT_A_LIST);
            };
            value = self.item_of(&value, key, target, at)?;
        }
        Ok(value)
    }
    /// The item of a value that the step `at` of a target names.
    fn item_of(&mut self, value: &Value, key: &Value, target: &Target, at: usize) -> Result<Value> {
        match value {
            Value::List(list) if target.dots[at].is_none() => {
                let (n, items) = (key.index()?, list.items.borrow());
                let item = reached(n, items.len()).map(|at| items[at].clone());
                item.ok_or_else(|| self.blame(n.to_string().as_bytes(), OUTSIDE))
            }
            Value::Dict(dict) => {
                let key = key.text()?;
                let item = dict.items.borrow().get(&key).cloned();
                item.ok_or_else(|| self.no_key(target, at, &key))
            }
            _ => Err(self.wrong_holder(value, target, at)),
        }
    }
    /// Measured: a name after a dot is named with all that comes after it.
    fn no_key(&mut self, target: &Target, at: usize, key: &[u8]) -> &'static str {
        let key = target.dots[at].map_or(key, |from| &target.text[from..]);
        self.blame(&[b"\"", key, b"\""].concat(), NO_KEY)
    }
    /// The error of a target that holds nothing: its variable is not there, or the last key.
    pub(crate) fn nothing_there(&mut self, target: &Target) -> Result<Value> {
        Err(match target.steps.last() {
            Some(Step::Item(key)) => {
                let key = key.text()?;
                self.blame(&[b"\"", &key[..], b"\""].concat(), NO_KEY)
            }
            _ => self.blame(&target.name, UNDEFINED),
        })
    }
    /// The error of a value that has no items such as a step of a target names.
    fn wrong_holder(&mut self, value: &Value, target: &Target, at: usize) -> &'static str {
        let (error, sign) = match target.dots[at] {
            Some(_) => ("E1203", "Dot"),
            None => ("E689", "Index"),
        };
        let kind = value.kind_name();
        let start = format!("{error}: {sign} not allowed after a {kind}: ");
        self.blame(&[start.as_bytes(), &target.text].concat(), WHOLE)
    }
    /// The variables that a target is among, if its text can grow where it is.
    pub(crate) fn appendable(&self, target: &Target) -> Option<Rc<Dict>> {
        let name = &target.name[..];
        let special = matches!(name, [b'a' | b'v', b':', ..]) || name.ends_with(b"leader");
        if special || !target.steps.is_empty() {
            return None;
        }
        let (scope, rest) = self.place_of_variable(name)?;
        scope.allows(Change::Key(rest)).ok()?;
        Some(scope)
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
            // One byte cannot be changed so, and neither can the whole.
            (Step::Item(_), Value::Blob(_)) => Ok(Some(holder)),
            (Step::Item(key), _) => {
                let at = target.steps.len() - 1;
                self.item_of(&holder, key, target, at).map(Some)
            }
            (Step::Items(..), Value::Dict(_)) => Err(NO_SLICE),
            (Step::Items(..), _) => Err(self.wrong_holder(&holder, target, target.steps.len() - 1)),
        }
    }
    pub(crate) fn put(&mut self, target: &Target, value: Value, turn: Turn) -> Result<()> {
        let Some(last) = target.steps.last() else {
            return self.set_or_check(&target.name, value, turn);
        };
        let holder = self.holder(target)?;
        let locked = |editor: &mut Self| editor.blame(&target.text, FIXED);
        let checks = turn == Turn::Checks;
        match (last, &holder) {
            (Step::Item(key), Value::Dict(dict)) => {
                let key = key.text()?;
                let there = dict.items.borrow().contains_key(&key);
                let change = if there { Change::Key(&key) } else { Change::Items };
                if dict.allows(change).is_err() {
                    self.is_free(target, dict, &key)?;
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
                if checks {
                    return Ok(());
                }
                dict.takes([&value]);
                let old = dict.items.borrow_mut().insert(key, value);
                drop(old);
            }
            (Step::Item(key), Value::List(list)) if target.dots.last() == Some(&None) => {
                let n = key.index()?;
                let Some(at) = reached(n, list.items.borrow().len()) else {
                    return Err(self.blame(n.to_string().as_bytes(), OUTSIDE));
                };
                list.allows(Change::At(at)).map_err(|_| locked(self))?;
                if checks {
                    return Ok(());
                }
                list.takes([&value]);
                let old = std::mem::replace(&mut list.items.borrow_mut()[at], value);
                drop(old);
            }
            // Measured: a blob in the place of items changes nothing.
            (Step::Items(..), Value::List(list)) if matches!(value, Value::Blob(_)) => {
                list.allows(Change::Items).map_err(|_| locked(self))?;
            }
            (&Step::Items(from, to), Value::List(list)) => {
                let Value::List(new) = &value else {
                    return Err(NOT_A_LIST);
                };
                let mut new = new.items.borrow().clone();
                let length = list.items.borrow().len();
                let Some(start) = reached(from, length) else {
                    return Err(self.blame(from.to_string().as_bytes(), OUTSIDE));
                };
                if let Some(to) = to.filter(|&to| counted(to, length) < start as i64) {
                    return Err(self.blame(to.to_string().as_bytes(), OUTSIDE));
                }
                let wanted = to.map(|to| places(start, to, length));
                // Measured: the items that there are, or have a place, go in all the same.
                let more = wanted.is_some_and(|count| new.len() > count);
                new.truncate(wanted.unwrap_or(usize::MAX));
                // Measured: nothing at all can go into one place, and changes nothing.
                let fewer = wanted.unwrap_or(length - start) > new.len().max(1);
                let end = (start + new.len()).min(length);
                // Each of them stays if one of them is locked. Measured.
                for at in start..end {
                    list.allows(Change::At(at)).map_err(|_| locked(self))?;
                }
                if start + new.len() > length {
                    if let Err(error) = list.allows(Change::Growth) {
                        return Err(self.blame(&target.text, error));
                    }
                }
                if checks {
                    return match () {
                        () if more => Err(MORE_ITEMS),
                        () if fewer => Err(FEWER_ITEMS),
                        () => Ok(()),
                    };
                }
                list.takes(&new);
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
            (step, Value::Blob(bytes)) if target.dots.last() == Some(&None) => {
                let length = bytes.items.borrow().len();
                let fail = |editor: &mut Self, n: i64| {
                    Err(editor.blame(n.to_string().as_bytes(), BLOB_OUTSIDE))
                };
                let locked = |editor: &mut Self| {
                    let text = &target.text[..target.length];
                    Err(editor.blame(text, FIXED))
                };
                match step {
                    Step::Item(key) => {
                        let (n, byte) = (key.index()?, value.number()? as u8);
                        let at = usize::try_from(n).ok().filter(|&at| at <= length);
                        let Some(at) = at else {
                            return fail(self, n);
                        };
                        if bytes.allows(Change::Items).is_err() {
                            return locked(self);
                        }
                        if checks {
                            return Ok(());
                        }
                        let mut bytes = bytes.items.borrow_mut();
                        match bytes.get_mut(at) {
                            Some(old) => *old = byte,
                            None => bytes.push(byte),
                        }
                    }
                    &Step::Items(from, to) => {
                        let Value::Blob(new) = &value else {
                            return match value {
                                Value::List(_) => value.number().map(drop),
                                _ => Err(NOT_A_LIST),
                            };
                        };
                        let start = counted(from, length);
                        let end = counted(to.unwrap_or(-1), length);
                        if start < 0 || start > length as i64 {
                            return fail(self, from);
                        }
                        if end < start || end >= length as i64 {
                            return fail(self, to.unwrap_or(-1));
                        }
                        if bytes.allows(Change::Items).is_err() {
                            return locked(self);
                        }
                        let new = new.items.borrow().clone();
                        let place = start as usize..end as usize + 1;
                        if new.len() != place.len() {
                            return Err(BYTES_WRONG);
                        }
                        if checks {
                            return Ok(());
                        }
                        bytes.items.borrow_mut().splice(place, new);
                    }
                }
            }
            _ => return Err(self.wrong_holder(&holder, target, target.steps.len() - 1)),
        }
        Ok(())
    }
    /// Change some items of a list with a sign as += does, each with one of the value. All of
    /// them are looked at before the first one changes.
    pub(crate) fn change_items(
        &mut self,
        target: &Target,
        (from, to): (i64, Option<i64>),
        value: &Value,
        turn: Turn,
        change: impl FnMut(&mut Self, Value, &Value) -> Result<Made>,
    ) -> Result<()> {
        let holder = self.holder(target)?;
        match &holder {
            Value::List(list) if target.dots.last() == Some(&None) => {
                self.change_places(list, (from, to), value, turn, &target.text, change)
            }
            Value::Dict(_) => Err(NO_SLICE),
            _ => Err(self.wrong_holder(&holder, target, target.steps.len() - 1)),
        }
    }
    /// The same with the list at hand. An error names it as `about`.
    pub(crate) fn change_places(
        &mut self,
        list: &Rc<List>,
        (from, to): (i64, Option<i64>),
        value: &Value,
        turn: Turn,
        about: &[u8],
        mut change: impl FnMut(&mut Self, Value, &Value) -> Result<Made>,
    ) -> Result<()> {
        let Value::List(new) = value else {
            return Err(NOT_A_LIST);
        };
        let new = new.items.borrow().clone();
        let length = list.items.borrow().len();
        let Some(start) = reached(from, length) else {
            return Err(self.blame(from.to_string().as_bytes(), OUTSIDE));
        };
        if let Some(to) = to.filter(|&to| counted(to, length) < start as i64) {
            return Err(self.blame(to.to_string().as_bytes(), OUTSIDE));
        }
        let wanted = to.map(|to| places(start, to, length));
        let mut all = Vec::new();
        for (at, with) in (start..).zip(&new).take(wanted.unwrap_or(usize::MAX)) {
            // Measured: one after the last starts as 0.
            let old = list.items.borrow().get(at).cloned();
            let place = old.as_ref().map_or(Change::Growth, |_| Change::At(at));
            if let Err(error) = list.allows(place) {
                return Err(self.blame(about, error));
            }
            all.push(change(self, old.unwrap_or(Value::Number(0)), with)?);
        }
        if turn == Turn::Writes {
            for (at, made) in (start..).zip(all) {
                let made = match made {
                    Made::Grows(old, new) => old.grow(&new)?,
                    Made::New(value) => value,
                };
                list.takes([&made]);
                let mut items = list.items.borrow_mut();
                let old = match items.get_mut(at) {
                    Some(place) => std::mem::replace(place, made),
                    None => {
                        items.push(made);
                        continue;
                    }
                };
                drop(items);
                drop(old);
            }
        }
        if wanted.is_some_and(|count| new.len() > count) {
            return Err(MORE_ITEMS);
        }
        match wanted.unwrap_or(length - start) > new.len().max(1) {
            true => Err(FEWER_ITEMS),
            false => Ok(()),
        }
    }
    /// :unlet with a name or an item. Fails if it is not there, and with `force` only if it is
    /// locked.
    pub(crate) fn take_away(&mut self, target: &Target, force: bool) -> Result<()> {
        let Some(last) = target.steps.last() else {
            let name = &target.name;
            if name.starts_with(b"v:") || name.starts_with(b"a:") || name == CHANGES {
                if self.has_variable(name) {
                    let text = [NO_REMOVAL.as_bytes(), b" ", name].concat();
                    return Err(self.blame(&text, WHOLE));
                }
            }
            if let Some((scope, rest)) = self.place_of_variable(name) {
                let there = scope.items.borrow().contains_key(rest);
                if there && scope.allows(Change::Items).is_err() {
                    return Err(self.blame(name, FIXED));
                }
            }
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
                let key = key.text()?;
                if !dict.items.borrow().contains_key(&key) {
                    return Err(self.no_key(target, target.steps.len() - 1, &key));
                }
                self.is_free(target, dict, &key)?;
                dict.allows(Change::Items)
                    .map_err(|error| self.blame(&target.text, error))?;
                dict.loosen(&key);
                let old = dict.items.borrow_mut().remove(&key);
                drop(old);
            }
            (step, Value::List(list)) if target.dots.last() == Some(&None) => {
                let length = list.items.borrow().len();
                let (from, to) = match step {
                    Step::Item(key) => {
                        let n = key.index()?;
                        (n, Some(n))
                    }
                    &Step::Items(from, to) => (from, to),
                };
                let Some(start) = reached(from, length) else {
                    return Err(self.blame(from.to_string().as_bytes(), OUTSIDE));
                };
                let end = between(from, to.unwrap_or(-1), length).end;
                if let Some(to) = to.filter(|_| end <= start) {
                    return Err(self.blame(to.to_string().as_bytes(), OUTSIDE));
                }
                list.allows(Change::Items)
                    .map_err(|error| self.blame(&target.text, error))?;
                list.moved(start, end - start, 0);
                let old: Vec<_> = list.items.borrow_mut().drain(start..end).collect();
                drop(old);
            }
            (_, Value::Blob(_)) if target.dots.last() == Some(&None) => {
                let text = &target.text[..target.length];
                return Err(self.blame(&[b"\"", text, b"\""].concat(), super::script::NO_VARIABLE));
            }
            _ => return Err(self.wrong_holder(&holder, target, target.steps.len() - 1)),
        }
        Ok(())
    }

    /// Read a file of the user's own that has functions, once.
    fn read_autoload(&mut self, place: &str, out: &mut dyn Write) -> Result<()> {
        for file in self.files_for(place, false) {
            use std::os::unix::ffi::OsStrExt;
            let name = file.as_os_str().as_bytes();
            if self.is_read(name) {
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
        let lines = self.called_for.unwrap_or((row, row));
        self.run_stored(function.boxed, |editor| {
            editor.run_over(function, given, own, lines, out)
        })
    }
    fn run_over(
        &mut self,
        function: &Rc<Function>,
        given: Vec<Value>,
        own: Option<Rc<Dict>>,
        lines: (usize, usize),
        out: &mut dyn Write,
    ) -> Result<Value> {
        if let Body::Nine(closure) = &function.body {
            return self.run_closure(closure, given, out);
        }
        super::value::walk_step()?;
        if self.speaks_new() {
            let before = self.speak(None);
            let result = self.run_over(function, given, own, lines, out);
            self.speak(before);
            return result;
        }
        if given.len() > MOST {
            return Err(self.blame(&function.name, "E740: Too many arguments for function"));
        }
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
        if self.frames.len() >= self.num("maxfuncdepth").min(DEEPEST) {
            return Err(DEEP);
        }
        if function.dict && own.is_none() {
            return Err(self.blame(&function.name, NO_DICT));
        }
        let locals = no_variables();
        if let Some(own) = own.filter(|_| matches!(function.body, Body::Lines(_))) {
            locals
                .items
                .borrow_mut()
                .insert(b"self".to_vec(), Value::Dict(own));
        }
        let bare = matches!(function.body, Body::Expression(_));
        let mut given = given.into_iter();
        // The named ones come first, so that the others can have their numbers at once.
        let named: Vec<_> = given.by_ref().take(function.params.len()).collect();
        let frame = Rc::new(Frame {
            locals: locals.clone(),
            args: OnceCell::new(),
            rest: RefCell::new(given.collect()),
            lines,
            outer: function.outer.clone(),
            deferred: RefCell::default(),
        });
        // Those of a function without a name are with its other variables. Measured.
        let args = match bare {
            true => locals.clone(),
            false => frame.args().clone(),
        };
        let called_for = self.called_for.take();
        self.frames.push(frame.clone());
        let script = std::mem::replace(&mut self.script, function.script);
        let mut given = named.into_iter();
        let mut result = Ok(Number(0));
        for param in &function.params {
            let usual = param.usual.as_deref();
            let value = match (given.next(), usual) {
                (Some(Value::Special(Special::None)), Some(usual)) | (None, Some(usual)) => {
                    match self.whole_value(usual, out) {
                        Ok(value) => {
                            args.takes([&value]);
                            value
                        }
                        Err(error) => {
                            result = Err(error);
                            break;
                        }
                    }
                }
                (value, _) => value.unwrap_or(Number(0)),
            };
            args.items.borrow_mut().insert(param.name.clone(), value);
        }
        if result.is_ok() {
            result = match &function.body {
                Body::Expression(body) => self.whole_value(body, out),
                Body::Lines(body) => self.run_body(function, body, out),
                Body::Nine(_) => Ok(Number(0)),
            };
        }
        if !frame.deferred.borrow().is_empty() {
            self.run_deferred(&frame, out);
        }
        self.script = script;
        self.frames.pop();
        self.called_for = called_for;
        if !self.locked.is_empty() {
            self.locked
                .retain(|(scope, _), _| *scope != Rc::as_ptr(&locals));
        }
        result
    }
    /// Call what :defer kept, the last one first. Measured: an exception of one of them ends
    /// that one alone, and nobody hears of it.
    fn run_deferred(&mut self, frame: &Frame, out: &mut dyn Write) {
        let (thrown, detail) = (self.thrown.take(), std::mem::take(&mut self.detail));
        let (gave_up, ended) = (self.gave_up, self.ended);
        loop {
            let last = frame.deferred.borrow_mut().pop();
            let Some(kept) = last else { break };
            let result = self.run_stored(kept.boxed, |editor| {
                editor.call_value(&kept.function, kept.given, out)
            });
            if let Err(error) = result {
                if error != THROWN {
                    let _ = self.report(error, out);
                }
            }
        }
        (self.thrown, self.detail) = (thrown, detail);
        (self.gave_up, self.ended) = (gave_up, ended);
    }
    /// :defer: Vim's reference manual, userfunc.txt. The arguments have their values now.
    pub(crate) fn keep_call<'a>(
        &mut self,
        args: &'a [u8],
        out: &mut dyn Write,
    ) -> Result<&'a [u8]> {
        let mut s = after_blanks(args);
        if s.is_empty() {
            return Err(self.blame(b"defer", ARGUMENT_REQUIRED));
        }
        let Some(frame) = self.frames.last().cloned() else {
            return Err(NOT_DEFERRED);
        };
        let whole = s;
        if s.starts_with(b"{") {
            return Err(self.blame(whole, WRONG_ARGUMENT));
        }
        let own = own_script(s);
        let target = match own {
            true => Target::plain(name(&mut s)),
            false => self.target(&mut s, out)?,
        };
        s = after_blanks(s);
        if !s.starts_with(b"(") {
            return Err(self.blame(whole, NO_PARENTHESES));
        }
        let (given, rest) = self.arguments_of(s, whole, out)?;
        let held = if own { None } else { self.held(&target)? };
        let function = match held {
            Some(Value::Function(callee)) if callee.own.is_some() => return Err(BOUND_DEFERRED),
            Some(Value::Function(callee)) if !target.steps.is_empty() => {
                // It is called with the dictionary that it was found in, as it would be now.
                match self.holder(&target)? {
                    Value::Dict(own) if self.is_of_dict(&callee) => {
                        Value::Function(Rc::new(callee.found_in(own, self.sandboxes > 0)))
                    }
                    _ => Value::Function(callee),
                }
            }
            Some(value @ Value::Function(_)) => value,
            Some(_) if !target.steps.is_empty() => return Err("E718: Funcref required"),
            _ => self
                .callee(&[Text(target.name.clone())], false, out)
                .map_err(|_| {
                    let name = self.function_name(&target.name);
                    self.blame(&name, UNKNOWN)
                })?,
        };
        if let Value::Function(callee) = &function {
            let known = match &callee.function {
                Some(function) => Some(function.clone()),
                None => self.find_function(&callee.name, out)?,
            };
            if let Some(known) = known {
                let count = given.len() + callee.given.len();
                let least = known.params.iter().filter(|param| param.usual.is_none());
                if count < least.count() {
                    return Err(self.blame(&known.name, FEW));
                }
                if count > known.params.len() && !known.more {
                    return Err(self.blame(&known.name, MANY));
                }
            }
        }
        let boxed = self.sandboxes > 0;
        frame.deferred.borrow_mut().push(Deferred {
            function,
            given,
            boxed,
        });
        Ok(rest)
    }
    /// Fail where nothing can be kept for the end of a function.
    pub(crate) fn can_defer(&self) -> Result<()> {
        self.frames.last().map(|_| ()).ok_or(NOT_DEFERRED)
    }
    /// Keep a call of a function of the editor for the end of the one that runs.
    pub(crate) fn keep_own_call(&mut self, name: &[u8], given: Vec<Value>) -> Result<()> {
        let frame = self.frames.last().ok_or(NOT_DEFERRED)?;
        let callee = Callee {
            name: name.to_vec(),
            function: None,
            given: Vec::new(),
            own: None,
            loose: false,
            boxed: self.sandboxes > 0,
        };
        let call = Deferred {
            boxed: callee.boxed,
            function: Value::Function(Rc::new(callee)),
            given,
        };
        frame.deferred.borrow_mut().push(call);
        Ok(())
    }
    fn run_body(
        &mut self,
        function: &Function,
        lines: &Rc<Lines>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        self.sources.push(Source {
            function: true,
            from: (function.script, function.row),
            ..Source::other(&function.name)
        });
        let branches = std::mem::take(&mut self.branches);
        let (trying, ended) = (self.trying, std::mem::take(&mut self.ended));
        let returned = self.returned.take();
        // Vim's reference manual, function-search-undo.
        let (pattern, given) = (self.last_pattern.clone(), self.pattern_given.take());
        let change = self.typist.as_mut().map(|typist| typist.lend_change());
        let mut nobody = io::empty();
        let input = &mut Input::typed(&mut nobody);
        let result = self.run_all(lines, (0, None), None, function.abort, input, out);
        self.last_pattern = self.pattern_given.clone().unwrap_or(pattern);
        if let Some((typist, change)) = self.typist.as_mut().zip(change) {
            typist.take_change(change);
        }
        self.pattern_given = self.pattern_given.take().or(given);
        let value = std::mem::replace(&mut self.returned, returned);
        let open = !self.ended && self.branches.last().is_some();
        let result = match (result, self.branches.last()) {
            (Ok(End::Done), Some(branch)) if open => {
                let error = branch.missing();
                match self.trying {
                    0 => self.wrong_line(error, out).map(|()| End::Done),
                    _ => Err(self.caught_error(error, b"endfunction")),
                }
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
        self.can_be_called(args)?;
        let Some((low, high)) = range else {
            return self.evaluate_call(args, out).map(|(_, rest)| rest);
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
            let result = self.evaluate_call(args, out);
            self.called_for = None;
            // The cursor is still there if the function has not moved it.
            self.typed |= self.buffer.current() == row;
            rest = result?.1;
        }
        Ok(rest)
    }

    fn change_tick(&self) -> i64 {
        // Measured: a text that nothing changed has 2 there.
        self.buffer.ticks() as i64 + 2
    }
    /// The same for another file, if its text is here.
    pub(crate) fn change_tick_of(&mut self, number: usize) -> Option<i64> {
        match number == self.number {
            true => Some(self.change_tick()),
            false => self.within(number, |editor| editor.change_tick()),
        }
    }
    /// Fail if no function that :call takes starts a text.
    fn can_be_called(&mut self, args: &[u8]) -> Result<()> {
        let mut s = args;
        if s.starts_with(b"{") {
            // A lambda, or a name with braces in it.
            let called = |part: &[u8]| part == b"->" || part[0] == b'(';
            return match s.windows(2).any(called) {
                true => Ok(()),
                false => Err(self.blame(args, WRONG_ARGUMENT)),
            };
        }
        let starts = |b: &u8| b.is_ascii_alphabetic() || matches!(b, b'_' | b'[');
        if !s.first().is_some_and(starts) && !own_script(s) {
            return Err(NO_NAME);
        }
        let called = name(&mut s);
        if called.starts_with(b"v:") && !s.starts_with(b"[") && !s.starts_with(b".") {
            return Err(self.blame(args, COLON));
        }
        match after_blanks(s) {
            [b'(', ..] => Ok(()),
            _ if matches!(s, [b'[' | b'{' | b'.', ..]) => Ok(()),
            _ => Err(self.blame(args, NO_PARENTHESES)),
        }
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
        let start = s;
        let named = |b: &u8| b.is_ascii_alphabetic() || matches!(b, b'_' | b'{');
        let target = match own_script(s) {
            true => Target::plain(name(&mut s)),
            false if !s.first().is_some_and(named) => return Err(NO_NAME),
            false => self.target(&mut s, out)?,
        };
        if target.name.get(1) == Some(&b':')
            && target.steps.is_empty()
            && !b"sg".contains(&target.name[0])
        {
            return Err(self.blame(start, COLON));
        }
        let s = s.trim_ascii_start();
        let Some(mut s) = s.strip_prefix(b"(") else {
            return Err(self.blame(start, NO_PARENTHESIS));
        };
        let whole = s;
        let mut function = Function::named(&target.name);
        function.row = self.sources.last().map_or(0, |source| source.row);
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
                    .ok_or_else(|| self.blame(whole, WRONG_ARGUMENT))?;
                break;
            }
            let count = s.iter().take_while(|b| is_name(b)).count();
            let bad = count == 0 || s[0].is_ascii_digit();
            if bad || matches!(&s[..count], b"firstline" | b"lastline") {
                return Err(self.blame(s, BAD_ARGUMENT));
            }
            let (param, tail) = s.split_at(count);
            if function.params.iter().any(|other| other.name == param) {
                return Err(self.blame(param, SAME_NAME));
            }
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
            s = match s {
                [b',', tail @ ..] => tail,
                [b')', ..] => s,
                _ => return Err(self.blame(whole, WRONG_ARGUMENT)),
            };
        }
        loop {
            s = s.trim_ascii_start();
            let word;
            (word, s) = s.split_at(s.iter().take_while(|b| b.is_ascii_alphabetic()).count());
            match word {
                b"abort" => function.abort = true,
                b"range" => function.range = true,
                b"dict" => function.dict = true,
                b"closure" if self.frames.is_empty() => {
                    return Err(self.blame(&target.name, TOP_CLOSURE));
                }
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
        function.boxed = self.sandboxes > 0;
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
                boxed: function.boxed,
                function: Some(Rc::new(function)),
                given: Vec::new(),
                own: None,
                loose: false,
            };
            self.put(&target, Value::Function(Rc::new(callee)), Turn::Writes)?;
            return Ok(rest);
        }
        let whole = self.function_name(&target.name);
        let plain = whole.first().is_some_and(u8::is_ascii_uppercase) || own_script(&whole);
        if !plain && !whole.contains(&b'#') {
            return Err(self.blame(start, CAPITAL));
        }
        if let Some(at) = whole.iter().rposition(|&b| b == b'#') {
            let file = String::from_utf8_lossy(&whole[..at]).replace('#', "/");
            let file = format!("/{file}.vim");
            let named = self.sources.iter().rfind(|source| !source.function);
            let named = named.and_then(|source| source.file.as_ref());
            if named.is_some_and(|name| !name.ends_with(file.as_bytes())) {
                return Err(self.blame(&whole, OTHER_FILE));
            }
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
            let def = super::vim9::def_of(&function);
            let numbered = def.map(|def| {
                let lines = def.text().iter().zip(1..);
                lines.map(|((_, line), row)| (row, line.clone())).collect()
            });
            let lines: Vec<(usize, Vec<u8>)> = match (numbered, &function.body) {
                (Some(lines), _) => lines,
                (None, Body::Lines(lines)) => lines.to_vec(),
                _ => Vec::new(),
            };
            for (row, line) in &lines {
                text.extend(format!("{row:<3}").bytes());
                let line = if line.is_empty() { &b" "[..] } else { line };
                text.extend([line, b"\n"].concat());
            }
            text.extend(match def {
                Some(_) => &b"   enddef\n"[..],
                None => b"   endfunction\n",
            });
        }
        match text.strip_suffix(b"\n") {
            Some(text) => self.echo(text, false, out),
            None => Ok(()),
        }
    }
    /// Whether a function is one of those that run.
    fn runs(&self, name: &[u8]) -> bool {
        let mut sources = self.sources.iter();
        sources.any(|source| source.function && *source.name == *name)
    }
    pub(crate) fn delete_function(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        let force = args.starts_with(b"!");
        let mut s = args[usize::from(force)..].trim_ascii();
        if s.is_empty() {
            return Err(self.blame(b"delfunc", ARGUMENT_REQUIRED));
        }
        if !own_script(s) {
            if !s[0].is_ascii_alphabetic() && !matches!(s[0], b'_' | b'{') {
                return Err(NO_NAME);
            }
            let target = self.target(&mut s, out)?;
            if !target.steps.is_empty() {
                return self.take_away(&target, force);
            }
            s = &args[usize::from(force)..];
        }
        let name = s.trim_ascii();
        let whole = self.function_name(name);
        let plain = whole.first().is_some_and(u8::is_ascii_lowercase);
        if plain && !whole.contains(&b'#') {
            return Err(self.blame(name, CAPITAL));
        }
        if self.runs(&whole) {
            return Err(self.blame(&whole, STAYS));
        }
        let there = self.functions.get(&whole);
        if there.is_some_and(|there| matches!(there.body, Body::Nine(_)))
            && whole.starts_with(b"<SNR>")
        {
            let name = String::from_utf8_lossy(name);
            self.detail =
                format!("E1084: Cannot delete Vim9 script function {name}").into_bytes();
            return Err(WHOLE);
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
                if text.is_empty() {
                    return Err(NO_NAME);
                }
                let whole = self.function_name(&text);
                let lower = whole.first().is_some_and(u8::is_ascii_lowercase);
                let plain = lower && !whole.contains(&b'#');
                let known = self.known_function(&whole, out)?;
                let known = known.filter(|_| !self.hides_function(&text));
                let there = match plain && !bound {
                    true => super::known::is_known(&whole),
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
                    loose: false,
                    // eval() and the like run what they get, and nobody made them outside.
                    boxed: plain && self.sandboxes > 0,
                }
            }
        };
        // What the sandbox only names is what it was, and what it gives arguments to is its own.
        callee.boxed |= given.len() > 1 && self.sandboxes > 0;
        if !matches!(given.get(2), None | Some(Value::Dict(_))) {
            return Err("E1206: Dictionary required for argument 3");
        }
        for value in &given[1..] {
            match value {
                Value::List(list) => callee.given.extend(list.items.borrow().iter().cloned()),
                Value::Dict(own) => (callee.own, callee.loose) = (Some(own.clone()), false),
                _ => return Err("E923: Second argument of function() must be a list or a dict"),
            }
        }
        Ok(Value::Function(Rc::new(callee)))
    }
    /// How many cells of the last row a message can take before the editor asks for a key. Measured:
    /// showcmd and a ruler that has no status line to be in need some.
    fn echo_space(&self) -> i64 {
        let below = match self.num("laststatus") {
            0 => true,
            1 => self.windows_here.len() < 2,
            _ => false,
        };
        let ruler = below && self.flag("ruler");
        let width = asked_width(self.value("rulerformat")).unwrap_or(17);
        let keys = self.flag("showcmd") && matches!(self.value("showcmdloc"), b"" | b"last");
        let used = match (ruler, keys) {
            (true, true) => width + 11,
            (true, false) => width + 1,
            (false, true) => 11,
            (false, false) => 0,
        };
        self.screen_columns() as i64 - 1 - used as i64
    }
    /// Whether v: has a name, also while that has no value.
    pub(crate) fn is_own_variable(&self, name: &[u8]) -> bool {
        self.own_variable(name).is_some() || own_names().any(|own| own.as_bytes() == name)
    }
    /// The value of v: with a name, if there is one.
    fn own_variable(&self, name: &[u8]) -> Option<Value> {
        use super::script;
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
            b"warningmsg" | b"statusmsg" => Text(Vec::new()),
            b"stacktrace" => Vec::new().into(),
            b"shell_error" => Number(0),
            b"searchforward" => Number(1),
            b"oldfiles" => Vec::new().into(),
            b"errors" => self.errors.get_or_init(|| Vec::new().into()).clone(),
            b"insertmode" => Text(self.insert_kind.into()),
            b"register" => Text(vec![self.given.1.unwrap_or(b'"')]),
            b"hlsearch" => self.flag("hlsearch").into(),
            b"vim_did_enter" => (!self.starting && !self.opening).into(),
            b"servername" => Text(Vec::new()),
            b"lang" | b"ctype" | b"lc_time" | b"collate" => {
                let name = ["LC_ALL", "LC_CTYPE", "LANG"]
                    .iter()
                    .find_map(std::env::var_os);
                Text(name.map_or(b"C".to_vec(), |name| name.into_encoded_bytes()))
            }
            b"foldstart" | b"foldend" | b"foldlevel" | b"lnum" => Number(0),
            b"folddashes" => Text(Vec::new()),
            b"scrollstart" | b"termresponse" => Text(Vec::new()),
            b"prevcount" => Number(self.count_before as i64),
            b"profiling" | b"windowid" | b"dying" | b"testing" => Number(0),
            b"exiting" => Value::Special(Special::Null),
            b"colornames" => Value::Dict(Shared::new(Default::default())),
            b"argv" => {
                use std::os::unix::ffi::OsStringExt;
                let all = std::env::args_os().map(|own| Text(own.into_vec()));
                all.collect::<Vec<_>>().into()
            }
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
            b"t_blob" => Number(10),
            b"t_job" => Number(8),
            b"t_channel" => Number(9),
            b"t_class" => Number(12),
            b"t_object" => Number(13),
            b"t_typealias" => Number(14),
            b"t_enum" => Number(15),
            b"t_enumvalue" => Number(16),
            b"sizeofint" => Number(4),
            b"sizeoflong" | b"sizeofpointer" => Number(8),
            b"python3_version" => Number(0),
            b"echospace" => Number(self.echo_space()),
            b"fname" | b"fname_in" | b"fname_out" | b"fname_new" | b"fname_diff" => {
                Text(Vec::new())
            }
            b"charconvert_from" | b"charconvert_to" | b"beval_text" => Text(Vec::new()),
            b"swapname" | b"swapchoice" | b"swapcommand" => Text(Vec::new()),
            b"termstyleresp" | b"termblinkresp" | b"termrbgresp" => Text(Vec::new()),
            b"termrfgresp" | b"termu7resp" => Text(Vec::new()),
            b"mouse_win" | b"mouse_winid" | b"mouse_lnum" | b"mouse_col" => Number(0),
            b"beval_bufnr" | b"beval_winnr" | b"beval_winid" => Number(0),
            b"beval_lnum" | b"beval_col" => Number(0),
            _ if Self::no_event(name).is_some() => return Self::no_event(name),
            b"" => {
                let mut all = self.own_variables.clone();
                for name in own_names() {
                    let name = name.as_bytes();
                    if let Some(value) = self.own_variable(name) {
                        all.insert(name.to_vec(), value);
                    }
                }
                Value::Dict(Shared::new(all))
            }
            _ => return None,
        })
    }
    /// Turn an error of a command into an exception, if commands try something now.
    pub(crate) fn caught_error(&mut self, error: &'static str, command: &[u8]) -> &'static str {
        let muted = self.muted.is_some_and(|tries| self.trying <= tries);
        if let (THROWN, Some(thrown), false) = (error, &mut self.thrown, command.is_empty()) {
            // An error in a function of Vim9 has the name of the command that led there.
            if std::mem::take(&mut thrown.open) {
                let name = [b"(", command, b")"].concat();
                thrown.text.splice(3..3, name);
            }
        }
        let ends = match error {
            THROWN | super::REFUSED | super::vim9::ALREADY => true,
            // A script gets the first Ctrl-C. The next one ends it, whatever it catches.
            INTERRUPTED if self.trying > 0 && !muted && !self.interrupted => {
                self.interrupted = interrupt::take();
                if !self.interrupted {
                    return error;
                }
                self.thrown = Some(Thrown {
                    text: b"Vim:Interrupt".to_vec(),
                    place: self.throw_place(),
                    chain: self.chain(),
                    error: Some(error),
                    open: false,
                });
                return THROWN;
            }
            INTERRUPTED | super::memory::FULL => true,
            _ => false,
        };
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
            _ if matches!(error, TOO_NESTED | super::UNKNOWN) => b"Vim:".to_vec(),
            command => [b"Vim(", command, b"):"].concat(),
        };
        self.thrown = Some(Thrown {
            text: [&name[..], &about].concat(),
            place: self.throw_place(),
            chain: self.chain(),
            error: Some(error),
            open: false,
        });
        THROWN
    }
}

/// How wide rulerformat makes the ruler: the number of %10( at its start.
fn asked_width(format: &[u8]) -> Option<usize> {
    let rest = format.strip_prefix(b"%")?;
    let rest = rest.strip_prefix(b"-").unwrap_or(rest);
    let end = rest.iter().position(|b| !b.is_ascii_digit())?;
    let width = std::str::from_utf8(&rest[..end]).ok()?.parse().ok()?;
    Some(width).filter(|_| rest[end] == b'(')
}

/// The variables with v: that a script can change.
const SETTABLE: &[&[u8]] = &[
    b"errmsg",
    b"warningmsg",
    b"statusmsg",
    b"this_session",
    b"char",
    b"swapchoice",
    b"swapcommand",
    b"fcs_choice",
    b"searchforward",
    b"hlsearch",
    b"mouse_win",
    b"mouse_winid",
    b"mouse_lnum",
    b"mouse_col",
    b"oldfiles",
    b"errors",
    b"lnum",
    b"foldstart",
    b"foldend",
    b"foldlevel",
    b"folddashes",
    b"scrollstart",
    b"testing",
    b"completed_item",
];
pub(crate) fn own_names() -> impl Iterator<Item = &'static str> {
    let events = super::coming::GIVEN.iter().map(|own| own.0);
    OWN_NAMES.iter().copied().chain(events)
}
/// The variables with v: that have a value though nothing gave them one.
const OWN_NAMES: &[&str] = &[
    "insertmode",
    "version",
    "versionlong",
    "true",
    "false",
    "null",
    "none",
    "progname",
    "progpath",
    "exception",
    "throwpoint",
    "count",
    "count1",
    "operator",
    "errmsg",
    "this_session",
    "shell_error",
    "register",
    "hlsearch",
    "vim_did_enter",
    "servername",
    "lang",
    "ctype",
    "lc_time",
    "collate",
    "foldstart",
    "foldend",
    "foldlevel",
    "lnum",
    "folddashes",
    "fname_in",
    "beval_text",
    "charconvert_from",
    "charconvert_to",
    "fname",
    "swapchoice",
    "swapcommand",
    "swapname",
    "termblinkresp",
    "termrbgresp",
    "termrfgresp",
    "termstyleresp",
    "warningmsg",
    "statusmsg",
    "beval_bufnr",
    "beval_col",
    "beval_lnum",
    "beval_winid",
    "beval_winnr",
    "mouse_col",
    "mouse_lnum",
    "mouse_win",
    "mouse_winid",
    "echospace",
    "sizeofint",
    "sizeoflong",
    "sizeofpointer",
    "stacktrace",
    "t_channel",
    "t_job",
    "fname_new",
    "fname_diff",
    "fname_out",
    "scrollstart",
    "termresponse",
    "prevcount",
    "profiling",
    "windowid",
    "dying",
    "testing",
    "exiting",
    "colornames",
    "argv",
    "numbermax",
    "numbermin",
    "numbersize",
    "maxcol",
    "t_number",
    "t_string",
    "t_func",
    "t_list",
    "t_dict",
    "t_float",
    "t_bool",
    "t_none",
    "t_blob",
    "t_class",
    "t_object",
    "t_typealias",
    "t_enum",
    "t_enumvalue",
    "python3_version",
    "termu7resp",
    "searchforward",
    "oldfiles",
    "errors",
];

/// The name of a line's command, and what comes after it.
pub(crate) fn word_of(line: &[u8]) -> (&[u8], &[u8]) {
    let blank = |b: &&u8| matches!(b, b' ' | b'\t' | b':');
    let line = &line[line.iter().take_while(blank).count()..];
    line.split_at(line.iter().take_while(|b| b.is_ascii_alphabetic()).count())
}
