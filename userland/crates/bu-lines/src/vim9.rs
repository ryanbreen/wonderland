//! Vim9 script: Vim's reference manual, vim9.txt and vim9class.txt.
//!
//! A function of :def is read once and made into something that runs (`compile`, `commands`,
//! `expressions`, and `members`), with the types of all that it names known (`types`). The
//! machine in `run` runs that. The commands of a script outside of functions are read one by one
//! as they run, with the same code, and there only the values say what their types are
//! (`script`).
mod alone;
mod builtins;
mod classes;
mod code;
mod commands;
mod compile;
mod declare;
mod expressions;
mod late;
mod listing;
mod members;
mod older;
mod run;
mod scopes;
mod script;
mod table;
#[cfg(test)]
mod tests;
mod text;
mod types;

use crate::{
    functions::{Body, Frame, Function},
    interrupt::INTERRUPTED,
    script::THROWN,
    value::{Callee, Value},
    Editor, REFUSED,
};
pub(crate) use alone::is_alone;
pub(crate) use classes::{Class, Object};
use code::{Def, State};
pub(crate) use code::{Closure, Slot};
use scopes::{Entry, Scope};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    io::Write,
    rc::Rc,
};
use types::Signature;
pub(crate) use types::{Alias, Type};

/// The error was said where it happened, and what led there only ends.
pub const ALREADY: &str = "The error was said";

/// What the editor knows of this language.
#[derive(Default)]
pub(crate) struct Nine {
    /// The names that the commands see that run now, if they are of this language.
    pub active: Option<Rc<Scope>>,
    /// The names of each script by its number.
    scripts: HashMap<usize, Rc<Scope>>,
    /// The variables that files of autoload export, by their whole names.
    exports: HashMap<Vec<u8>, Rc<scopes::Var>>,
    /// The variables of scripts that :lockvar keeps as they are, by their places.
    locked: HashMap<*const RefCell<Value>, Locked>,
    /// The type of the items that map() makes for what is called now.
    pub maps: Option<Rc<Type>>,
    /// Whether the next command is one of the editor, and is not looked at again.
    pub pass: bool,
    /// A function that waits while a modifier in front of one of its commands does its part.
    parked: Option<run::Parked>,
    /// The room of functions that ended, for the next ones.
    spare: Vec<run::Held>,
    /// The names that it has meanwhile: none.
    nowhere: Rc<Scope>,
    /// Where the room for calls starts.
    floor: Floor,
    /// How deep functions call each other, and how deep they did without a look at the option.
    depth: usize,
    deepest: usize,
    /// Whether a function of this language ended with an error, which ends others of it too.
    broken: std::cell::Cell<bool>,
    /// The variables of a function for all who ask the older way: none.
    frame: Option<Rc<Frame>>,
    /// Whether the error that is said now came while a function was made.
    pub compiling: bool,
    /// Whether a class says what the text of its objects is.
    pub texts: bool,
    /// The scripts of this language that the sandbox refused, which count as not read, and how
    /// often it did that.
    refused: HashSet<usize>,
    refusals: usize,
    /// Where :redir went before a function had it go to a variable of its own.
    pub redirected: Option<crate::redirect::Redirect>,
}

/// A variable that :lockvar keeps as it is.
#[derive(Debug)]
struct Locked {
    slot: Slot,
    name: Vec<u8>,
    /// Whether that is only the variable, and not its value: with a depth of 0.
    alone: bool,
}

/// How many bytes the calls of functions can take of the stack. A program has 8 MB, and the
/// last function needs room for its longest expression and for what the editor does for it.
const ROOM: usize = 5 << 20;
/// The place on the stack where the editor starts.
struct Floor(usize);
impl Default for Floor {
    fn default() -> Self {
        Self(here())
    }
}
impl Floor {
    /// Whether the calls of functions took all their room.
    #[inline(always)]
    fn is_far(&self) -> bool {
        // One that another thread made has its own room, and says nothing.
        (ROOM..ROOM * 4).contains(&self.0.abs_diff(here()))
    }
}
#[inline(always)]
fn here() -> usize {
    let one = 0_u8;
    std::ptr::from_ref(std::hint::black_box(&one)).addr()
}

