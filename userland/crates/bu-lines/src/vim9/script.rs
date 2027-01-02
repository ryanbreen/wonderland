//! The commands of a script outside of functions, each of which runs before the next one is
//! read, and how the older language gets at this one: Vim's reference manual, vim9.txt,
//! :vim9script, :def, :import, and :export.
use super::{
    code::{Def, Expr, Goal, Place, State, Step, Target, What},
    commands::command_named,
    compile::{Compiler, Taken},
    expressions::Typed,
    run::{Flow, Machine},
    scopes::{Entry, Hold, Import, Scope, Var},
    text::{is_blank, is_word, starts_word, word_length},
    types::Type,
    ALREADY,
};
use crate::{
    functions::{Function, Lines},
    script::{ends_there, full_name, marker_of, THROWN},
    value::Value,
    Editor, Input, Result,
};
use std::{
    cell::{Cell, RefCell},
    io,
    io::Write,
    path::{Path, PathBuf},
    rc::Rc,
};

fn shown(text: &[u8]) -> String {
    String::from_utf8_lossy(text).into_owned()
}
/// Whether a line starts with a command of this language that the older one knows too, by its
/// whole name and how short it can be.
fn is_command(word: &[u8], name: &str, least: usize) -> bool {
    word.len() >= least && name.as_bytes().starts_with(word)
}
/// The names that a list or a text gives to :for, one after the other.
enum Items {
    List(Rc<crate::value::List>, Rc<Cell<Option<usize>>>),
    Values(std::vec::IntoIter<Value>),
}
impl Iterator for Items {
    type Item = Value;
    fn next(&mut self) -> Option<Value> {
        match self {
            Items::List(list, next) => {
                let at = next.get()?;
                let item = list.items.borrow().get(at).cloned()?;
                next.set(Some(at + 1));
                Some(item)
            }
            Items::Values(values) => values.next(),
        }
    }
}

