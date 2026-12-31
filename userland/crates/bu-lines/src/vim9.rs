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
use code::Def;
pub(crate) use code::{Closure, Slot};
use scopes::{Entry, Scope};
use std::{cell::RefCell, collections::HashMap, io::Write, rc::Rc};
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
    exports: HashMap<Vec<u8>, Slot>,
    /// Whether the next command is one of the editor, and is not looked at again.
    pub pass: bool,
    /// A function that waits while a modifier in front of one of its commands does its part.
    parked: Option<run::Parked>,
    /// The room of functions that ended, for the next ones.
    spare: Vec<run::Held>,
    /// The room of the names of such functions.
    names: Vec<Vec<u8>>,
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
    /// Where :redir went before a function had it go to a variable of its own.
    pub redirected: Option<crate::redirect::Redirect>,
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
    fn is_far(&self) -> bool {
        // One that another thread made has its own room, and says nothing.
        (ROOM..ROOM * 4).contains(&self.0.abs_diff(here()))
    }
}
#[inline(never)]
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
/// A function as the editor keeps it.
fn function_of(def: &Rc<Def>, outer: Rc<[Slot]>, this: Option<Value>) -> Rc<Function> {
    Rc::new(Function {
        script: def.scope.script,
        more: true,
        body: Body::Nine(Rc::new(Closure {
            def: def.clone(),
            outer,
            this,
        })),
        ..Function::named(&def.name)
    })
}
/// The same as a value.
fn value_of(def: &Rc<Def>, outer: Rc<[Slot]>, this: Option<Value>) -> Value {
    Value::Function(Rc::new(Callee {
        boxed: false,
        name: def.name.clone(),
        function: Some(function_of(def, outer, this)),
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
            function.map(|function| Callee {
                function: Some(function),
                name: callee.name.clone(),
                given: callee.given.clone(),
                ..(*no_function()).clone()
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
    /// The variable of a file of autoload that has a whole name.
    pub(crate) fn exported_slot(&self, name: &[u8]) -> Option<Slot> {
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
            return Some(def.name.clone());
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
    for slot in Rc::get_mut(slots).into_iter().flatten() {
        if let Some(value) = Rc::get_mut(slot) {
            to.push(std::mem::replace(value.get_mut(), Value::Number(0)));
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