thread_local! {
    /// The texts that objects in a value have for themselves, while that is written.
    static TEXTS: RefCell<HashMap<*const Object, Vec<u8>>> = RefCell::default();
}

/// The function that a null has where a function is wanted.
pub(crate) fn no_function() -> Rc<Callee> {
    Rc::new(Callee {
        boxed: false,
        name: Vec::new(),
        function: None,
        given: Vec::new(),
        own: None,
        loose: false,
    })
}
/// The function of this language that one of the editor's stands for.
pub(crate) fn def_of(function: &Function) -> Option<&Rc<Def>> {
    match &function.body {
        Body::Nine(closure) => Some(&closure.def),
        _ => None,
    }
}
/// A function as the editor keeps it. All that can run later is made here, and has the mark of
/// the sandbox if what it is made of has it, or if it is `new` in there: a function that starts
/// to exist, or one that gets its object or the variables around it. One from outside that the
/// sandbox only names is the same as before. `call_def` puts the mark back in force before the
/// function takes its first step, whoever calls it.
fn function_of(
    editor: &Editor,
    def: &Rc<Def>,
    outer: Rc<[Slot]>,
    this: Option<Value>,
    new: bool,
) -> Rc<Function> {
    let boxed = def.boxed || new && editor.is_boxed();
    Rc::new(Function {
        script: def.scope.script,
        more: true,
        boxed,
        body: Body::Nine(Rc::new(Closure {
            def: def.clone(),
            outer,
            this,
            boxed,
        })),
        ..Function::named(&def.name)
    })
}
/// The value that names a function of a script.
fn named_def(editor: &Editor, def: &Rc<Def>) -> Value {
    callee_of(def, function_of(editor, def, Rc::default(), None, false))
}
/// The value of a function that starts to exist now, with the variables around it or its object.
fn new_def(editor: &Editor, def: &Rc<Def>, outer: Rc<[Slot]>, this: Option<Value>) -> Value {
    callee_of(def, function_of(editor, def, outer, this, true))
}
fn callee_of(def: &Def, function: Rc<Function>) -> Value {
    Value::Function(Rc::new(Callee {
        boxed: function.boxed,
        name: def.name.to_vec(),
        function: Some(function),
        given: Vec::new(),
        own: None,
        loose: false,
    }))
}
/// Whether a name with g: is that of a function.
pub(crate) fn is_global(editor: &Editor, name: &[u8]) -> bool {
    let plain = name.strip_prefix(b"g:");
    plain.is_some_and(|name| editor.functions.contains_key(name))
}
fn type_of_callee(callee: &Callee) -> Type {
    let known = callee
        .function
        .as_ref()
        .and_then(|function| def_of(function));
    let Some(def) = known else {
        let mut open = Signature::open(match (&callee.name[..], &callee.function) {
            (b"", _) | (_, Some(_)) => Type::Unknown,
            (name, None) if crate::known::is_known(name) => builtins::returns_of(name),
            _ => Type::Any,
        });
        if crate::known::is_known(&callee.name) {
            open.params.push(Type::Unknown);
        }
        return Type::Function(Rc::new(open));
    };
    let whole = def.signature();
    if callee.given.is_empty() {
        return Type::Function(whole);
    }
    // The arguments that it has already are none that a call gives.
    let count = callee.given.len().min(whole.params.len());
    let mut left = (*whole).clone();
    left.params.drain(..count);
    left.least = left.least.saturating_sub(count);
    Type::Function(Rc::new(left))
}
/// The name of the type of a value: Vim's reference manual, typename().
pub(crate) fn type_name(editor: &Editor, value: &Value) -> String {
    let function = match value {
        Value::Function(callee) if callee.function.is_none() => {
            let function = editor.functions.get(&callee.name).cloned();
            function.map(|function| {
                let mut callee = (**callee).clone();
                callee.function = Some(function);
                callee
            })
        }
        _ => None,
    };
    match function.filter(|callee| {
        callee
            .function
            .as_ref()
            .is_some_and(|f| def_of(f).is_some())
    }) {
        Some(callee) => type_of_callee(&callee).name(),
        None => Type::of(value).name(),
    }
}