impl Compiler<'_> {
    /// Run the commands of a script up to one of the words in `ends`, and stay there.
    pub(super) fn script(&mut self, ends: &[&str]) -> Result<Flow> {
        self.depth += 1;
        let result = match self.depth > 50 {
            true => Err(self.wrong(crate::commands::TOO_NESTED, b"")),
            false => self.script_here(ends),
        };
        self.depth -= 1;
        result
    }
    fn script_here(&mut self, ends: &[&str]) -> Result<Flow> {
        loop {
            crate::cycles::tidy();
            self.editor.checkpoint()?;
            if self.editor.done() || self.editor.ended {
                return Ok(Flow::Return);
            }
            if !self.next_command() {
                if ends.is_empty() {
                    return Ok(Flow::Next);
                }
                let error = self.no_end::<()>(ends);
                return error
                    .map(|()| Flow::Next)
                    .map_err(|error| self.wrong(error, b""));
            }
            self.now = self.at.row;
            self.tall = 0;
            let row = self.number_at(self.now);
            if let Some(source) = self.editor.sources.last_mut() {
                source.row = row;
            }
            if self.starts(b"}") && ends.contains(&"}") {
                return Ok(Flow::Next);
            }
            let colon = self.at;
            while self.reads(b":") {
                self.blanks();
            }
            if self.starts(b"#{") {
                let error = self.fail::<()>("E1170: Cannot use #{ to start a comment");
                return error
                    .map(|()| Flow::Next)
                    .map_err(|error| self.wrong(error, b""));
            }
            let flow = match self.word_that_opens() {
                Some(word) if ends.contains(&word) => return Ok(Flow::Next),
                Some(word) => self.word_now(word, ends)?,
                None => self.command_now(colon)?,
            };
            if flow != Flow::Next {
                return Ok(flow);
            }
        }
    }
    /// The command that starts here, if it is one of those that this goes over by itself.
    fn word_that_opens(&mut self) -> Option<&'static str> {
        let rest = self.rest();
        if matches!(rest, [b'{'] | [b'{', b' ' | b'\t' | b'|', ..])
            && matches!(rest[1..].trim_ascii_start(), [] | [b'#' | b'|', ..])
        {
            return Some("{");
        }
        let count = word_length(rest);
        let after = &rest[count..];
        let word = command_named(&rest[..count]);
        let next = after.trim_ascii_start();
        // Only a variable makes something else of the words that a script alone has.
        let defines = matches!(
            word,
            Some(
                "class" | "abstract" | "interface" | "enum" | "type" | "import" | "export" | "def"
            )
        ) && !matches!(after.first(), Some(b'(' | b'.' | b'['))
            && !next.starts_with(b"->");
        if defines {
            let name = rest[..count].to_vec();
            return word.filter(|_| !self.is_there(&name));
        }
        if matches!(after.first(), Some(b'(' | b'.' | b'[' | b':' | b','))
            && !rest.starts_with(b"if(")
        {
            return None;
        }
        if next.starts_with(b"=") && !next.starts_with(b"==") || next.starts_with(b"->") {
            return None;
        }
        let word = word?;
        let own = matches!(
            word,
            "if" | "elseif"
                | "else"
                | "endif"
                | "while"
                | "endwhile"
                | "for"
                | "endfor"
                | "try"
                | "catch"
                | "finally"
                | "endtry"
                | "def"
                | "enddef"
                | "class"
                | "endclass"
                | "abstract"
                | "interface"
                | "enum"
                | "type"
                | "import"
                | "export"
                | "function"
                | "finish"
                | "return"
                | "vim9script"
                | "break"
                | "continue"
        );
        own.then_some(word)
    }
    /// Say what is wrong with a command, or make an exception of it.
    pub(super) fn wrong(&mut self, error: &'static str, command: &[u8]) -> &'static str {
        let row = self.number_at(self.now);
        if let Some(source) = self.editor.sources.last_mut() {
            source.row = row;
        }
        self.editor.fail_def(error, command, false, self.out)
    }
    fn word_now(&mut self, word: &'static str, ends: &[&str]) -> Result<Flow> {
        let start = self.at;
        let count = match word {
            "{" => 1,
            _ => word_length(self.rest()),
        };
        self.go(count);
        // Measured: these are refused in the sandbox, and so nothing of them comes out of it.
        let outside = |word| {
            matches!(
                word,
                "{" | "class"
                    | "abstract"
                    | "interface"
                    | "enum"
                    | "type"
                    | "import"
                    | "vim9script"
            )
        };
        if self.editor.is_boxed() && outside(word) {
            let text = shown(self.text_at(start));
            let error = self.fail::<()>(format!("E48: Not allowed in sandbox: {text}"));
            return error
                .map(|()| Flow::Next)
                .map_err(|error| self.wrong(error, word.as_bytes()));
        }
        let flow = match word {
            "if" => return self.if_now(),
            "while" => return self.while_now(),
            "for" => return self.for_now(),
            "try" => return self.try_now(),
            "{" => {
                let flow = self.block_now(&["}"])?;
                if flow != Flow::Next {
                    return Ok(flow);
                }
                self.go(1);
                self.ends().map(|()| Flow::Next)
            }
            "break" | "continue" => {
                let inside = self.loops > 0;
                match (word, inside) {
                    ("break", false) => self.fail("E587: :break without :while or :for"),
                    (_, false) => self.fail("E586: :continue without :while or :for"),
                    ("break", _) => Ok(Flow::Break),
                    _ => Ok(Flow::Continue),
                }
            }
            "finish" => {
                self.editor.ended = true;
                self.ends().map(|()| Flow::Return)
            }
            "return" => self.fail("E133: :return not inside a function"),
            "vim9script" => {
                self.fail("E1039: \"vim9script\" must be the first command in a script")
            }
            "def" => self.def_now().map(|()| Flow::Next),
            "function" => self.function_now(start).map(|()| Flow::Next),
            "import" => self.import_now().map(|()| Flow::Next),
            "export" => self.export_now().map(|()| Flow::Next),
            "class" | "abstract" | "interface" | "enum" | "type" => {
                self.class_now(word).map(|()| Flow::Next)
            }
            word => self.misplaced(word, ends).map(|()| Flow::Next),
        };
        flow.map_err(|error| self.wrong(error, word.as_bytes()))
    }
    /// Run commands with names of their own.
    fn block_now(&mut self, ends: &[&str]) -> Result<Flow> {
        let inner = Scope::within(&self.scope);
        // What :execute declares is gone at the end of the block too.
        let active = self.editor.speak(Some(inner.clone()));
        let scope = std::mem::replace(&mut self.scope, inner);
        let result = self.script(ends);
        self.scope = scope;
        self.editor.speak(active);
        result
    }
    fn machine(&mut self) -> Machine<'_> {
        Machine::loose(self.editor, self.out, &self.scope)
    }
    /// The value of something that was read.
    pub(super) fn value_now(&mut self, code: &Expr) -> Result<Value> {
        let mut machine = self.machine();
        let value = machine.value(code);
        machine.end();
        value
    }
    /// Show what :echo has already.
    pub(super) fn say_now(&mut self, all: &[Expr]) -> Result<()> {
        let detail = std::mem::take(&mut self.editor.detail);
        let mut machine = self.machine();
        let result = machine.say(super::code::Says::Echo, all);
        machine.end();
        self.editor.detail = detail;
        result
    }
    /// Run one command that is no part of a block, and that can have a colon in front.
    fn command_now(&mut self, colon: Place) -> Result<Flow> {
        let start = std::mem::replace(&mut self.at, colon);
        let mut steps: Vec<Step> = Vec::new();
        let made = self.command(&mut steps);
        // Messages name the last line of a command.
        self.now = self.at.row;
        let row = self.number_at(self.now);
        if let Some(source) = self.editor.sources.last_mut() {
            source.row = row;
        }
        let name = match steps.first().map(|step| &step.what) {
            Some(What::Do(_)) if starts_word(self.text_at(start), b"call") => b"call".to_vec(),
            Some(What::Do(_) | What::Change(..)) if !self.assigns(start) => b"eval".to_vec(),
            _ if self.text_at(start).starts_with(b"[") => b"var".to_vec(),
            Some(What::Command(_) | What::Under(..) | What::Older(_)) => Vec::new(),
            _ => {
                let text = self.text_at(start);
                let count = word_length(text);
                match command_named(&text[..count]).filter(|_| !self.assigns(start)) {
                    Some(name) => name.as_bytes().to_vec(),
                    None if self.assigns(start) => b"var".to_vec(),
                    None if steps.is_empty() => match full_name(text) {
                        // One that is not there has no name.
                        name if name.is_empty() && !text[count..].starts_with(b"(") => name,
                        name if text[count..].starts_with(b"(") || name.is_empty() => {
                            b"eval".to_vec()
                        }
                        name => name,
                    },
                    None => b"eval".to_vec(),
                }
            }
        };
        let result = made.and_then(|()| {
            let end = if self.at.row == start.row {
                self.at.col
            } else {
                usize::MAX
            };
            let line = self.lines.get(start.row).map_or(&b""[..], |(_, line)| line);
            let said = line.get(start.col..end.min(line.len())).unwrap_or_default();
            let said = said.trim_ascii_end().to_vec();
            let mut machine = self.machine();
            machine.own.said = said;
            let flow = machine.steps(&steps);
            machine.end();
            flow
        });
        result.map_err(|error| self.wrong(error, &name))
    }
    /// Whether the command at a place gives something a value.
    fn assigns(&self, at: Place) -> bool {
        let text = self.text_at(at);
        let count = text.iter().take_while(|b| !is_blank(b)).count();
        let next = text[count..].trim_ascii_start();
        let sign = next.iter().position(|b| *b == b'=').filter(|at| *at < 3);
        sign.is_some_and(|at| {
            !matches!(next.get(at + 1), Some(b'=' | b'~'))
                && next[..at].iter().all(|b| b"+-*/%.".contains(b))
        })
    }

    /// The value of a condition, and what comes after it.
    fn test_now(&mut self, word: &str) -> Result<bool> {
        let value = self.condition().and_then(|code| {
            let mut machine = self.machine();
            let yes = machine.is_true(&code);
            machine.end();
            yes
        });
        value.map_err(|error| self.wrong(error, word.as_bytes()))
    }
    /// Go over commands that do not run, and over the name of the one that ends them.
    fn to_end(&mut self, ends: &[&str]) -> Result<&'static str> {
        let word = self.over(ends).map_err(|error| self.wrong(error, b""))?;
        self.go_over_word();
        Ok(word)
    }
    fn go_over_word(&mut self) -> Option<&'static str> {
        while self.reads(b":") {
            self.blanks();
        }
        self.now = self.at.row;
        let count = word_length(self.rest());
        let word = command_named(&self.rest()[..count]);
        self.go(count);
        word
    }
    fn end_now(&mut self, word: &str) -> Result<Flow> {
        let ends = self.ends();
        ends.map(|()| Flow::Next)
            .map_err(|error| self.wrong(error, word.as_bytes()))
    }
    fn if_now(&mut self) -> Result<Flow> {
        let ends = &["elseif", "else", "endif"];
        let mut yes = self.test_now("if")?;
        let (mut done, mut last) = (false, false);
        loop {
            let word = if yes && !done {
                done = true;
                let flow = self.block_now(ends)?;
                if flow != Flow::Next {
                    return Ok(flow);
                }
                self.go_over_word().unwrap_or("endif")
            } else {
                self.to_end(ends)?
            };
            match word {
                "endif" => return self.end_now(word),
                _ if last => {
                    let error = self.fail::<()>(match word {
                        "else" => "E583: Multiple :else",
                        _ => "E584: :elseif after :else",
                    });
                    return error
                        .map(|()| Flow::Next)
                        .map_err(|error| self.wrong(error, word.as_bytes()));
                }
                "else" => {
                    self.end_now(word)?;
                    (yes, last) = (true, true);
                }
                _ if done => {
                    self.over_command();
                    yes = false;
                }
                _ => yes = self.test_now(word)?,
            }
        }
    }
    fn while_now(&mut self) -> Result<Flow> {
        let top = self.at;
        let ends = &["endwhile"];
        loop {
            self.at = top;
            self.now = top.row;
            let yes = self.test_now("while")?;
            let body = self.at;
            if yes {
                self.loops += 1;
                let flow = self.block_now(ends);
                self.loops -= 1;
                match flow? {
                    Flow::Return => return Ok(Flow::Return),
                    Flow::Break => self.at = body,
                    _ => continue,
                }
            }
            self.to_end(ends)?;
            return self.end_now("endwhile");
        }
    }
    fn for_now(&mut self) -> Result<Flow> {
        let ends = &["endfor"];
        let head = self.for_head();
        let (names, many, rest, value) = head.map_err(|error| self.wrong(error, b"for"))?;
        let item = match &value {
            Value::List(list) => list.item(),
            _ => None,
        };
        let mut items = match value {
            Value::List(list) => {
                let next = list.follow();
                Items::List(list, next)
            }
            Value::Text(text) => {
                let all: Vec<_> = crate::builtin::characters(&text)
                    .into_iter()
                    .map(Value::Text)
                    .collect();
                Items::Values(all.into_iter())
            }
            Value::Blob(bytes) => {
                let all: Vec<_> = bytes
                    .items
                    .borrow()
                    .iter()
                    .map(|b| Value::Number((*b).into()))
                    .collect();
                Items::Values(all.into_iter())
            }
            _ => {
                let error = "E1098: String, List or Blob required";
                return Err(self.wrong(error, b"for"));
            }
        };
        let inner = Scope::within(&self.scope);
        let mut goals = Vec::new();
        for one in &names {
            if one.name == b"_" {
                goals.push(Goal {
                    target: Target::Nowhere,
                    check: None,
                });
                continue;
            }
            if one.name.get(1) == Some(&b':') {
                goals.push(Goal {
                    target: Target::Named(one.name.clone()),
                    check: None,
                });
                continue;
            }
            let there = self.is_taken(&one.name);
            let free = match there {
                true => self.fail(format!(
                    "E1041: Redefining script item: \"{}\"",
                    shown(&one.name)
                )),
                false => self.can_be_name(&one.name),
            };
            free.map_err(|error| self.wrong(error, b"for"))?;
            let known = item
                .as_ref()
                .filter(|_| !many)
                .map_or(Type::Any, |item| (**item).clone());
            let kind = one.kind.clone().unwrap_or(known);
            let slot = Rc::new(RefCell::new(kind.first()));
            goals.push(Goal {
                target: Target::Shared(slot.clone()),
                check: one.kind.clone().map(Rc::new),
            });
            // Only the loop itself gives it another value.
            inner.add(&one.name, Entry::Var(Var::new(slot, kind, Hold::Name)));
        }
        let body = self.at;
        let scope = std::mem::replace(&mut self.scope, inner);
        let mut result = Ok(Flow::Next);
        for item in items.by_ref() {
            self.at = body;
            let mut machine = self.machine();
            let given = match many {
                true => machine.spread(&goals, rest, item, goals.len()),
                false => machine.set(&goals[0], item),
            };
            machine.end();
            if let Err(error) = given {
                result = Err(self.wrong(error, b"for"));
                break;
            }
            self.loops += 1;
            result = self.block_now(ends);
            self.loops -= 1;
            if matches!(result, Err(_) | Ok(Flow::Break | Flow::Return)) {
                break;
            }
        }
        self.scope = scope;
        if let Flow::Return = result? {
            return Ok(Flow::Return);
        }
        self.at = body;
        self.to_end(ends)?;
        self.end_now("endfor")
    }
    fn for_head(&mut self) -> Result<(Vec<Taken>, bool, bool, Value)> {
        let (names, many, rest) = self.loop_names()?;
        let value = self.expression()?;
        self.ends()?;
        let value = self.value_now(&value.code)?;
        Ok((names, many, rest, value))
    }
    fn try_now(&mut self) -> Result<Flow> {
        let ends = &["catch", "finally", "endtry"];
        self.end_now("try")?;
        let body = self.at;
        self.editor.trying += 1;
        let before = self.editor.caught.clone();
        let result = self.try_parts(ends, body, before.as_ref());
        self.editor.trying = self.editor.trying.saturating_sub(1);
        self.editor.caught = before;
        result
    }
    fn try_parts(
        &mut self,
        ends: &[&str],
        body: Place,
        before: Option<&crate::script::Thrown>,
    ) -> Result<Flow> {
        let mut result = self.block_now(ends);
        let mut thrown = None;
        let mut here = body;
        let mut last = false;
        // What ends the script after :finally, and whether the parts with :catch go by: one had
        // its turn, or one had a wrong pattern. Measured.
        let (mut stops, mut goes_by) = (None, false);
        loop {
            match result {
                Err(THROWN) if thrown.is_none() => {
                    thrown = self.editor.thrown.take();
                    self.at = here;
                    self.over(ends).map_err(|error| self.wrong(error, b""))?;
                }
                Err(error) if error != THROWN => {
                    stops = Some(error);
                    self.at = here;
                    self.over(ends).map_err(|error| self.wrong(error, b""))?;
                    result = Ok(Flow::Next);
                }
                Ok(Flow::Next) => {}
                _ => {
                    self.at = here;
                    self.over(ends).map_err(|error| self.wrong(error, b""))?;
                }
            }
            let word = self.go_over_word().unwrap_or("endtry");
            if word == "endtry" {
                self.end_now(word)?;
                break;
            }
            if last {
                let error = self.fail::<()>(match word {
                    "catch" => "E604: :catch after :finally",
                    _ => "E607: Multiple :finally",
                });
                return error
                    .map(|()| Flow::Next)
                    .map_err(|error| self.wrong(error, word.as_bytes()));
            }
            if word == "finally" {
                last = true;
                self.end_now(word)?;
                here = self.at;
                let ended = std::mem::take(&mut self.editor.ended);
                self.editor.caught = before.cloned();
                match self.block_now(ends) {
                    Ok(Flow::Next) => {
                        self.editor.ended |= ended;
                        let waits = thrown.is_some() || stops.is_some();
                        if result.is_ok_and(|flow| flow != Flow::Next) || waits {
                            // It is behind the commands, and what waited comes now.
                            let word = self.go_over_word().unwrap_or("endtry");
                            self.end_now(word)?;
                            break;
                        }
                    }
                    other => {
                        thrown = None;
                        result = other;
                    }
                }
                continue;
            }
            let text = self.rest().trim_ascii_start().to_vec();
            let pattern = self
                .catch_pattern()
                .and_then(|pattern| self.ends().map(|()| pattern));
            let looks = thrown.as_ref().filter(|_| !goes_by && stops.is_none());
            let caught = match (looks, pattern) {
                (_, Err(error)) => {
                    self.go(self.rest().len());
                    Err(error)
                }
                (None, _) => Ok(false),
                (Some(_), Ok(None)) => Ok(true),
                (Some(thrown), Ok(Some(pattern))) => {
                    let found = self.editor.matches(&thrown.text, &pattern, false);
                    found.or_else(|_| {
                        let text = shown(text.get(1..).unwrap_or_default());
                        self.fail(format!("E475: Invalid argument: {text}"))
                    })
                }
            };
            here = self.at;
            let caught = caught.unwrap_or_else(|error| {
                let error = self.wrong(error, b"catch");
                goes_by = true;
                match self.editor.thrown.take().filter(|_| error == THROWN) {
                    Some(new) => thrown = Some(new),
                    None => stops = Some(error),
                }
                false
            });
            if caught {
                // No other :catch gets what this one throws.
                goes_by = true;
                self.editor.caught = thrown.take();
                result = self.block_now(ends);
            } else {
                // The next part comes, whatever waits.
                self.over(ends).map_err(|error| self.wrong(error, b""))?;
                here = self.at;
                if result.is_ok_and(|flow| flow != Flow::Next) {
                    continue;
                }
                if thrown.is_none() {
                    result = Ok(Flow::Next);
                } else {
                    // What was thrown stays thrown while this part goes by.
                    result = Ok(Flow::Next);
                }
            }
        }
        if let (Some(error), Ok(Flow::Next)) = (stops, result) {
            return Err(error);
        }
        if let Some(thrown) = thrown {
            self.editor.thrown = Some(thrown);
            return Err(THROWN);
        }
        result
    }

    /// Give a new variable of a script its value at once.
    pub(super) fn declare_now(
        &mut self,
        name: &[u8],
        kind: Option<Type>,
        hold: Hold,
        value: Typed,
    ) -> Result<What> {
        if let Type::Void = value.kind {
            return self.fail("E1031: Cannot use void value");
        }
        let code = match &kind {
            Some(kind) => self.wanted(value, kind, 0)?,
            None => value.code,
        };
        let value = self.value_now(&code)?;
        self.add_now(name, kind, hold, value, None)?;
        Ok(What::Nothing)
    }
    fn add_now(
        &mut self,
        name: &[u8],
        kind: Option<Type>,
        hold: Hold,
        value: Value,
        slot: Option<super::Slot>,
    ) -> Result<()> {
        match &value {
            Value::Class(Some(class)) if kind.is_none() => {
                let (error, what) = if class.is_enum() {
                    ("E1421", "Enum")
                } else {
                    ("E1405", "Class")
                };
                let name = shown(&class.name);
                return self.fail(format!(
                    "{error}: {what} \"{name}\" cannot be used as a value"
                ));
            }
            value => self.no_alias(&Type::of(value))?,
        }
        let kind = kind.unwrap_or_else(|| match Type::of(&value) {
            Type::Number if matches!(value, Value::Number(0 | 1)) => Type::Truth,
            Type::Unknown => Type::Any,
            kind => kind,
        });
        if let (Type::Function(_), false) = (&kind, name[0].is_ascii_uppercase() || name[0] == b'_')
        {
            let name = shown(name);
            return self.fail(format!(
                "E704: Funcref variable name must start with a capital: {name}"
            ));
        }
        kind.mark(&value);
        if hold == Hold::Value {
            value.lock(true, 100)?;
        }
        if name == b"_" {
            return Ok(());
        }
        let slot = slot.unwrap_or_else(|| Rc::new(value.into()));
        self.scope.add(name, Entry::Var(Var::new(slot, kind, hold)));
        Ok(())
    }
    /// The same for the names in brackets, which get the items of a list.
    pub(super) fn spread_now(
        &mut self,
        mut goals: Vec<(Goal, Type)>,
        names: Vec<(usize, Vec<u8>, Option<Type>, Place)>,
        rest: bool,
        value: Typed,
        hold: Hold,
    ) -> Result<What> {
        let value = self.value_now(&value.code)?;
        let mut slots = Vec::new();
        for (at, name, kind, _) in names {
            let slot = Rc::new(RefCell::new(Value::Number(0)));
            goals[at].0 = Goal {
                target: Target::Shared(slot.clone()),
                check: None,
            };
            slots.push((name, kind, slot));
        }
        let goals: Vec<_> = goals
            .into_iter()
            .map(|(mut goal, kind)| {
                if goal.check.is_none() && !kind.is_open() {
                    goal.check = Some(Rc::new(kind));
                }
                goal
            })
            .collect();
        let mut machine = self.machine();
        let result = machine.spread(&goals, rest, value, goals.len());
        machine.end();
        result?;
        for (name, kind, slot) in slots {
            let mut value = slot.borrow().clone();
            if let Some(kind) = &kind {
                value = self.machine().checked(value, kind, 0)?;
                slot.replace(value.clone());
            }
            self.add_now(&name, kind, hold, value, Some(slot))?;
        }
        Ok(What::Nothing)
    }

    /// Go to the line that ends a function, over the ones in it.
    pub(super) fn to_enddef(&mut self) -> bool {
        let mut depth = vec!["enddef"];
        let mut row = self.at.row + 1;
        let mut wrong = None;
        while let Some((_, line)) = self.lines.get(row).filter(|_| row <= self.last_row) {
            let line = line.trim_ascii_start();
            let line = line.strip_prefix(b":").unwrap_or(line);
            let (word, tail) = line.split_at(word_length(line));
            let last = depth.last().copied().unwrap_or("enddef");
            let ends = match last {
                "enddef" => word == b"enddef",
                _ => is_command(word, last, 4),
            };
            if last == "enddef" && is_command(word, "endfunction", 4) && tail.is_empty() {
                wrong.get_or_insert(row);
            }
            if ends {
                depth.pop();
                if depth.is_empty() {
                    self.at = Place {
                        row,
                        col: line_start(&self.lines[row].1) + word.len(),
                    };
                    return true;
                }
            } else if last == "enddef"
                && word == b"def"
                && tail.contains(&b'(')
                && tail.first().is_some_and(|b| is_blank(b) || *b == b'!')
            {
                depth.push("enddef");
            } else if last == "enddef"
                && is_command(word, "function", 2)
                && crate::functions::defines(tail)
                && !tail.starts_with(b"(")
            {
                depth.push("endfunction");
            } else if let Some(at) = line.windows(4).position(|part| part == b" =<<") {
                let marker = marker_of(&line[at + 4..]);
                if let Ok((marker, _, trims)) = marker {
                    let ends = |(_, line): &(usize, Vec<u8>)| ends_there(line, &marker, trims);
                    let after = self.lines[row + 1..].iter().position(ends);
                    row += after.map_or(0, |count| count + 1);
                }
            }
            row += 1;
        }
        self.mismatch = wrong;
        false
    }
    /// A function whose parenthesis is here, with its commands up to :enddef, or without them.
    pub(super) fn function_here(
        &mut self,
        name: &[u8],
        short: &[u8],
        fixed: bool,
        open: bool,
    ) -> Result<Rc<Def>> {
        if !self.starts(b"(") {
            if self.rest().trim_ascii_start().starts_with(b"(") {
                return self.fail_here("E1068: No white space allowed before '(': ");
            }
            let rest = shown(self.rest());
            return self.fail(format!("E124: Missing '(': {}{rest}", shown(short)));
        }
        let head = self.at;
        self.go(1);
        let (taken, rest) = self.parameters(false)?;
        let returns = self.returned()?;
        self.ends()?;
        let returns = match (&self.class, short.starts_with(b"new") && !fixed) {
            (Some(class), true) if returns.is_none() => Type::Object(Some(class.clone())),
            (Some(_), true) => {
                return self.fail("E1365: Cannot use a return type with the \"new\" method");
            }
            _ => returns.unwrap_or(Type::Void),
        };
        let signature = Self::signature_of(&taken, rest, returns);
        let body = self.at;
        if !open && !self.to_enddef() {
            if let Some(row) = self.mismatch.take() {
                self.now = row;
                return self.fail("E1151: Mismatched endfunction");
            }
            return self.fail("E1057: Missing :enddef");
        }
        Ok(Rc::new(Def {
            name: name.into(),
            short: short.to_vec(),

            signature: RefCell::new(Rc::new(signature)),
            lines: self.lines.clone(),
            head,
            body,
            last: self.at.row,
            scope: self.scope.clone(),
            class: self.class.clone(),
            fixed,
            boxed: self.boxed,
            state: RefCell::new(State::Waits),
            exported: Cell::new(false),
        }))
    }
    /// :def of a script.
    pub(super) fn def_now(&mut self) -> Result<()> {
        let force = self.reads(b"!");
        self.blanks();
        if force && self.scope.new && !self.starts(b"g:") {
            return self.fail("E477: No ! allowed");
        }
        let start = self.at;
        let count = self
            .rest()
            .iter()
            .take_while(|b| is_word(b) || matches!(b, b':' | b'#'))
            .count();
        let name = self.rest()[..count].to_vec();
        if name.is_empty() {
            if self.is_over() {
                return self.fail("E129: Function name required");
            }
            return self.fail(format!(
                "E129: Function name required: {}",
                self.shown(start)
            ));
        }
        let (short, global) = match (&name[..], self.scope.new) {
            ([b'g', b':', rest @ ..], _) => (rest.to_vec(), true),
            ([b's', b':', ..], true) => {
                return self.fail(format!(
                    "E1268: Cannot use s: in Vim9 script: {}",
                    self.shown(start)
                ));
            }
            ([b's', b':', rest @ ..], false) => (rest.to_vec(), false),
            (name, true) if name.contains(&b'#') => {
                return self.fail(format!(
                    "E1263: Cannot use name with # in Vim9 script, use export instead: {}",
                    shown(name)
                ));
            }
            (name, new) => (name.to_vec(), !new),
        };
        let capital = short
            .first()
            .is_some_and(|b| b.is_ascii_uppercase() || !global && *b == b'_');
        if !capital && !short.contains(&b'#') && !name.starts_with(b"s:") {
            return match self.scope.new {
                true if matches!(&name[..], [_, b':', ..]) && !global => self.fail(format!(
                    "E884: Function name cannot contain a colon: {}",
                    self.shown(start)
                )),
                true => self.fail(format!(
                    "E1267: Function name must start with a capital: {}",
                    self.shown(start)
                )),
                false => self.fail(format!(
                    "E128: Function name must start with a capital or \"s:\": {}",
                    self.shown(start)
                )),
            };
        }
        let own = [format!("<SNR>{}_", self.scope.script).as_bytes(), &short].concat();
        let prefix = self.scope.prefix.borrow().clone().filter(|_| self.exports);
        let whole = match (&prefix, global) {
            (_, true) => short.clone(),
            (Some(prefix), _) => [&prefix[..], &short].concat(),
            (None, false) => own,
        };
        if !global && !force && self.scope.new && self.scope.names.borrow().contains_key(&short) {
            return self.fail(format!("E1073: Name already defined: {}", shown(&whole)));
        }
        if global && !force {
            let script = self.scope.script;
            let old = self.editor.functions.get(&whole);
            if old.is_some_and(|old| old.script != script || old.read == self.editor.reading) {
                if self.scope.new {
                    return self.fail(format!("E1073: Name already defined: {}", shown(&whole)));
                }
                return self.fail(format!(
                    "E122: Function {} already exists, add ! to replace it",
                    shown(&whole)
                ));
            }
        }
        self.go(count);
        let def = self.function_here(&whole, &short, false, false)?;
        self.blanks();
        if !self.is_over() && !self.starts(b"|") {
            self.now = self.at.row;
            return self.fail_here("E1173: Text found after enddef: ");
        }
        self.ends()?;
        let function = super::function_of(self.editor, &def, Rc::default(), None, true);
        let mut function = (*function).clone();
        function.read = self.editor.reading;
        let old = self.editor.functions.insert(whole, Rc::new(function));
        if let Some(old) = old.as_ref().and_then(|old| super::def_of(old)) {
            // The one that a file of autoload had before, for those who know it.
            if prefix.is_some() && !global {
                old.state.replace(State::Gone);
            }
        }
        if !global && self.scope.new {
            self.scope.add(&short, Entry::Function(def));
        }
        Ok(())
    }
    /// :function of a script of this language, whose commands are of the older one.
    fn function_now(&mut self, start: Place) -> Result<()> {
        let line = self.rest().to_vec();
        if !crate::functions::defines(&line) {
            self.at = start;
            let mut text = self.rest().to_vec();
            self.go(text.len());
            // One of the script itself is listed by its plain name.
            let name = line.trim_ascii();
            if matches!(self.scope.find(name), Some(Entry::Function(_))) {
                text = [&b"function s:"[..], name].concat();
            }
            let before = self.editor.speak(None);
            let result = self
                .editor
                .execute(&text, &mut Input::typed(&mut io::empty()), self.out);
            self.editor.speak(before);
            return result;
        }
        let (force, name) = match line.strip_prefix(b"!") {
            Some(rest) => (&b"!"[..], rest.trim_ascii_start()),
            None => (&b""[..], line.trim_ascii_start()),
        };
        let count = name.iter().take_while(|b| **b != b'(').count();
        let plain = name[..count].trim_ascii();
        let scoped = plain.contains(&b':') || plain.contains(&b'#') || plain.contains(&b'.');
        if !scoped && !force.is_empty() {
            return self.fail("E477: No ! allowed");
        }
        let args = [force, if scoped { b"" } else { &b"s:"[..] }, name].concat();
        let (lines, first, last) = (self.lines.clone(), self.at.row, self.last_row);
        let mut row = first;
        let from = self.number_at(first);
        let more = || {
            row += 1;
            let (number, line) = lines.get(row).filter(|_| row <= last)?;
            Some((number.saturating_sub(from), line.clone()))
        };
        let before = self.editor.speak(None);
        let result = self.editor.define_function(&args, more, self.out);
        self.editor.speak(before);
        self.at = Place {
            row: row.min(last),
            col: usize::MAX,
        };
        if result == Err(crate::functions::EXISTS) && self.scope.new {
            let name = String::from_utf8_lossy(&self.editor.detail).into_owned();
            return self.fail(format!("E1073: Name already defined: {name}"));
        }
        result.map(drop)
    }
    /// :export and what it is in front of.
    fn export_now(&mut self) -> Result<()> {
        self.blanks();
        let word = command_named(&self.rest()[..word_length(self.rest())]);
        let known = matches!(
            word,
            Some(
                "var"
                    | "final"
                    | "const"
                    | "def"
                    | "class"
                    | "abstract"
                    | "interface"
                    | "enum"
                    | "type"
            )
        );
        let Some(word) = word.filter(|_| known) else {
            if self.is_over() {
                return self.fail("E492: Not an editor command: export");
            }
            return self.fail("E1043: Invalid command after :export");
        };
        // Measured: of what a block has, others see only the functions, as the rest of the
        // script does.
        let mut whole = self.scope.clone();
        while let Some(around) = &whole.around {
            whole = around.clone();
        }
        let before: Vec<_> = whole.names.borrow().keys().cloned().collect();
        self.exports = true;
        self.go(word_length(self.rest()));
        let result = match word {
            "var" | "final" | "const" => self.variable(word).and_then(|_| self.ends()),
            "def" => self.def_now(),
            word => self.class_now(word),
        };
        self.exports = false;
        result?;
        let mut names = whole.names.borrow_mut();
        let prefix = whole.prefix.borrow().clone();
        for (name, entry) in names.iter_mut().filter(|(name, _)| !before.contains(name)) {
            match entry {
                Entry::Var(var) => {
                    var.exported.set(true);
                    if let Some(prefix) = &prefix {
                        let whole = [&prefix[..], name].concat();
                        self.editor.nine.exports.insert(whole, var.clone());
                    }
                }
                Entry::Function(def) => def.exported.set(true),
                Entry::Class(_, exported) | Entry::Alias(_, exported) => *exported = true,
                Entry::Import(_) => {}
            }
        }
        Ok(())
    }
    /// :import with a file, and the name that it gets.
    fn import_now(&mut self) -> Result<()> {
        self.blanks();
        let late = starts_word(self.rest(), b"autoload");
        if late {
            self.go(8);
            self.blanks();
        }
        let start = self.at;
        let value = self.expression()?;
        let Value::Text(file) = self.value_now(&value.code)? else {
            let shown = self.shown(start);
            return self.fail(format!("E1071: Invalid string for :import: {shown}"));
        };
        if file.is_empty() {
            let shown = self.shown(start);
            return self.fail(format!("E1071: Invalid string for :import: {shown}"));
        }
        self.blanks();
        let mut name = None;
        if starts_word(self.rest(), b"as") {
            self.go(2);
            self.blanks();
            let count = word_length(self.rest());
            if count == 0 {
                return self.fail_here("E1047: Syntax error in import: ");
            }
            name = Some(self.rest()[..count].to_vec());
            self.go(count);
        }
        self.ends()?;
        let base = file.rsplit(|b| *b == b'/').next().unwrap_or_default();
        let found = self.editor.imported(&file, late);
        let Some((path, prefix)) = found else {
            return self.fail(format!("E1053: Could not import \"{}\"", shown(&file)));
        };
        let plain = base
            .strip_suffix(b".vim")
            .filter(|name| !name.is_empty() && name.iter().all(is_word));
        let Some(name) = name.or_else(|| plain.map(<[u8]>::to_vec)) else {
            return self.fail(format!(
                "E1257: Imported script must use \"as\" or end in .vim: {}",
                shown(&file)
            ));
        };
        if self.scope.names.borrow().contains_key(&name) {
            return self.fail(format!("E1073: Name already defined: {}", shown(&name)));
        }
        let own = self.scope.script.checked_sub(1);
        if own.and_then(|own| self.editor.scripts.get(own)) == Some(&path) {
            return self.fail("E1088: Script cannot import itself");
        }
        let twice = self.scope.names.borrow().values().any(
            |entry| matches!(entry, Entry::Import(other) if other.file == path && self.scope.new),
        );
        if twice {
            return self.fail(format!(
                "E1262: Cannot import the same script twice: {}",
                shown(&file)
            ));
        }
        let import = Rc::new(Import {
            script: Cell::new(0),
            file: path,
            prefix,
            early: Cell::new(false),
        });
        self.scope.add(&name, Entry::Import(import.clone()));
        if !late {
            let script = self.editor.load_import(&import, self.out)?;
            if self.editor.nine.refused.contains(&script) {
                self.scope.names.borrow_mut().remove(&name);
                return Err(ALREADY);
            }
            let scope = self.editor.nine.scripts.get(&script);
            if scope.is_some_and(|scope| scope.wrong.get()) {
                // The error was said, and what needs that script does not run either.
                return Err(ALREADY);
            }
        }
        Ok(())
    }
}

