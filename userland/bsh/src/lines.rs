//! Lines: whether one is JavaScript or a command, and what happens then.
use crate::{
    library,
    programs::{Broken, Ended, From, Opened, Order, Stage, To},
    session::Shell,
    text::{from_js, shown, to_js, Bytes},
    words::{self, Around, Command, How, Link, Pipeline, Stop},
};
use bu_diag::file_error;
use bu_glob::Text;
use bu_jobs::{
    limits::{self, Limits, Refused},
    path::{is_executable, Found},
    stack::Count,
    umask,
};
use bu_js::{ErrorKind, JsStr, Ran, Res, Value, Vm};
use bu_sys::shell as sys;
use std::{cell::RefCell, io, os::fd::AsFd};

/// The commands that the shell runs itself.
pub const BUILTINS: [&str; 31] = [
    "alias", "bg", "bind", "cd", "command", "compgen", "complete", "compopt", "dirs", "disown",
    "eval", "exit", "export", "fg", "history", "jobs", "kill", "logout", "popd", "pushd", "pwd",
    "read", "set", "source", "trap", "type", "ulimit", "umask", "unalias", "unset", "wait",
];
/// Those that do nothing to the shell that a second one could not do as well.
const HARMLESS: [&str; 4] = ["history", "jobs", "kill", "pwd"];
/// Words with which a line of JavaScript begins.
pub const KEYWORDS: [&str; 34] = [
    "async", "await", "break", "case", "catch", "class", "const", "continue", "debugger", "delete",
    "do", "else", "false", "finally", "for", "function", "if", "import", "let", "new", "null",
    "return", "static", "super", "switch", "this", "throw", "true", "try", "typeof", "var", "void",
    "while", "with",
];

/// What a line is.
#[derive(Debug, PartialEq)]
pub enum Line {
    Nothing,
    Script,
    Commands(Vec<Pipeline>),
    /// It has signs that only sh knows.
    Sh(Bytes),
    /// `exit`, whose argument is JavaScript.
    Exit(Bytes),
    /// JavaScript of which more has to come.
    Unfinished,
    /// The same for a command, such as one with a here-document.
    Open,
    Wrong(String),
}

impl Around for Shell {
    fn variable(&self, name: &[u8]) -> Option<Bytes> {
        match name {
            b"?" => Some(self.status.get().to_string().into()),
            b"$" => Some(std::process::id().to_string().into()),
            name => Shell::variable(self, name),
        }
    }
    fn home(&self, user: &[u8]) -> Option<Bytes> {
        // The directory here, the one before, or one of `dirs`.
        match user {
            b"+" => return Some(self.directory.borrow().clone()),
            b"-" => return self.before.borrow().clone(),
            [b'0'..=b'9', ..] | [b'+' | b'-', b'0'..=b'9', ..] => {
                let own = Count::new(&[b"+", user].concat()).or_else(|| Count::new(user))?;
                let others = self.directories.borrow();
                return match own.index(others.len() + 1)? {
                    0 => Some(self.directory.borrow().clone()),
                    at => others.get(at - 1).cloned(),
                };
            }
            _ => {}
        }
        Shell::home(self, user)
    }
    fn paths(&self, pattern: &Text) -> Vec<Bytes> {
        match self.noglob.get() {
            true => Vec::new(),
            false => Shell::paths(self, pattern),
        }
    }
}

fn trim(line: &[u8]) -> &[u8] {
    line.trim_ascii()
}
/// A text from its first line on that is not empty and no comment. What is at its end can count, as a
/// blank does after the mark of a here-document.
pub fn without_comments(text: &[u8]) -> &[u8] {
    let mut own = text.trim_ascii_start();
    while own.starts_with(b"#") {
        let end = own.iter().position(|b| *b == b'\n').unwrap_or(own.len());
        own = own[end..].trim_ascii_start();
    }
    own
}
/// The length of the name of a variable in JavaScript at the start of a text.
pub fn name_length(text: &[u8]) -> usize {
    let known = |b: &u8| b.is_ascii_alphanumeric() || b"_$".contains(b) || *b >= 0x80;
    let len = text.iter().position(|b| !known(b)).unwrap_or(text.len());
    if text.first().is_some_and(u8::is_ascii_digit) {
        return 0;
    }
    len
}
/// Whether a text starts with a sign that gives a variable a value.
fn assigns(text: &[u8]) -> bool {
    let signs = b"+-*/%<>&|^?";
    let len = text
        .iter()
        .position(|b| !signs.contains(b))
        .unwrap_or(text.len());
    let known = matches!(
        &text[..len],
        b"" | b"+"
            | b"-"
            | b"*"
            | b"/"
            | b"%"
            | b"**"
            | b"<<"
            | b">>"
            | b">>>"
            | b"&"
            | b"|"
            | b"^"
            | b"&&"
            | b"||"
            | b"??"
    );
    // `a >= b` compares, and so does `a <= b`.
    known && text.get(len) == Some(&b'=')
}

impl Shell {
    fn is_program(&self, name: &[u8]) -> bool {
        match self.find_program(name) {
            Found::Path(own) => is_executable(&own),
            _ => false,
        }
    }
    /// Whether a word is a command of the shell.
    fn is_own(&self, word: &[u8]) -> bool {
        let known = |name: &&str| name.as_bytes() == word;
        BUILTINS.iter().any(|name| known(&name))
            || self.typed.get() && self.aliases.borrow().contains_key(word)
    }