impl Editor {
    /// Change to the names of another script, or with None to the older language. Returns what
    /// it was before.
    pub(crate) fn speak(&mut self, scope: Option<Rc<Scope>>) -> Option<Rc<Scope>> {
        crate::value::say_plainly(scope.is_some());
        std::mem::replace(&mut self.nine.active, scope)
    }
    /// The same for the script that made what runs now.
    pub(crate) fn speak_as(&mut self, script: usize) -> Option<Rc<Scope>> {
        let scope = self
            .nine
            .scripts
            .get(&script)
            .filter(|scope| scope.new)
            .cloned();
        self.speak(scope)
    }
    /// Run the command of a mapping. One with <ScriptCmd> has the number of the script that made
    /// it in front, and sees the names of that.
    pub fn mapped_command(
        &mut self,
        line: &[u8],
        input: &mut dyn std::io::BufRead,
        out: &mut dyn Write,
    ) -> crate::Result<()> {
        let Some((script, line)) = script_of(line) else {
            return self.whole_command(line, input, out);
        };
        let own = std::mem::replace(&mut self.script, script);
        let before = self.speak_as(script);
        let result = self.whole_command(line, input, out);
        self.speak(before);
        self.script = own;
        result
    }
    /// Whether a file was read. One that the sandbox refused counts as read only in there, where
    /// another try ends the same way.
    pub(crate) fn is_read(&self, file: &[u8]) -> bool {
        let at = self.scripts.iter().position(|script| script == file);
        at.is_some_and(|at| self.is_boxed() || !self.nine.refused.contains(&(at + 1)))
    }
    /// Whether the commands that run now see a variable of their script by a name.
    pub(crate) fn is_own_name(&self, name: &[u8]) -> bool {
        let found = self.nine.active.as_ref().and_then(|scope| scope.find(name));
        matches!(found, Some(Entry::Var(_)))
    }
    /// The number of the language of a script, as scriptversion of maparg() says it.
    pub(crate) fn language_of(&self, script: usize) -> i64 {
        match self.nine.scripts.contains_key(&script) {
            true => 999_999,
            false => 1,
        }
    }
    /// Whether the commands that run now are of this language.
    pub(crate) fn speaks_new(&self) -> bool {
        self.nine.active.is_some()
    }
    /// Say what is wrong with a command, or make an exception of it if commands try something.
    /// What led there only gets to know that it failed.
    pub(crate) fn fail_def(
        &mut self,
        error: &'static str,
        command: &[u8],
        compiling: bool,
        out: &mut dyn Write,
    ) -> &'static str {
        if matches!(error, ALREADY | REFUSED) {
            return error;
        }
        let new = error != THROWN;
        let error = self.caught_error(error, command);
        if let (THROWN, true, b"", Some(thrown)) = (error, new, command, &mut self.thrown) {
            thrown.open = thrown.text.starts_with(b"Vim:E");
        }
        if matches!(error, THROWN | INTERRUPTED | crate::memory::FULL) {
            return error;
        }
        let before = std::mem::replace(&mut self.nine.compiling, compiling);
        let said = self.wrong_line(error, out);
        self.nine.compiling = before;
        said.err().unwrap_or(ALREADY)
    }
    /// The variable of a script of this language that the older one calls s:name.
    pub(crate) fn script_slot(&self, script: usize, name: &[u8]) -> Option<Rc<scopes::Var>> {
        if self.nine.scripts.is_empty() {
            return None;
        }
        let scope = self.nine.scripts.get(&script).filter(|scope| scope.new)?;
        match scope.names.borrow().get(name) {
            Some(Entry::Var(var)) => Some(var.clone()),
            _ => None,
        }
    }
    /// :lockvar and :unlockvar for a variable of a script. This is when the command runs, and
    /// all that gives a variable a value asks `slot_is_free` when it runs: what is made of a
    /// script before that knows nothing of a lock.
    pub(crate) fn lock_slot(
        &mut self,
        slot: &Slot,
        name: &[u8],
        on: bool,
        depth: usize,
    ) -> crate::Result<()> {
        let value = slot.borrow().clone();
        value.lock(on, depth)?;
        let locked = &mut self.nine.locked;
        if !on {
            locked.remove(&Rc::as_ptr(slot));
            return Ok(());
        }
        if locked.len().is_power_of_two() {
            // Those of blocks that are over.
            locked.retain(|_, one| Rc::strong_count(&one.slot) > 1);
        }
        let one = Locked {
            slot: slot.clone(),
            name: name.to_vec(),
            alone: depth == 0,
        };
        locked.insert(Rc::as_ptr(slot), one);
        Ok(())
    }
    /// Fail if :lockvar keeps a variable of a script. A message has the name that the command
    /// has for it, or that of the lock.
    #[inline]
    pub(crate) fn slot_is_free(
        &mut self,
        slot: &Slot,
        loose: bool,
        name: Option<&[u8]>,
    ) -> crate::Result<()> {
        if self.nine.locked.is_empty() {
            return Ok(());
        }
        let Some(one) = self.nine.locked.get(&Rc::as_ptr(slot)) else {
            return Ok(());
        };
        let (name, alone) = (name.unwrap_or(&one.name).to_vec(), one.alone);
        match alone {
            // Measured: a function does not mind a lock of the variable alone.
            true if !loose => Ok(()),
            true => Err(self.blame(&name, crate::functions::ONLY_NAME_FIXED)),
            false => Err(self.blame(&name, crate::value::FIXED)),
        }
    }
    /// Whether a variable of a script stays as it is.
    pub(crate) fn keeps_var(&self, var: &scopes::Var) -> bool {
        var.hold.get() != scopes::Hold::Free
            || self.nine.locked.contains_key(&Rc::as_ptr(&var.slot))
            || var.slot.borrow().is_locked()
    }
    /// The variable of this language that a command means with a name.
    pub(crate) fn var_named(&self, name: &[u8]) -> Option<Rc<scopes::Var>> {
        if let Some(own) = name.strip_prefix(b"s:") {
            return self.script_slot(self.script, own);
        }
        match self.nine.active.as_ref()?.find(name) {
            Some(Entry::Var(var)) => Some(var),
            _ => None,
        }
    }
    /// Forget the names of a script that is read again. Its variables are gone for the functions
    /// from before, which say so when they need one, and those functions are gone from the names.
    /// What a file of autoload exports stays until the file gives it again.
    fn forget_names(&mut self, scope: &Scope) {
        let gone = Rc::new(Alias {
            name: Vec::new(),
            kind: Type::Unknown,
        });
        for var in scope.clear() {
            let place = Rc::as_ptr(&var.slot);
            self.nine.locked.remove(&place);
            let old = var.slot.replace(Value::Alias(gone.clone()));
            let mut exports = self.nine.exports.values_mut();
            if let Some(export) = exports.find(|one| Rc::ptr_eq(&one.slot, &var.slot)) {
                let slot = Rc::new(RefCell::new(old));
                *export = scopes::Var::new(slot, var.kind.borrow().clone(), var.hold.get());
            }
        }
        let script = scope.script;
        let own = format!("<SNR>{script}_").into_bytes();
        self.functions.retain(|name, function| {
            let goes = function.script == script && name.starts_with(&own);
            match def_of(function).filter(|_| goes) {
                Some(def) => {
                    def.state.replace(State::Gone);
                    false
                }
                None => true,
            }
        });
    }
    /// The variable of a file of autoload that has a whole name.
    pub(crate) fn exported_var(&self, name: &[u8]) -> Option<Rc<scopes::Var>> {
        let name = name.strip_prefix(b"g:").unwrap_or(name);
        self.nine.exports.get(name).cloned()
    }
    /// Whether a name is that of a function that a Vim9 script only sees with g: in front.
    pub(crate) fn hides_function(&self, name: &[u8]) -> bool {
        let new = self.nine.active.as_ref().is_some_and(|scope| scope.new);
        new && name.first().is_some_and(u8::is_ascii_uppercase)
            && !name.contains(&b'#')
            && self.functions.contains_key(name)
            && self.own_function(name).is_none()
    }
    /// The whole name of a function that the commands that run now call by a short one.
    pub(crate) fn own_function(&self, name: &[u8]) -> Option<Vec<u8>> {
        let scope = self.nine.active.as_ref()?;
        if name.contains(&b':') || name.contains(&b'#') {
            return None;
        }
        if let Some(Entry::Function(def)) = scope.find(name) {
            return Some(def.name.to_vec());
        }
        let own = [format!("<SNR>{}_", scope.script).as_bytes(), name].concat();
        self.functions.contains_key(&own).then_some(own)
    }
}