/// Where a line has its first command.
fn line_start(line: &[u8]) -> usize {
    line.iter()
        .take_while(|b| is_blank(b) || **b == b':')
        .count()
}

impl Editor {
    /// The names of a script by its number. One that nobody asked for is of the older language.
    pub(super) fn names_of(&mut self, script: usize) -> Rc<Scope> {
        let fresh = || {
            Rc::new(Scope {
                script,
                ..Scope::default()
            })
        };
        self.nine
            .scripts
            .entry(script)
            .or_insert_with(fresh)
            .clone()
    }
    /// Find the file that :import names, and what its functions are called from other files if
    /// it is one of autoload.
    fn imported(&mut self, file: &[u8], late: bool) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
        use std::os::unix::ffi::OsStrExt;
        let name = Path::new(std::ffi::OsStr::from_bytes(file));
        let relative = file.starts_with(b"./") || file.starts_with(b"../");
        let folder = if late { "autoload" } else { "import" };
        let path: PathBuf = if relative {
            let here = self.scripts.get(self.script.checked_sub(1)?)?;
            let here = Path::new(std::ffi::OsStr::from_bytes(here));
            let mut path = here.parent()?.to_path_buf();
            for part in name.components() {
                use std::path::Component;
                match part {
                    Component::CurDir => {}
                    Component::ParentDir if path.file_name().is_some() => {
                        path.pop();
                    }
                    part => path.push(part),
                }
            }
            path
        } else if name.is_absolute() {
            name.to_path_buf()
        } else {
            let place = format!("{folder}/{}", String::from_utf8_lossy(file));
            self.files_for(&place, false).into_iter().next()?
        };
        if !path.is_file() {
            return None;
        }
        let prefix = (late && !relative)
            .then(|| prefix_of(path.as_os_str().as_bytes()))
            .flatten();
        Some((path.as_os_str().as_bytes().to_vec(), prefix))
    }
    /// Read the file of an import, if nothing did that before.
    fn load_import(&mut self, import: &Import, out: &mut dyn Write) -> Result<usize> {
        let known = self
            .scripts
            .iter()
            .position(|script| *script == import.file);
        let known =
            known
                .map(|at| at + 1)
                .filter(|script| match self.nine.refused.contains(script) {
                    true => self.is_boxed(),
                    false => self.nine.scripts.contains_key(script),
                });
        let script = match known {
            Some(script) => script,
            None => {
                let mut nobody = io::empty();
                self.source_own(&import.file, &mut Input::typed(&mut nobody), out)?;
                self.number_of_script(&import.file)
            }
        };
        match self.nine.refused.contains(&script) {
            // Who asks again outside gets it.
            true => self.nine.refusals += 1,
            false => import.script.set(script),
        }
        Ok(script)
    }
    /// What a script exports with a name.
    pub(super) fn exported_by(
        &mut self,
        import: &Import,
        name: &[u8],
        out: &mut dyn Write,
    ) -> Result<Entry> {
        let script = match import.script.get() {
            0 => self.load_import(import, out)?,
            script => script,
        };
        let entry = self
            .nine
            .scripts
            .get(&script)
            .and_then(|scope| scope.names.borrow().get(name).cloned());
        let exported = match &entry {
            None => false,
            Some(Entry::Var(var)) => var.exported.get(),
            Some(Entry::Function(def)) => def.exported.get(),
            Some(Entry::Class(_, exported) | Entry::Alias(_, exported)) => *exported,
            Some(Entry::Import(_)) => false,
        };
        let name = shown(name);
        match entry {
            Some(entry) if exported => Ok(entry),
            Some(_) => {
                self.detail = format!("E1049: Item not exported in script: {name}").into_bytes();
                Err(crate::functions::WHOLE)
            }
            None => {
                self.detail = format!("E1048: Item not found in script: {name}").into_bytes();
                Err(crate::functions::WHOLE)
            }
        }
    }

    /// Run a command that is of this language, or that starts it. None if it is another one.
    pub(crate) fn scripted_new<'a>(
        &mut self,
        line: &'a [u8],
        next: &mut Option<&'a [u8]>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Option<Result<()>> {
        let pass = std::mem::take(&mut self.nine.pass);
        if line == b"\x01" {
            *next = None;
            return Some(self.go_on_new(out));
        }
        let blanks = line
            .iter()
            .take_while(|b| is_blank(b) || **b == b':')
            .count();
        let text = &line[blanks..];
        if let Some(scope) = self.nine.active.clone().filter(|_| !pass) {
            *next = None;
            // A range has a colon in front.
            let from = line[..blanks].iter().position(|b| *b == b':');
            return Some(self.run_text(&line[from.unwrap_or(blanks)..], &scope, out));
        }
        let (word, args) = text.split_at(word_length(text));
        if !matches!(
            word.first(),
            Some(b'd' | b'v' | b'i' | b'e' | b'p' | b's' | b't')
        ) || self.skips()
        {
            return None;
        }
        if matches!(
            word,
            b"public" | b"static" | b"this" | b"endclass" | b"endenum" | b"endinterface"
        ) {
            *next = None;
            self.detail = text.to_vec();
            return Some(Err("E476: Invalid command:"));
        }
        let bar = |args: &'a [u8], next: &mut Option<&'a [u8]>| {
            let end = args.iter().position(|b| matches!(b, b'|' | b'\n'));
            *next = end.map(|at| &args[at + 1..]);
            args[..end.unwrap_or(args.len())].trim_ascii()
        };
        if word == b"def" {
            *next = None;
            let name = args.strip_prefix(b"!").unwrap_or(args).trim_ascii_start();
            let own = &name[..word_length(name)];
            if own.first().is_some_and(u8::is_ascii_lowercase)
                && !matches!(name.get(own.len()), Some(b':' | b'#'))
                && !self.speaks_new()
            {
                self.detail = name.to_vec();
                return Some(Err(
                    "E128: Function name must start with a capital or \"s:\":",
                ));
            }
            return Some(match args.contains(&b'(') {
                true => self.define_new(text, input, out),
                false => self.list_functions(args, out),
            });
        }
        if is_command(word, "vim9cmd", 4) && word != b"vim9"
            || word == b"vim9" && args.starts_with(b" ")
        {
            *next = None;
            if args.trim_ascii().is_empty() {
                self.detail = text.trim_ascii().to_vec();
                return Some(Err("E1164: vim9cmd must be followed by a command:"));
            }
            let scope = self.names_of(self.script);
            let before = self.speak(Some(scope.clone()));
            let args = args.trim_ascii_start();
            let result = match args.strip_prefix(b"def") {
                Some([b' ' | b'!', ..]) => self.define_new(args, input, out),
                _ => self.run_text(args, &scope, out),
            };
            self.speak(before);
            return Some(result);
        }
        if is_command(word, "vim9script", 5) {
            *next = None;
            if self.is_boxed() {
                // Measured: a script of this language is not read in the sandbox.
                // One that nothing read before counts as not read then, for who needs it outside.
                let known = self.nine.scripts.get(&self.script);
                if !known.is_some_and(|scope| scope.new) {
                    self.nine.refused.insert(self.script);
                }
                self.nine.refusals += 1;
                self.detail = b"vim9script".to_vec();
                let error = self.caught_error("E48: Not allowed in sandbox:", b"vim9script");
                return Some(Err(error));
            }
            return Some(self.begin_new(args, out));
        }
        if is_command(word, "defcompile", 4) {
            let name = bar(args, next);
            return Some(self.compile_all(name, out));
        }
        if is_command(word, "disassemble", 4) {
            let name = bar(args, next);
            if self.is_boxed() {
                self.detail = text.to_vec();
                return Some(Err("E48: Not allowed in sandbox:"));
            }
            return Some(self.disassemble(name, out));
        }
        if is_command(word, "import", 3) {
            *next = None;
            let scope = self.names_of(self.script);
            let before = self.speak(Some(scope.clone()));
            let result = self.run_text(text, &scope, out);
            self.speak(before);
            return Some(result);
        }
        if word == b"enddef" {
            return Some(Err("E193: :enddef not inside a function"));
        }
        if is_command(word, "export", 3) && word != b"exu" {
            return Some(Err("E1042: Export can only be used in vim9script"));
        }
        None
    }
    /// Run a text as commands of this language.
    /// An error that ended a file of this language, which it said, is one of the command that
    /// read the file too: it ends the loop or the script around that. Measured.
    pub(crate) fn went_well(&self, path: &[u8]) -> Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let file = std::path::absolute(std::ffi::OsStr::from_bytes(path)).unwrap_or_default();
        let known = |script: &Vec<u8>| script[..] == *file.as_os_str().as_bytes();
        let script = self.scripts.iter().position(known).map(|at| at + 1);
        match script.and_then(|script| self.nine.scripts.get(&script)) {
            Some(scope) if scope.new && scope.wrong.get() => Err(ALREADY),
            _ => Ok(()),
        }
    }
    fn run_text(&mut self, text: &[u8], scope: &Rc<Scope>, out: &mut dyn Write) -> Result<()> {
        let row = self.sources.last().map_or(0, |source| source.row);
        let lines: Lines = text
            .split(|b| *b == b'\n')
            .map(|line| (row, line.to_vec()))
            .collect();
        let mut compiler = Compiler::new(self, out, &Rc::new(lines), Place::default(), scope);
        compiler.script(&[]).map(drop)
    }
    /// The value of an expression of this language, and how much of the text is left after it.
    /// With `idle`, it is only read.
    pub(crate) fn value_new(
        &mut self,
        text: &[u8],
        idle: bool,
        out: &mut dyn Write,
    ) -> Result<(Value, usize)> {
        let Some(scope) = self.nine.active.clone() else {
            return Err(crate::script::BAD_INNER);
        };
        let row = self.sources.last().map_or(0, |source| source.row);
        let first = text.split(|b| *b == b'\n').next().unwrap_or_default();
        let lines = Rc::new(vec![(row, first.to_vec())]);
        let mut compiler = Compiler::new(self, out, &lines, Place::default(), &scope);
        compiler.skips = idle;
        compiler.blanks();
        let value = compiler.expression()?;
        let left = text.len() - compiler.at.col.min(first.len());
        let left = if compiler.at.row > 0 {
            text.len() - first.len()
        } else {
            left
        };
        if idle {
            return Ok((Value::Number(0), left));
        }
        Ok((compiler.value_now(&value.code)?, left))
    }
    /// :vim9script: all that comes after it in the file is of this language.
    fn begin_new(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        let fail = |editor: &mut Self, text: String| {
            editor.detail = text.into_bytes();
            Err(crate::functions::WHOLE)
        };
        let in_file = self
            .sources
            .last()
            .is_some_and(|source| !source.function && source.file.is_some());
        if in_file && self.here.is_none() {
            return Err("E1039: \"vim9script\" must be the first command in a script");
        }
        let Some((lines, at)) = self.here.clone().filter(|_| in_file) else {
            return fail(
                self,
                "E1038: \"vim9script\" can only be used in a script".into(),
            );
        };
        let args = args.trim_ascii();
        let args = args
            .split(|b| *b == b'#')
            .next()
            .unwrap_or_default()
            .trim_ascii();
        let keeps = args == b"noclear";
        if !keeps && !args.is_empty() {
            let shown = shown(args);
            return fail(self, format!("E475: Invalid argument: {shown}"));
        }
        // Only comments, and an :if with all that is in it, can come before it.
        let mut depth = 0;
        for (_, line) in &lines[..at] {
            let line = line.trim_ascii_start();
            let word = &line[..word_length(line)];
            match command_named(word) {
                Some("if") => depth += 1,
                Some("endif") => depth -= 1,
                _ if depth > 0 || line.is_empty() || matches!(line[0], b'"' | b'#') => {}
                _ => {
                    let text = "E1039: \"vim9script\" must be the first command in a script";
                    return fail(self, text.into());
                }
            }
        }
        let script = self.script;
        let old = self
            .nine
            .scripts
            .get(&script)
            .filter(|scope| scope.new)
            .cloned();
        let scope = old.unwrap_or_else(|| {
            Rc::new(Scope {
                script,
                new: true,
                ..Scope::default()
            })
        });
        if !keeps {
            self.forget_names(&scope);
        }
        let file = self.sources.last().and_then(|source| source.file.clone());
        scope.prefix.replace(file.as_deref().and_then(prefix_of));
        self.nine.scripts.insert(script, scope.clone());
        self.nine.refused.remove(&script);
        let before = self.speak(Some(scope.clone()));
        let place = Place {
            row: at + 1,
            col: 0,
        };
        let result = Compiler::new(self, out, &lines, place, &scope).script(&[]);
        self.speak(before);
        self.ended = true;
        scope.wrong.set(result.is_err());
        match result {
            Err(ALREADY) => Ok(()),
            result => result.map(drop),
        }
    }
    /// :def in a file of the older language, or typed.
    fn define_new(
        &mut self,
        line: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut lines: Lines = vec![(0, line.to_vec())];
        let mut more = self.following(input);
        let mut depth = 1;
        while depth > 0 {
            let Some((row, line)) = more() else { break };
            let text = line.trim_ascii_start();
            let word = &text[..word_length(text)];
            if word == b"enddef" {
                depth -= 1;
            } else if word == b"def" && text.contains(&b'(') {
                depth += 1;
            }
            lines.push((row, line));
        }
        let scope = self.names_of(self.script);
        let before = self.speak(Some(scope.clone()));
        let mut compiler =
            Compiler::new(self, out, &Rc::new(lines), Place { row: 0, col: 3 }, &scope);
        let result = compiler.def_now();
        self.speak(before);
        result
    }
    /// The functions of a script in the order of its text, for :defcompile.
    fn defs_of(&self, scope: &Scope) -> Vec<Rc<Def>> {
        let mut all = Vec::new();
        for entry in scope.names.borrow().values() {
            match entry {
                Entry::Function(def) => all.push(def.clone()),
                Entry::Class(class, _) => all.extend(defs_of_class(class)),
                _ => {}
            }
        }
        for function in self
            .functions
            .values()
            .filter(|function| function.script == scope.script)
        {
            if let Some(def) = super::def_of(function) {
                if !all.iter().any(|other| Rc::ptr_eq(other, def)) {
                    all.push(def.clone());
                }
            }
        }
        all.sort_by_key(|def| def.head);
        all
    }
    /// :defcompile: make functions ready to run.
    fn compile_all(&mut self, name: &[u8], out: &mut dyn Write) -> Result<()> {
        let scope = self.names_of(self.script);
        let first = &name[..word_length(name)];
        let member = name[first.len()..].strip_prefix(b".");
        let all = match (name, scope.find(first)) {
            (b"", _) => self.defs_of(&scope),
            (_, Some(Entry::Class(class, _))) => {
                let all = defs_of_class(&class);
                match member {
                    Some(member) => match all.iter().find(|def| def.short == member) {
                        Some(def) => vec![def.clone()],
                        None => {
                            let (member, class) = (shown(member), shown(&class.name));
                            self.detail = format!(
                                "E1337: Class variable \"{member}\" not found in class \"{class}\""
                            )
                            .into_bytes();
                            return Err(crate::functions::WHOLE);
                        }
                    },
                    None => all,
                }
            }
            _ => match self.function_named(name, out)? {
                Some(function) => match super::def_of(&function).cloned() {
                    Some(def) => vec![def],
                    None => return self.needs_no_compiling(name, out),
                },
                None => vec![self.def_named(name, out)?],
            },
        };
        let mut result = Ok(());
        for def in all {
            if let State::Made(_) | State::Wrong = &*def.state.borrow() {
                if !name.is_empty() {
                    self.needs_no_compiling(&def.short, out)?;
                }
                continue;
            }
            if let Err(error) = self.make_def(&def, out) {
                result = Err(error);
                if error != ALREADY {
                    break;
                }
            }
        }
        result
    }
    fn needs_no_compiling(&mut self, name: &[u8], out: &mut dyn Write) -> Result<()> {
        let text = [b"Function ", name, b" does not need compiling"].concat();
        self.messages.push(text.clone());
        self.echo(&text, false, out)
    }
    fn function_named(&mut self, name: &[u8], out: &mut dyn Write) -> Result<Option<Rc<Function>>> {
        let whole = self.function_name(name);
        let own = [format!("<SNR>{}_", self.script).as_bytes(), name].concat();
        match self.functions.get(&own).cloned() {
            Some(function) => Ok(Some(function)),
            None => self.find_function(&whole, out),
        }
    }
    /// A function of this language by the name that a command has for it.
    pub(super) fn def_named(&mut self, name: &[u8], out: &mut dyn Write) -> Result<Rc<Def>> {
        let function = self.function_named(name, out)?;
        let def = function
            .as_ref()
            .and_then(|function| super::def_of(function).cloned());
        def.ok_or_else(|| {
            let (error, name) = match function {
                Some(_) => ("E1091: Function is not compiled:", shown(name)),
                None => ("E1061: Cannot find function", shown(name)),
            };
            self.detail = format!("{error} {name}").into_bytes();
            crate::functions::WHOLE
        })
    }
}
/// The functions that a class has itself, and not from the one that it extends.
fn defs_of_class(class: &Rc<super::Class>) -> Vec<Rc<Def>> {
    let mut all = Vec::new();
    for part in [&class.methods, &class.functions, &class.makers] {
        let own = part.borrow();
        let of = |def: &Rc<Def>| def.class.as_ref().is_some_and(|own| Rc::ptr_eq(own, class));
        let own = own.iter().filter(|method| !method.open && of(&method.def));
        all.extend(own.map(|method| method.def.clone()));
    }
    all
}
/// The names of functions of a file of autoload start with this.
fn prefix_of(file: &[u8]) -> Option<Vec<u8>> {
    let folder = b"/autoload/";
    let at = file
        .windows(folder.len())
        .rposition(|part| part == folder)?;
    let name = file[at + folder.len()..].strip_suffix(b".vim")?;
    let mut prefix: Vec<u8> = name
        .iter()
        .map(|b| if *b == b'/' { b'#' } else { *b })
        .collect();
    prefix.push(b'#');
    Some(prefix)
}