    /// Whether a line is a command, and no JavaScript.
    pub fn is_command(&self, vm: &mut Vm, line: &[u8]) -> bool {
        let line = trim(line);
        let paths = [&b"~/"[..], b"./", b"../", b"\\"];
        if paths.iter().any(|start| line.starts_with(start)) {
            return true;
        }
        let end = |b: &u8| b.is_ascii_whitespace() || b";&|<>()'\"`,".contains(b);
        let word = &line[..line.iter().position(end).unwrap_or(line.len())];
        let next = line.get(word.len()).copied();
        let rest = trim(&line[word.len()..]);
        if line.starts_with(b"/") {
            // Two of them start a comment, although they name a directory too.
            let place = crate::session::path(word);
            let comment = line.starts_with(b"//") || word.contains(&b'*');
            return !comment && place.exists() && !(place.is_dir() && self.reads(vm, line));
        }
        // With a here-document it is no expression, and the next lines are not for this shell.
        let document = line.windows(2).any(|two| two == b"<<") && words::shape(line).document;
        if let Some(own) = line.strip_prefix(b"$") {
            let name = &own[..name_length(own)];
            let known = vm.variable(&String::from_utf8_lossy(&line[..name.len() + 1]));
            let given = |vm: &mut Vm| {
                Shell::variable(self, name).is_some() || self.own_variable(vm, name).is_some()
            };
            // JavaScript never begins with `${`.
            return known.is_none() && (document || own.starts_with(b"{") || given(vm));
        }
        if let Some(quote @ (b'\'' | b'"')) = line.first() {
            // A text with an operator after it is JavaScript.
            let Some(end) = line[1..].iter().position(|b| b == quote) else {
                return false;
            };
            let after = line.get(end + 2);
            let more = after.is_some_and(|b| b" \t".contains(b));
            let name = &line[1..=end];
            let named = *quote == b'"' && name.contains(&b'$');
            return more && (document || !self.reads(vm, line) && (named || self.is_program(name)));
        }
        if word.is_empty() || assigns(rest) {
            return false;
        }
        let calls = matches!(next, Some(b'(' | b'`')) || rest.starts_with(b"(");
        if self.is_own(word) && !calls {
            // A name that a line gave a value is JavaScript, as far as that can read the words
            // after it.
            let alias = self.typed.get() && self.aliases.borrow().contains_key(word);
            return alias || !self.is_defined(vm, word) || !self.reads(vm, line);
        }
        let name = String::from_utf8_lossy(&word[..name_length(word)]).into_owned();
        let whole = name.len() == word.len();
        if whole && KEYWORDS.contains(&&*name) {
            let value = matches!(&*name, "true" | "false");
            return self.is_program(word) && (value && rest.is_empty() || !self.reads(vm, line));
        }
        let program = self.is_program(word);
        let known = if name.is_empty() {
            None
        } else {
            vm.variable(&name)
        };
        if let Some(known) = known {
            // `env` alone is of more use than the text of the function.
            let shown = whole && rest.is_empty() && vm.is_callable(known);
            // `n=7 env` gives a variable of sh a value. A block whose first line JavaScript can read
            // is one of JavaScript with an error, and so is an arrow.
            let rest_of = &line[name.len()..];
            let output = rest_of.starts_with(b"=$(") || rest_of.starts_with(b"=`");
            let first = line.split(|b| *b == b'\n').next().unwrap_or(line);
            let taken = output
                || rest_of.starts_with(b"=")
                    && !rest_of.starts_with(b"==")
                    && !calls
                    && !line.windows(2).any(|two| two == b"=>")
                    && !self.reads(vm, first);
            return (program || taken) && (shown || !self.reads(vm, line));
        }
        if program {
            return !calls;
        }
        // A name that nobody knows is that of a command, as one with words after it is.
        let has_dashes = word.contains(&b'-')
            && word
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(b))
            && word.last() != Some(&b'-');
        has_dashes && !name.is_empty() && !calls
            || !calls && word.contains(&b'=') && !self.reads(vm, line)
            || whole
                && !name.is_empty()
                && (rest.is_empty() && next.is_none()
                    || !calls && document
                    || !self.reads(vm, line))
            || !whole && !name.is_empty() && !rest.is_empty() && !self.reads(vm, line)
    }
    /// Whether a text begins with a command and is no line of JavaScript that could work, although
    /// that can read it, as `cd /tmp && ls` is a division. The result says whether JavaScript has
    /// nothing at all with the name.
    fn begins_command(&self, vm: &mut Vm, text: &[u8]) -> Option<bool> {
        let known = |b: &u8| b.is_ascii_alphanumeric() || b"_-".contains(b);
        let len = text.iter().position(|b| !known(b)).unwrap_or(text.len());
        let (word, after) = text.split_at(len);
        let rest = trim(after);
        let ends = |b: &u8| b.is_ascii_whitespace() || b";&|<>)".contains(b);
        let name = &word[..name_length(word)];
        let keyword = KEYWORDS.iter().any(|own| own.as_bytes() == name);
        let calls = rest.starts_with(b"(") || rest.starts_with(b"`") || assigns(rest);
        if name.is_empty()
            || keyword
            || calls
            || !after.first().is_none_or(ends)
            || self.is_defined(vm, name)
            || !self.is_own(word) && !self.is_program(word)
        {
            return None;
        }
        Some(vm.variable(&String::from_utf8_lossy(name)).is_none())
    }
    /// Whether a line in parentheses is one of commands. JavaScript would find no variable of the
    /// name, or divide a function of the shell by something.
    fn is_list_in_parentheses(&self, vm: &mut Vm, line: &[u8]) -> bool {
        let Some(own) = line.strip_prefix(b"(") else {
            return false;
        };
        // An arrow has its parameters there.
        if own.starts_with(b"(") || own.windows(2).any(|two| two == b"=>") {
            return false;
        }
        let own = own.trim_ascii_start();
        let Some(new) = self.begins_command(vm, own) else {
            return false;
        };
        let len = own.iter().position(u8::is_ascii_whitespace);
        let glued = len.is_some_and(|len| {
            let rest = own[len..].trim_ascii_start();
            matches!(rest, [b'/' | b'-', b, ..] if !b.is_ascii_whitespace())
        });
        let later = |sign: &[u8]| {
            let ends = own.windows(2).enumerate().filter(|(_, two)| *two == sign);
            ends.map(|(at, _)| own[at + 2..].trim_ascii_start())
                .collect::<Vec<_>>()
        };
        new || glued
            || [later(b"&&"), later(b"||")]
                .concat()
                .into_iter()
                .any(|own| self.begins_command(vm, own) == Some(true))
    }
    /// Whether a text is a script, or the start of one.
    fn reads(&self, vm: &mut Vm, line: &[u8]) -> bool {
        vm.check_line(to_js(line))
            .map_or_else(|fault| fault.unfinished, |()| true)
    }

    /// See what a line is.
    pub fn read_line(&self, vm: &mut Vm, line: &[u8]) -> Line {
        let own = without_comments(line);
        if own.is_empty() {
            return Line::Nothing;
        }
        let name = own
            .iter()
            .position(|b| b" \t;".contains(b))
            .unwrap_or(own.len());
        if matches!(&own[..name], b"exit" | b"logout") {
            let rest = trim(&own[name..]);
            let rest = rest.strip_suffix(b";").map_or(rest, trim);
            if !assigns(rest) && !words::exit_needs_shell(rest) {
                return Line::Exit(rest.to_vec());
            }
        }
        if self.is_list_in_parentheses(vm, own) {
            if self.shape(vm, own).open {
                return Line::Open;
            }
            if self.sh_reads(own) {
                return Line::Sh(own.to_vec());
            }
        }
        if !self.is_command(vm, own) {
            return match vm.check_line(to_js(own)) {
                Err(fault) if fault.unfinished => Line::Unfinished,
                Err(_) => self.read_sh(vm, own),
                Ok(()) => Line::Script,
            };
        }
        let alias = |name: &[u8]| {
            let own = self.aliases.borrow().get(name).cloned();
            own.filter(|_| self.typed.get())
        };
        let engine = RefCell::new(vm);
        let script = |text: &[u8]| self.expression(&mut engine.borrow_mut(), text);
        match words::parse_lines(own, &alias, &script) {
            Ok(list) if list.is_empty() => Line::Nothing,
            Ok(list) => Line::Commands(list),
            Err(Stop::Unfinished) => Line::Open,
            Err(Stop::Shell(_)) => {
                let changes = |name: &[u8]| {
                    let own = |known: &&str| known.as_bytes() == name;
                    BUILTINS.iter().any(|name| own(&name))
                        && !HARMLESS.iter().any(|name| own(&name))
                };
                let runs = |name: &[u8]| {
                    self.is_own(name) || !words::is_of_shell(name) && self.is_program(name)
                };
                if let Some(list) = words::parse_own(own, &alias, &changes, &runs, &script) {
                    if let Some(part) = words::loses(&list) {
                        return Line::Wrong(format!(
                            "{} would set the variable only for itself, and not for the rest of \
                             this line: set it in a line before, with export or let",
                            shown(part)
                        ));
                    }
                    return Line::Commands(list);
                }
                let end = |b: &u8| b.is_ascii_whitespace() || b";&|<>()'\"`$\\".contains(b);
                let len = own.iter().position(end).unwrap_or(own.len());
                let text = match alias(&own[..len]) {
                    Some(value) => [&value, &own[len..]].concat(),
                    None => own.to_vec(),
                };
                match self.shape(&mut engine.borrow_mut(), &text).open {
                    true => Line::Open,
                    false => Line::Sh(text),
                }
            }
            Err(Stop::Wrong(message)) => Line::Wrong(message),
        }
    }

    /// What a text of sh looks like that can have values of JavaScript.
    fn shape(&self, vm: &mut Vm, text: &[u8]) -> words::Shape {
        words::look(text, &mut |own| self.expression(vm, own))
    }

    /// See what a text is that JavaScript cannot read, and that begins with no command.
    fn read_sh(&self, vm: &mut Vm, text: &[u8]) -> Line {
        let shape = self.shape(vm, text);
        let denied = text.strip_prefix(b"! ").map(<[u8]>::trim_ascii_start);
        let test = denied.unwrap_or(text).starts_with(b"[[ ");
        // An arrow is one of JavaScript with an error, and never two redirections.
        let arrow = text.windows(2).any(|two| two == b"=>");
        let denies = denied.is_some_and(|own| self.begins_block_of_sh(own));
        let other = test || !arrow && (denies || words::is_of_sh(text));
        if other && shape.open {
            return Line::Open;
        }
        if test && !matches!(self.find_program(b"bash"), Found::Path(_)) {
            // Any other sh could take a > in it for a redirection, and empty a file.
            return Line::Wrong("[[ is for bash, which is not in PATH".into());
        }
        let block =
            matches!(text.first(), Some(b'{' | b'(')) && !arrow && self.begins_block_of_sh(text);
        if (other || block) && !shape.open && self.sh_reads(text) {
            return Line::Sh(text.to_vec());
        }
        match shape.document || words::begins_sh(text) {
            // None of the lines that belong to a command of sh is one of its own.
            true if shape.open => Line::Open,
            true if !words::defines(text) => Line::Sh(text.to_vec()),
            // The lines of a block that nobody can read are no commands of their own. Somebody who
            // types sees the error before the next line, so there sh has a say in where it ends
            // only if it begins like one of sh.
            _ if matches!(text.first(), Some(b'{' | b'('))
                && (words::is_in_brackets(text)
                    || shape.open
                        && (!self.interactive.get() || self.begins_block_of_sh(text))) =>
            {
                Line::Unfinished
            }
            // The same for a block of JavaScript with an error in it.
            _ if !self.interactive.get() && words::is_open_script(text) => Line::Unfinished,
            // The error comes from the run, with its place.
            _ => Line::Script,
        }
    }

    /// The first words of a command that has another shell run a line: bash, because people type
    /// what that takes, or sh if there is no bash.
    pub fn other_shell(&self) -> Vec<Bytes> {
        match self.find_program(b"bash") {
            // It reads ~/.bashrc for a line that sshd gives it, unless told not to.
            Found::Path(bash) => vec![bash, b"--norc".to_vec()],
            _ => vec![b"/bin/sh".to_vec()],
        }
    }
    /// The words that have that shell run a script with the settings of `set`.
    pub fn words_for_sh(&self, script: Bytes) -> Vec<Bytes> {
        let mut words = self.other_shell();
        words.extend(self.noglob.get().then(|| b"-f".to_vec()));
        words.extend([b"-c".to_vec(), script]);
        words
    }
    /// What gives a text of sh the `$?` from here, if it asks for that.
    pub fn status_for_sh(&self, text: &[u8]) -> Bytes {
        let asks = [&b"$?"[..], b"${?"];
        let asks = asks
            .iter()
            .any(|own| text.windows(own.len()).any(|at| at == *own));
        match self.status.get() {
            status if asks && status != 0 => format!("(exit {status}) 2>/dev/null; ").into(),
            _ => Bytes::new(),
        }
    }
    /// Whether that shell can read a text. It runs none of it.
    fn sh_reads(&self, text: &[u8]) -> bool {
        let mut words = self.other_shell();
        words.extend([b"-n", b"-c", text].map(<[u8]>::to_vec));
        let mut order = Order::new(vec![Stage::new(words)]);
        (order.input, order.output, order.errors) = (From::Null, To::Null, To::Null);
        let ended = self.run_to_end(order);
        matches!(ended, Ok(Some(ended)) if ended.status == 0)
    }

    /// Whether the first word in a block is a command, or begins one of sh.
    fn begins_block_of_sh(&self, text: &[u8]) -> bool {
        let skipped = |b: &u8| b"({;".contains(b) || b.is_ascii_whitespace();
        let start = text.iter().position(|b| !skipped(b)).unwrap_or(text.len());
        let own = &text[start..];
        let end = |b: &u8| b.is_ascii_whitespace() || b";&|<>()'\"`,".contains(b);
        let word = &own[..own.iter().position(end).unwrap_or(own.len())];
        let rest = trim(&own[word.len()..]);
        words::begins_sh(own)
            || !word.is_empty()
                && !rest.starts_with(b"(")
                && !assigns(rest)
                && (matches!(word, b"true" | b"false")
                    || !KEYWORDS.iter().any(|known| known.as_bytes() == word))
                && (self.is_own(word) || self.is_program(word))
    }

    /// Whether `!` in a line that somebody typed stands for one of the history. In JavaScript it
    /// denies a value.
    pub fn recalls(&self, vm: &mut Vm, line: &[u8]) -> bool {
        if line.starts_with(b"^") {
            return true;
        }
        let own = trim(line);
        if !own.starts_with(b"!") {
            return own.contains(&b'!')
                && matches!(
                    self.read_line(vm, line),
                    Line::Commands(_) | Line::Sh(_) | Line::Open | Line::Wrong(_)
                );
        }
        let start = own.iter().position(|b| *b != b'!').unwrap_or(own.len());
        let own = &own[start..];
        let name = &own[..name_length(own)];
        let Some(first) = own.first() else {
            return true;
        };
        if !name.is_empty() {
            let text = String::from_utf8_lossy(name);
            let known = vm.variable(&text);
            // To deny a function of the shell is of no use, so `!cd` is a command.
            let given = self.given.borrow();
            let ours = given.get(&*text).map(|own| vm.kept(own));
            let calls = known.is_some_and(|v| vm.is_callable(v));
            let ours = name.len() == own.len() && calls && known == ours;
            drop(given);
            let known = known.is_some() || KEYWORDS.contains(&&*text);
            return ours || !known || !self.reads(vm, line);
        }
        first.is_ascii_digit() || b"-?#^*:%".contains(first)
    }

    /// Run a line. The value is that of JavaScript, if it was that.
    pub fn run_line(&self, vm: &mut Vm, name: &str, line: &[u8]) -> Res<Option<Value>> {
        match self.read_line(vm, line) {
            Line::Nothing => Ok(None),
            Line::Script | Line::Unfinished => {
                let own = without_comments(line);
                // An error names the line of the input.
                let mut before = vec![b'\n'; self.above.get()];
                let skipped = line[..line.len() - own.len()].iter();
                before.extend(skipped.map(|b| if *b == b'\n' { b'\n' } else { b' ' }));
                let mut text = to_js(&[&before[..], own].concat());
                if own.starts_with(b"{") {
                    // An object, and no block.
                    let own = to_js(&[b"(", trim(own), b"\n)"].concat());
                    if vm.check_line(own.clone()).is_ok() {
                        text = own;
                    }
                }
                let value = self.evaluate(vm, name, text, true)?;
                self.status.set(0);
                Ok(Some(value))
            }
            Line::Exit(text) => {
                let status = self.exit_status(vm, &text)?;
                self.leaving.set(Some(status));
                Err(Value::Empty)
            }
            Line::Commands(list) => {
                for pipeline in list {
                    let failed = self.status.get() != 0;
                    let skip = pipeline.link == Link::And && failed
                        || pipeline.link == Link::Or && !failed;
                    if !skip {
                        self.run_pipeline(vm, pipeline, without_comments(line))?;
                        self.run_traps(vm)?;
                    }
                }
                Ok(None)
            }
            Line::Sh(line) => {
                let behind = words::stays_behind(&line);
                let mut own = self.fill_sh(vm, behind.unwrap_or(&line))?;
                let trace: &[u8] = if self.xtrace.get() { b"set -x; " } else { b"" };
                let status = self.status_for_sh(&own.text);
                let script = [&own.start()[..], trace, &status, &own.text].concat();
                let mut order = Order::new(vec![Stage::new(self.words_for_sh(script))]);
                own.send(&mut order);
                order.text = trim(&line).to_vec();
                match behind {
                    Some(_) => self.run_behind(order),
                    None => self.run_order(order)?,
                }
                self.run_traps(vm)?;
                Ok(None)
            }
            Line::Wrong(message) => {
                self.complain(&message);
                self.status.set(2);
                Ok(None)
            }
            Line::Open => {
                let end = "the end of a quote, of a here-document, or of a command";
                self.complain(&format!("nothing runs, because {end} is missing"));
                self.status.set(2);
                Ok(None)
            }
        }
    }
    /// The status that the argument of a typed `exit` gives.
    pub fn exit_status(&self, vm: &mut Vm, text: &[u8]) -> Res<i32> {
        let v = match text {
            b"" | b"$?" => return Ok(self.status.get()),
            text => self.evaluate(vm, "exit", to_js(text), true)?,
        };
        if v.is_undefined() {
            return Ok(self.status.get());
        }
        let n = vm.to_number(v)?;
        if !n.is_finite() {
            return vm.type_error("the exit status has to be a number");
        }
        Ok(n.rem_euclid(256.0) as i32)
    }

    /// Run a script to its end, with all that it awaits outside its functions.
    pub fn evaluate(&self, vm: &mut Vm, name: &str, text: JsStr, again: bool) -> Res {
        let promise = match vm.start(name, text, again)? {
            Ran::Done(v) => return Ok(v),
            Ran::Waits(promise) => promise,
        };
        self.finish_promise(vm, promise)
    }
    /// Wait for a promise, and give what it has then.
    pub fn finish_promise(&self, vm: &mut Vm, promise: bu_js::ObjId) -> Res {
        // Whoever called has the error.
        vm.handle_promise(promise);
        let handle = vm.keep(promise.into());
        let done = self.drive(vm, Some(promise));
        vm.release(handle);
        done?;
        match vm.promise_result(promise) {
            Some(result) => result,
            None => vm.throw(
                ErrorKind::Error,
                "await waits for a promise that nothing can settle",
            ),
        }
    }

    // Commands.

    /// Why a pipeline cannot run, if its first command is this one of the shell. It would change this
    /// shell, and not one beside it as in sh.
    fn refuses(&self, name: &str, own: &Pipeline) -> Option<String> {
        if own.background {
            let why = "a command of the shell cannot run in the background";
            return Some(format!("{name}: {why}"));
        }
        if own.commands.len() < 2 {
            return None;
        }
        let words = &own.commands[0].words;
        let args = words.iter().flat_map(|word| word.expand(self));
        let args: Vec<_> = args.skip(1).collect();
        let tells = match name {
            "alias" | "export" | "history" | "jobs" | "pwd" => true,
            "trap" => crate::traps::only_shows(&args),
            "ulimit" => limits::only_shows(&args),
            "bind" | "compgen" | "complete" | "compopt" => crate::rules::only_shows(name, &args),
            "command" | "dirs" | "set" | "type" => crate::own::only_shows(name, &args),
            "umask" => {
                let option = |word: &&Bytes| word.starts_with(b"-") && *word != b"--";
                args.iter().skip_while(option).all(|word| word == b"--")
            }
            _ => false,
        };
        // Here the arguments say whether it can be there, so all of them have to be known.
        let asks = matches!(
            name,
            "bind" | "complete" | "dirs" | "set" | "trap" | "ulimit" | "umask"
        );
        let why = if asks && words.iter().any(words::Word::has_output) {
            "in a pipeline, sh cannot give its arguments"
        } else if tells {
            return None;
        } else {
            "this command of the shell cannot be in a pipeline"
        };
        Some(format!("{name}: {why}"))
    }

    fn run_pipeline(&self, vm: &mut Vm, mut own: Pipeline, line: &[u8]) -> Res<()> {
        let failed = |message: String| {
            self.complain(&message);
            self.status.set(1);
        };
        own.commands.iter_mut().for_each(crate::own::unwrap);
        self.fill(vm, &mut own)?;
        let first = |own: &Pipeline| own.commands.first().and_then(|own| self.runs_here(own));
        // Before sh runs a part such as `$(date)`, and before a file is opened, which can empty it.
        // A name that such a part gives is one of a program here, so nothing is refused later.
        let joined = own.background || own.commands.len() > 1;
        let known = first(&own).filter(|_| joined);
        if let Some(message) = known.as_ref().and_then(|name| self.refuses(name, &own)) {
            return Ok(failed(message));
        }
        let Some(own) = self.prepare(vm, own)? else {
            return Ok(());
        };
        let here = if joined { known } else { first(&own) };
        let background = own.background;
        let text = line.get(own.place).unwrap_or(line).to_vec();
        let mut stages = match stages(self, own.commands) {
            Ok(stages) => stages,
            Err(message) => return Ok(failed(message)),
        };
        if stages.iter().any(|stage| stage.words.is_empty()) {
            // Variables without a value were all of it.
            self.status.set(0);
            return Ok(());
        }
        for stage in &stages {
            self.trace(&stage.words);
        }
        let mut input = From::Same;
        if here.is_some() {
            let stage = stages.remove(0);
            // What goes into the pipe waits here, because the next program has not started.
            let (passes, errors) = match stages.is_empty() {
                true => (false, false),
                false => (goes_on(&stage.files, 1), goes_on(&stage.files, 2)),
            };
            let result = self.with_files(&stage.files, || -> Res<_> {
                self.caught.replace(errors.then(Bytes::new));
                let mut passed = Bytes::new();
                let result = self.builtin(vm, &stage.words).map(|(out, status)| {
                    if passes {
                        passed = out;
                    } else if stage.files.is_empty() {
                        self.write(&out);
                    } else if let Err(error) = crate::session::write_all(1, &out) {
                        self.complain(&format!("write error: {}", file_error(&error)));
                        return 1;
                    }
                    status
                });
                let caught = self.caught.take().unwrap_or_default();
                Ok(([caught, passed].concat(), result?))
            });
            let (out, status) = match result {
                Ok(result) => result?,
                Err(error) => return Ok(failed(file_error(&error))),
            };
            if stages.is_empty() {
                self.status.set(status);
                return Ok(());
            }
            input = From::Text(out);
        }
        let mut order = Order::new(stages);
        order.input = input;
        order.text = text;
        if background {
            self.run_behind(order);
            return Ok(());
        }
        self.run_order(order)
    }
    /// Run programs in the background.
    fn run_behind(&self, mut order: Order) {
        order.front = false;
        order.background = true;
        let status = match self.start(order) {
            Ok(run) => {
                self.tell_of(&run);
                0
            }
            Err(message) => {
                self.complain(&message);
                1
            }
        };
        self.status.set(status);
    }
    /// Run programs that have the terminal, and take their status.
    fn run_order(&self, order: Order) -> Res<()> {
        if let Some(ended) = self.run_to_end(order)? {
            self.status.set(ended.status);
        }
        Ok(())
    }
    /// The same with what they wrote for the shell. Nothing comes if they could not start.
    pub fn run_to_end(&self, order: Order) -> Res<Option<Ended>> {
        let run = match self.start(order) {
            Ok(run) => run,
            Err(message) => {
                self.complain(&message);
                self.status.set(1);
                return Ok(None);
            }
        };
        if let Err(broken) = self.wait_for(&run) {
            self.broken.set(Some(broken));
            // One that still runs has to end with the shell.
            if broken == Broken::Interrupted && run.is_done() {
                self.forget(&run);
            }
            return Err(Value::Empty);
        }
        let ended = run.ended.borrow().clone().unwrap_or_default();
        if let (Some(signal), true) = (ended.signal, self.interactive.get()) {
            // Nobody sees otherwise why it is over.
            let state = self.state(&run);
            if !matches!(signal, "SIGINT" | "SIGPIPE") {
                self.error_text(format!("{}\n", state.text()).as_bytes());
            }
        }
        self.forget(&run);
        Ok(Some(ended))
    }
    /// The name of a command that the shell runs itself, if this is one.
    fn runs_here(&self, command: &Command) -> Option<String> {
        let mut words = command.words.iter().flat_map(|word| word.expand(self));
        let first = words.next()?;
        let name = BUILTINS.iter().find(|name| name.as_bytes() == first)?;
        let own = match *name {
            // Without a job, the program does it.
            "kill" => words.any(|word| word.starts_with(b"%")),
            "pwd" => words.next().is_none(),
            _ => true,
        };
        own.then(|| (*name).to_owned())
    }

    /// Run a command of the shell itself. The result is its output and its status.
    fn builtin(&self, vm: &mut Vm, words: &[Bytes]) -> Res<(Bytes, i32)> {
        let name = String::from_utf8_lossy(&words[0]).into_owned();
        let mut args = words[1..].to_vec();
        let wrong = |message: String| {
            self.complain(&format!("{name}: {message}"));
            Ok((Bytes::new(), 1))
        };
        // The others read what they know themselves.
        let known: Option<&[&[u8]]> = match &*name {
            "bind" | "command" | "compgen" | "complete" | "compopt" | "dirs" | "disown"
            | "eval" | "exit" | "kill" | "logout" | "popd" | "pushd" | "read" | "set" | "trap"
            | "type" | "ulimit" | "umask" => None,
            "history" => Some(&[b"-c"]),
            "jobs" => Some(&[b"-l", b"-p"]),
            "unalias" => Some(&[b"-a"]),
            "unset" => Some(&[b"-v"]),
            _ => Some(&[]),
        };
        if let (Some(known), Some(first)) = (known, args.first()) {
            if first == b"--" {
                args.remove(0);
            } else if first.len() > 1 && first.starts_with(b"-") && !known.contains(&&first[..]) {
                return wrong(format!("there is no option {}", shown(first)));
            }
        }
        let first = args.first().map(|own| &own[..]);
        let mut out = Bytes::new();
        let mut status = 0;
        match &*name {
            "cd" => {
                let to = match &args[..] {
                    [] => None,
                    [to] => Some(&to[..]),
                    _ => return wrong("too many arguments".into()),
                };
                match self.go_to(to) {
                    Ok(true) => out = [&self.directory.borrow()[..], b"\n"].concat(),
                    Ok(false) => {}
                    Err(message) => return wrong(message),
                }
            }
            "pwd" => out = [&self.directory.borrow()[..], b"\n"].concat(),
            "alias" => {
                if args.is_empty() {
                    for (name, value) in &*self.aliases.borrow() {
                        out.extend(alias_line(name, value));
                    }
                }
                for arg in &args {
                    let at = arg.iter().position(|b| *b == b'=');
                    if let Some(at) = at {
                        if let Err(message) = self.set_alias(&arg[..at], arg[at + 1..].to_vec()) {
                            return wrong(message);
                        }
                    } else if let Some(value) = self.aliases.borrow().get(arg) {
                        out.extend(alias_line(arg, value));
                    } else {
                        self.complain(&format!("alias: {}: not found", shown(arg)));
                        status = 1;
                    }
                }
            }
            "unalias" => {
                if args.is_empty() {
                    return wrong("name an alias".into());
                }
                for arg in &args {
                    if arg == b"-a" {
                        self.aliases.borrow_mut().clear();
                    } else if self.aliases.borrow_mut().remove(arg).is_none() {
                        self.complain(&format!("unalias: {}: not found", shown(arg)));
                        status = 1;
                    }
                }
            }
            "export" => {
                for arg in &args {
                    // Each variable is one that programs get.
                    let at = arg.iter().position(|b| *b == b'=').unwrap_or(arg.len());
                    if !words::is_name(&arg[..at]) {
                        return wrong(format!("'{}' is no name of a variable", shown(arg)));
                    }
                    if at < arg.len() {
                        self.variables
                            .borrow_mut()
                            .set(&arg[..at], Some(&arg[at + 1..]));
                    }
                }
                if args.is_empty() {
                    for (name, value) in self.variables.borrow().iter() {
                        out.extend([name, &b"="[..], value, b"\n"].concat());
                    }
                }
            }
            "unset" => {
                for arg in args.iter().filter(|arg| *arg != b"-v") {
                    self.variables.borrow_mut().set(arg, None);
                }
            }
            "source" => {
                let Some(file) = first else {
                    return wrong("name a file".into());
                };
                let bytes = match std::fs::read(crate::session::path(file)) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        return wrong(format!("{}: {}", shown(file), file_error(&error)));
                    }
                };
                self.remember_place(file);
                let typed = self.typed.replace(false);
                let result = self.evaluate(vm, &shown(file), library::script(&bytes), true);
                self.typed.set(typed);
                result?;
            }
            "history" => match first {
                Some(b"-c") => {
                    if let Err(message) = self.clear_history() {
                        return wrong(message);
                    }
                }
                first => {
                    let past = self.history.borrow();
                    let count = match first {
                        None => past.len(),
                        Some(text) => match String::from_utf8_lossy(text).parse() {
                            Ok(count) => count,
                            Err(_) => return wrong(format!("{}: a number is needed", shown(text))),
                        },
                    };
                    let skip = past.len().saturating_sub(count);
                    for (i, own) in past.iter().enumerate().skip(skip) {
                        out.extend(format!("{:5}  ", i + past.base()).as_bytes());
                        out.extend(&own.text);
                        out.push(b'\n');
                    }
                }
            },
            "jobs" => {
                let is_option = |arg: &&Bytes| matches!(&arg[..], b"-l" | b"-p");
                let options = args.iter().take_while(is_option).count();
                let how = options.checked_sub(1).map(|last| &args[last][..]);
                let mut chosen = Vec::new();
                for arg in &args[options..] {
                    match self.find_job(arg) {
                        Ok(run) => chosen.push(run),
                        Err(message) => return wrong(message),
                    }
                }
                self.look();
                if args.len() == options {
                    chosen = self.runs.borrow().clone();
                }
                for run in chosen.iter().filter(|run| run.number.get() != 0) {
                    if how == Some(b"-p") {
                        let first = self.with_job(run, |job| job.first());
                        out.extend(format!("{}\n", first.unwrap_or(run.pid)).as_bytes());
                        continue;
                    }
                    let jobs = self.jobs.borrow();
                    let job = jobs
                        .index(run.number.get())
                        .and_then(|at| jobs.list.get(at));
                    out.extend(
                        job.map(|job| jobs.line(job, how.is_some()))
                            .unwrap_or_default(),
                    );
                    drop(jobs);
                    self.with_job(run, |job| job.changed = false);
                    if run.is_done() && run.promise.borrow().is_none() {
                        self.forget(run);
                    }
                }
            }
            "fg" | "bg" => {
                let run = match self.find_job(first.unwrap_or(b"%+")) {
                    Ok(run) => run,
                    Err(message) => return wrong(message),
                };
                if !self.control.get() {
                    return wrong("there is no job control".into());
                }
                match self.go_on(&run, name == "fg") {
                    Ok(ended) => status = ended.unwrap_or(0),
                    Err(broken) => {
                        self.broken.set(Some(broken));
                        return Err(Value::Empty);
                    }
                }
                if run.is_done() && run.promise.borrow().is_some() {
                    library::settle(self, vm, &run);
                }
            }
            "wait" => {
                // The programs, or the status of those that are over, as the arguments name them.
                let mut runs = Vec::new();
                for arg in &args {
                    // A program that did not start has the number 0.
                    let pid = String::from_utf8_lossy(arg).parse().ok();
                    let pid = pid.filter(|pid: &i32| *pid != 0);
                    if let Some(past) = pid.and_then(|pid| self.past_status(pid)) {
                        runs.push(Err(past));
                        continue;
                    }
                    let own = self
                        .runs
                        .borrow()
                        .iter()
                        .find(|run| pid == Some(run.pid))
                        .cloned();
                    match own.map_or_else(|| self.find_job(arg), Ok) {
                        Ok(run) => runs.push(Ok(run)),
                        Err(message) => return wrong(message),
                    }
                }
                if args.is_empty() {
                    let all = self.runs.borrow();
                    let behind = |run: &&std::rc::Rc<crate::programs::Run>| {
                        run.background || run.number.get() != 0
                    };
                    runs.extend(all.iter().filter(behind).cloned().map(Ok));
                }
                for run in runs {
                    let run = match run {
                        Ok(run) => run,
                        Err(past) => {
                            status = past;
                            continue;
                        }
                    };
                    match self.wait_quietly(&run) {
                        // The trap runs after this.
                        Ok(Some(signal)) => return Ok((out, 128 + signal)),
                        Ok(None) => {}
                        Err(broken) => {
                            self.broken.set(Some(broken));
                            return Err(Value::Empty);
                        }
                    }
                    // One that is stopped stays in the list.
                    status = self.status_now(&run);
                    if run.is_done() && run.promise.borrow().is_none() {
                        self.forget(&run);
                    }
                }
                if args.is_empty() {
                    status = 0;
                }
            }
            "bind" | "compgen" | "complete" | "compopt" => {
                return crate::rules::command(self, vm, &name, &args);
            }
            "command" | "dirs" | "disown" | "eval" | "popd" | "pushd" | "read" | "set" | "type" => {
                return crate::own::command(self, vm, &name, &args);
            }
            "trap" => match self.trap_command(vm, &args) {
                Ok(text) => out = text,
                Err(message) => return wrong(message),
            },
            "umask" => {
                let known = |arg: &&Bytes| matches!(&arg[..], b"-S" | b"-p" | b"-pS" | b"-Sp");
                let options: Vec<_> = args.iter().take_while(known).collect();
                let has = |letter: u8| options.iter().any(|arg| arg.contains(&letter));
                let rest = &args[options.len()..];
                let rest = match rest {
                    [mark, rest @ ..] if mark == b"--" => rest,
                    [mark, ..] if mark.starts_with(b"-") => {
                        return wrong(format!("there is no option {}", shown(mark)));
                    }
                    _ => rest,
                };
                match rest {
                    [] => {
                        let mask = umask::current();
                        let start = match (has(b'p'), has(b'S')) {
                            (true, true) => "umask -S ",
                            (true, false) => "umask ",
                            _ => "",
                        };
                        out = match has(b'S') {
                            true => format!("{start}{}\n", umask::symbolic(mask)),
                            false => format!("{start}{mask:04o}\n"),
                        }
                        .into();
                    }
                    [mode] => {
                        if let Err(message) = umask::set(mode) {
                            return wrong(shown(&message));
                        }
                        if has(b'S') {
                            out = format!("{}\n", umask::symbolic(umask::current())).into();
                        }
                    }
                    _ => return wrong("too many arguments".into()),
                }
            }
            "ulimit" => match limits::ulimit(&args, BLOCK, &Own) {
                Ok(text) => out = text.into(),
                Err(refused) => return wrong(why_refused(&refused)),
            },
            "exit" | "logout" => {
                let text = args.join(&b' ');
                let own = self.exit_status(vm, &text)?;
                self.leaving.set(Some(own));
                return Err(Value::Empty);
            }
            "kill" => {
                let mut args = &args[..];
                let mut signal = bu_sys::signal::SIGTERM;
                let chosen = match args {
                    [mark, name, rest @ ..] if mark == b"-s" || mark == b"-n" => Some((name, rest)),
                    [name, rest @ ..] if name.starts_with(b"-") && name != b"--" => {
                        Some((name, rest))
                    }
                    _ => None,
                };
                if let Some((name, rest)) = chosen {
                    let name = String::from_utf8_lossy(name.strip_prefix(b"-").unwrap_or(name));
                    match library::signal_number(&name) {
                        Some(number) => signal = number,
                        None => return wrong(format!("there is no signal {name}")),
                    }
                    args = rest;
                }
                for arg in args.iter().filter(|arg| *arg != b"--") {
                    let sent = if arg.starts_with(b"%") {
                        match self.find_job(arg) {
                            Ok(run) => self.signal(&run, signal),
                            Err(message) => return wrong(message),
                        }
                    } else {
                        match String::from_utf8_lossy(arg).parse() {
                            Ok(pid) => bu_sys::signal::kill(pid, signal),
                            Err(_) => return wrong(format!("{}: a number is needed", shown(arg))),
                        }
                    };
                    if let Err(error) = sent {
                        self.complain(&format!("kill: {}: {}", shown(arg), file_error(&error)));
                        status = 1;
                    }
                }
            }
            _ => {}
        }
        Ok((out, status))
    }

    /// What is left to say after a line: errors, and the status that goes with keys. The value
    /// comes back if there is one.
    pub fn conclude(&self, vm: &mut Vm, result: Res<Option<Value>>) -> Option<Value> {
        vm.forget_unset();
        match result {
            Ok(value) => value,
            Err(Value::Empty) => {
                let broken = self.broken.take().unwrap_or(Broken::Interrupted);
                if self.leaving.get().is_none() {
                    self.status.set(Self::broken_status(broken));
                    self.interrupted.set(broken == Broken::Interrupted);
                }
                None
            }
            Err(error) => {
                self.report(vm, error);
                self.status.set(1);
                None
            }
        }
    }
}