/// The script of a command of a mapping with <ScriptCmd>, and the command.
fn script_of(line: &[u8]) -> Option<(usize, &[u8])> {
    let rest = line.strip_prefix(b"<SNR>")?;
    let end = rest.iter().position(|b| *b == b'_')?;
    let script = std::str::from_utf8(&rest[..end]).ok()?.parse().ok()?;
    Some((script, &rest[end + 1..]))
}
/// Give away what only a function that nobody has any more holds.
pub(crate) fn end_closure(closure: Rc<Closure>, to: &mut Vec<Value>) {
    if let Some(mut closure) = Rc::into_inner(closure) {
        to.extend(closure.this.take());
        end_slots(&mut closure.outer, to);
    }
}
pub(crate) fn end_slots(slots: &mut Rc<[Slot]>, to: &mut Vec<Value>) {
    if Rc::strong_count(slots) > 1 {
        return;
    }
    for slot in slots.iter().filter(|slot| Rc::strong_count(slot) == 1) {
        // The list of what can hold itself knows the place too, without holding it.
        if let Ok(mut value) = slot.try_borrow_mut() {
            to.push(std::mem::replace(&mut *value, Value::Number(0)));
        }
    }
}
/// The text of an object: its class, and its variables with their values.
pub(crate) fn write_object(
    object: Option<&Object>,
    quotes: bool,
    above: &mut Vec<*const ()>,
    out: &mut Vec<u8>,
) -> crate::Result<()> {
    let Some(object) = object else {
        out.extend(b"object of [unknown]");
        return Ok(());
    };
    if let Some(text) = TEXTS.with_borrow(|texts| texts.get(&std::ptr::from_ref(object)).cloned()) {
        out.extend(text);
        return Ok(());
    }
    let (class, all) = (&object.class, object.class.fields.borrow());
    let fields = object.fields.borrow();
    if class.is_enum() {
        // Its name and its number are the first two.
        out.extend(b"enum ");
        out.extend(&class.name);
        out.push(b'.');
        out.extend(fields.first().map_or(Ok(Vec::new()), Value::text)?);
    } else {
        out.extend(b"object of ");
        out.extend(&class.name);
    }
    out.extend(b" {");
    for (i, (field, value)) in all.iter().zip(fields.iter()).enumerate() {
        out.extend(if i > 0 { &b", "[..] } else { b"" });
        out.extend(&field.name);
        out.extend(b": ");
        value.write(quotes, above, out)?;
    }
    out.push(b'}');
    Ok(())
}
pub(crate) fn write_class(class: Option<&Class>, out: &mut Vec<u8>) {
    out.extend(match class {
        Some(class) if class.is_enum() => &b"enum "[..],
        _ => b"class ",
    });
    out.extend(class.map_or(&b"[unknown]"[..], |class| &class.name));
}
/// instanceof(): whether an object is one of a class, or of one of some.
pub(crate) fn is_instance(given: &[Value]) -> crate::Result<Value> {
    let Some(Value::Object(object)) = given.first() else {
        return Err("E616: Object required for argument 1");
    };
    let mut found = false;
    for class in &given[1..] {
        let class = match class {
            Value::Class(Some(class)) => class.clone(),

            _ => return Err("E693: Class or class typealias required for argument 2"),
        };
        found |= object
            .as_ref()
            .is_some_and(|object| object.class.is_a(&class));
    }
    Ok(Value::Number(found.into()))
}
/// The function that runs for one of the editor's, if it is of this language.
fn closure_of(function: &Rc<Function>) -> Option<&Rc<Closure>> {
    match &function.body {
        Body::Nine(closure) => Some(closure),
        _ => None,
    }
}