/// Whether a descriptor of the first program of a pipeline is the pipe, after its redirections.
fn goes_on(files: &[(i32, Opened)], fd: i32) -> bool {
    match files.iter().rposition(|(own, _)| *own == fd) {
        None => fd == 1,
        Some(at) => match files[at].1 {
            Opened::File(_) | Opened::Later(..) => false,
            Opened::Same(of) => goes_on(&files[..at], of),
        },
    }
}

/// A text as one word of a command line.
pub fn in_quotes(text: &[u8]) -> Bytes {
    let parts: Vec<_> = text.split(|b| *b == b'\'').collect();
    [b"'", &parts.join(&b"'\\''"[..])[..], b"'"].concat()
}
fn alias_line(name: &[u8], value: &[u8]) -> Bytes {
    [b"alias ", name, b"=", &in_quotes(value)[..], b"\n"].concat()
}

/// The bytes in a block of `ulimit -c` and `ulimit -f`, as in bash.
pub const BLOCK: u64 = 1024;
/// The limits of this process.
pub struct Own;
impl Limits for Own {
    fn get(&self, which: sys::Limit) -> io::Result<[Option<u64>; 2]> {
        sys::limit(which)
    }
    fn set(&self, which: sys::Limit, next: [Option<u64>; 2]) -> io::Result<()> {
        sys::set_limit(which, next)
    }
}
pub fn why_refused(refused: &Refused) -> String {
    match refused {
        Refused::Option(letter) => format!("there is no option -{}", shown(&[*letter])),
        Refused::About(subject, reason) => format!("{}: {reason}", shown(subject)),
    }
}

/// The programs of a pipeline, with their words and files.
pub fn stages(shell: &Shell, commands: Vec<Command>) -> Result<Vec<Stage>, String> {
    let mut out = Vec::new();
    // A file must not lie at a number that another one gets, or that a copy names.
    let mut all = commands.iter().flat_map(|command| &command.redirects);
    let high = all.any(|own| own.fd > 2 || matches!(own.how, How::Same(from) if from > 2));
    for command in commands {
        let words = command
            .words
            .iter()
            .flat_map(|word| word.expand(shell))
            .collect();
        let mut stage = Stage::new(words);
        for own in command.redirects {
            let mut names = own.to.expand(shell);
            let name = match (names.pop(), names.is_empty(), own.how) {
                (_, _, How::Same(from)) => {
                    // Before a file after it is opened, because that can empty it.
                    if from > 2 && !stage.files.iter().any(|(fd, _)| *fd == from) {
                        sys::duplicate_number(from)
                            .map_err(|error| format!("{from}: {}", file_error(&error)))?;
                    }
                    stage.files.push((own.fd, Opened::Same(from)));
                    continue;
                }
                (Some(name), true, _) => name,
                _ => return Err("a redirection has to name one file".into()),
            };
            let later = stage.opens_later();
            let opened = match own.how {
                How::Read => Opened::input(&name, later),
                How::Append | How::Both(true) => Opened::output(&name, true, later),
                _ => Opened::output(&name, false, later),
            };
            let opened = opened.and_then(|file| match file {
                Opened::File(file) if high => sys::duplicate_owned(file.as_fd()).map(Opened::File),
                file => Ok(file),
            });
            let file =
                opened.map_err(|error| format!("{}: {}", shown(&name), file_error(&error)))?;
            stage.files.push((own.fd, file));
            if let How::Both(_) = own.how {
                stage.files.push((2, Opened::Same(1)));
            }
        }
        out.push(stage);
    }
    Ok(out)
}

/// What an error says, after the place where it came up.
pub fn message(vm: &mut Vm, error: Value) -> String {
    if !vm.is_error(error) {
        let place = vm
            .thrown_at()
            .map_or_else(String::new, |place| format!("{place}: "));
        return format!("{place}uncaught {}", from_shown(&vm.show(error)));
    }
    let text = vm.describe(error);
    let (head, calls) = match text.split_once("\n    at ") {
        Some((head, calls)) => (head, calls),
        None => (&*text, ""),
    };
    let first = calls.split('\n').next().unwrap_or_default();
    let place = match first.rsplit_once(" (") {
        Some((_, place)) => place.trim_end_matches(')'),
        None => first,
    };
    let mut out = if place.is_empty() {
        head.to_owned()
    } else {
        format!("{place}: {head}")
    };
    if calls.contains('\n') {
        out += "\n    at ";
        out += calls;
    }
    let mut cause = vm.peek(error, "cause");
    let mut depth = 0;
    while let Some(own) = cause.filter(|own| !own.is_undefined() && depth < 8) {
        let text = match vm.is_error(own) {
            true => vm
                .describe(own)
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned(),
            false => vm.show(own),
        };
        out += &format!("\n  cause: {text}");
        cause = vm.peek(own, "cause").filter(|_| vm.is_error(own));
        depth += 1;
    }
    from_shown(&out)
}
/// The names of files in a message can have bytes that are no text.
fn from_shown(text: &str) -> String {
    String::from_utf8_lossy(&from_js(&JsStr::from(text))).into_owned()
}
