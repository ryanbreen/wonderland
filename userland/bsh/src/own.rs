//! The commands of the shell that people know from bash: what a name means, the stack of
//! directories, a line of input, `set`, `eval`, and `disown`. The code that bash has too is in
//! bu-jobs.
use crate::{
    lines::{in_quotes, without_comments, Line, BUILTINS, KEYWORDS},
    programs::{Broken, Opened, Order, Stage, To},
    rules::Ruler,
    session::Shell,
    text::{shown, Bytes},
    values::Filled,
    words::{self, Command, Part, Pipeline},
};
use bu_bytes::Charset;
use bu_diag::file_error;
use bu_jobs::{
    input::{self, read_options, terminal_input, End, Got, Raw, Separators, Wrong},
    names::{self, Meaning, Names},
    path::{candidates, is_executable, Found},
    stack::{self, Directories},
    State,
};
use bu_js::{Res, Value, Vm};
use bu_prompt::{init::Target, quote};
use bu_sys::{errno::EBADF, screen::poll_input, shell as sys, signal::SIGALRM, terminal::lflag};
use std::{
    io,
    os::fd::AsFd,
    time::{Duration, Instant},
};

/// What `set` can turn on, by letter and by name.
const SWITCHES: [(Option<u8>, &str); 4] = [
    (None, "emacs"),
    (Some(b'f'), "noglob"),
    (None, "vi"),
    (Some(b'x'), "xtrace"),
];
/// The program that tells what a text for sh changed.
const ENV: &str = "/usr/bin/env";

/// The options before the other words, if a command knows all of their letters.
fn letters<'a>(args: &'a [Bytes], known: &[u8]) -> Result<(Bytes, &'a [Bytes]), String> {
    let (mut found, mut rest) = (Bytes::new(), args);
    while let Some((word, after)) = rest.split_first() {
        let Some(group) = word.strip_prefix(b"-").filter(|group| !group.is_empty()) else {
            break;
        };
        rest = after;
        if group == b"-" {
            break;
        }
        if let Some(letter) = group.iter().find(|letter| !known.contains(letter)) {
            return Err(format!("there is no option -{}", shown(&[*letter])));
        }
        found.extend(group);
    }
    Ok((found, rest))
}

/// Whether one of these commands only shows something, so that it can begin a pipeline.
pub fn only_shows(name: &str, args: &[Bytes]) -> bool {
    match name {
        "command" | "type" => true,
        "dirs" => stack::only_shows(args),
        "set" => args.is_empty() || matches!(args, [one] if one == b"-o" || one == b"+o"),
        _ => false,
    }
}

impl Names for Ruler<'_> {
    fn meanings(&mut self, name: &[u8], functions: bool, all: bool) -> Vec<Meaning> {
        let shell = self.shell;
        let mut list = Vec::new();
        if shell.typed.get() {
            list.extend(
                shell
                    .aliases
                    .borrow()
                    .get(name)
                    .cloned()
                    .map(Meaning::Alias),
            );
        }
        let text = String::from_utf8_lossy(name).into_owned();
        if KEYWORDS.contains(&&*text) || words::is_reserved(name) {
            list.push(Meaning::Keyword);
        }
        // A function that somebody wrote comes before a program of its name, and one that the
        // shell gives after it.
        let mine = shell.is_defined(self.vm, name);
        let known = self.vm.variable(&text);
        let calls = functions && known.is_some_and(|v| self.vm.is_callable(v));
        if BUILTINS.contains(&&*text) {
            list.push(Meaning::Builtin);
        } else if calls && mine {
            list.push(Meaning::Function);
        }
        if name.contains(&b'/') {
            list.extend(is_executable(name).then(|| Meaning::File(name.to_vec())));
        } else if all {
            let path = shell.search_list();
            let found = candidates(name, &path).filter(|path| is_executable(path));
            list.extend(found.map(Meaning::File));
        } else if let Found::Path(path) = shell.find_program(name) {
            list.push(Meaning::File(path));
        }
        if calls && !mine && !BUILTINS.contains(&&*text) {
            list.push(Meaning::Function);
        }
        list
    }
}

impl Directories for Ruler<'_> {
    fn place(&self) -> Bytes {
        self.shell.directory.borrow().clone()
    }
    fn others(&self) -> Vec<Bytes> {
        self.shell.directories.borrow().clone()
    }
    fn set_others(&mut self, others: Vec<Bytes>) {
        *self.shell.directories.borrow_mut() = others;
    }
    fn with_tilde(&self, name: &[u8]) -> Bytes {
        let home = self.shell.home(b"").filter(|home| home.len() > 1);
        let rest = home.as_ref().and_then(|home| name.strip_prefix(&home[..]));
        match rest.filter(|rest| rest.is_empty() || rest.starts_with(b"/")) {
            Some(rest) => [b"~", rest].concat(),
            None => name.to_vec(),
        }
    }
    fn go(&mut self, name: &'static str, directory: &[u8]) -> Res<i32> {
        Ok(match self.shell.go_to(Some(directory)) {
            Ok(_) => 0,
            Err(message) => {
                self.shell.complain(&format!("{name}: {message}"));
                1
            }
        })
    }
}

impl Ruler<'_> {
    /// `command -v` and `command -V`.
    fn tell(&mut self, verbose: bool, names: &[Bytes]) -> i32 {
        let mut status = i32::from(!names.is_empty());
        for name in names {
            let Some(meaning) = self.meanings(name, true, false).into_iter().next() else {
                if verbose {
                    let message = format!("command: {}: not found", shown(name));
                    self.shell.complain(&message);
                }
                continue;
            };
            status = 0;
            let text = match &meaning {
                _ if verbose => self.told(name, &meaning),
                Meaning::Alias(value) => {
                    [b"alias ", &name[..], b"=", &in_quotes(value), b"\n"].concat()
                }
                Meaning::File(path) => [&path[..], b"\n"].concat(),
                _ => [&name[..], b"\n"].concat(),
            };
            self.out.extend(text);
        }
        status
    }
}

/// Run one of these commands with the arguments after its name. The result is its output and its
/// status.
pub fn command(shell: &Shell, vm: &mut Vm, name: &str, args: &[Bytes]) -> Res<(Bytes, i32)> {
    let wrong = |message: String| {
        shell.complain(&format!("{name}: {message}"));
        Ok((Bytes::new(), 1))
    };
    let mut own = Ruler::new(shell, vm);
    let status = match name {
        "dirs" => stack::run(&mut own, "dirs", args)?,
        "popd" => stack::run(&mut own, "popd", args)?,
        "pushd" => stack::run(&mut own, "pushd", args)?,
        "type" => match letters(args, b"afptP") {
            Ok((options, names)) => names::type_(&mut own, &options, names)?,
            Err(message) => return wrong(message),
        },
        // Every other use of it was gone before.
        "command" => match letters(args, b"vV") {
            Ok((options, names)) => own.tell(options.last() == Some(&b'V'), names),
            Err(message) => return wrong(message),
        },
        "disown" => match shell.disown(args) {
            Ok(status) => status,
            Err(message) => return wrong(message),
        },
        "set" => match shell.set(args) {
            Ok(text) => return Ok((text, 0)),
            Err(message) => return wrong(message),
        },
        "read" => return Ok((Bytes::new(), shell.read_input(own.vm, args)?)),
        _ => {
            shell.eval(own.vm, &args.join(&b' '))?;
            shell.status.get()
        }
    };
    Ok((own.out, status))
}

/// `command` before a program or a command of the shell means the same as `\`: no alias counts.
/// Only `command -v` and `command -V` are commands of the shell.
pub fn unwrap(command: &mut Command) {
    while command.words.first().and_then(words::Word::plain) == Some(b"command") {
        let next = command.words.get(1).and_then(words::Word::plain);
        match next {
            None if command.words.len() == 1 => return,
            Some(b"--") => drop(command.words.drain(..2)),
            Some(option) if option.len() > 1 && option.starts_with(b"-") => return,
            _ => drop(command.words.remove(0)),
        }
    }
}

impl Shell {
    /// Whether a script or a line gave this name of JavaScript its value, and not the shell.
    pub fn is_defined(&self, vm: &mut Vm, name: &[u8]) -> bool {
        let text = String::from_utf8_lossy(name);
        let known = vm.variable(&text);
        let given = self.given.borrow();
        let ours = given.get(&*text).map(|own| vm.kept(own));
        known.is_some() && known != ours
    }

    /// Get a pipeline ready to run, with the output that sh gives for a part such as `$(date)`.
    /// Nothing comes back if sh could not do that.
    pub fn prepare(&self, vm: &mut Vm, mut own: Pipeline) -> Res<Option<Pipeline>> {
        for command in &mut own.commands {
            let first = command.words.first().and_then(words::Word::plain);
            let exports = first == Some(b"export");
            let words = command.words.iter_mut().map(|word| (word, exports));
            let files = command.redirects.iter_mut().map(|own| (&mut own.to, true));
            for (word, whole) in words.chain(files) {
                let assigns = whole && word.assigns();
                for part in &mut word.parts {
                    let Part::Output(source, quoted) = part else {
                        continue;
                    };
                    let Some(text) = self.output_of(vm, source)? else {
                        return Ok(None);
                    };
                    let one = *quoted || assigns;
                    let blank = |b: &u8| b" \t\n".contains(b);
                    let values = match one {
                        true => vec![text],
                        false => {
                            let parts = text.split(blank).filter(|part| !part.is_empty());
                            parts.map(<[u8]>::to_vec).collect()
                        }
                    };
                    *part = Part::Values(values);
                }
            }
        }
        Ok(Some(own))
    }

    /// What sh makes of a part such as `$(date)`, `` `date` ``, or `${NAME:-text}`.
    fn output_of(&self, vm: &mut Vm, source: &[u8]) -> Res<Option<Bytes>> {
        let mut own = self.fill_sh(vm, source)?;
        let script = [
            &own.start()[..],
            &self.status_for_sh(source),
            b"x=",
            &own.text,
            b"\nprintf '%s\\n' \"$x\"",
        ]
        .concat();
        let words = self.words_for_sh(script);
        let mut order = Order::new(vec![Stage::new(words)]);
        own.send(&mut order);
        order.text = source.to_vec();
        order.output = To::Script;
        let Some(ended) = self.run_to_end(order)? else {
            return Ok(None);
        };
        let [mut text, _] = ended.texts;
        // An error of sh ended it before it could write.
        if text.pop().is_none() {
            self.status.set(ended.status.max(1));
            return Ok(None);
        }
        Ok(Some(text))
    }

    /// Run a text as a line, or as several. What it changes in sh is changed here too.
    fn eval(&self, vm: &mut Vm, text: &[u8]) -> Res<()> {
        let mut own = without_comments(text).trim_ascii_end().to_vec();
        let name = own.iter().position(|b| *b == b'=').unwrap_or(0);
        // In bash it gives a variable a value, and programs print such text to be used like this.
        if !words::is_name(&own[..name]) || own.get(name + 1) == Some(&b'=') {
            match self.read_line(vm, &own) {
                Line::Sh(text) => own = text,
                _ => return self.run_line(vm, "eval", &own).map(drop),
            }
        }
        // `set -a` has sh give each of its variables to `env`, but not those that only carry a value of
        // JavaScript. The text itself does not get the descriptor, which a program in the background
        // would keep open.
        let mut filled = self.fill_sh(vm, &own)?;
        let script = [
            &filled.start()[..],
            b"set -a\n{ ",
            &self.status_for_sh(&own),
            &filled.text,
            b"\n} 9>&-\nset -- $?\n",
            ENV.as_bytes(),
            b" -0 >&9\nexit $1",
        ];
        let mut stage = Stage::new(self.words_for_sh(script.concat()));
        let errors = match sys::duplicate_owned(io::stderr().as_fd()) {
            Ok(errors) => errors,
            Err(error) => {
                self.complain(&format!("eval: {}", file_error(&error)));
                self.status.set(1);
                return Ok(());
            }
        };
        stage.files = vec![(9, Opened::Same(2)), (2, Opened::File(errors))];
        let mut order = Order::new(vec![stage]);
        filled.send(&mut order);
        order.text = [b"eval ", &own[..]].concat();
        order.errors = To::Script;
        let Some(ended) = self.run_to_end(order)? else {
            return Ok(());
        };
        self.take_variables(&ended.texts[1], &filled);
        self.status.set(ended.status);
        Ok(())
    }

    /// Take over the variables that `env -0` wrote, and the directory in them. A text that ended
    /// sh wrote none. Those that sh got from JavaScript stay there, unless the text gave them a value.
    fn take_variables(&self, text: &[u8], filled: &Filled) {
        let Some(text) = text.strip_suffix(b"\0") else {
            return;
        };
        let all = text.split(|b| *b == 0).filter_map(|own| {
            let at = own.iter().position(|b| *b == b'=')?;
            Some((&own[..at], &own[at + 1..]))
        });
        // These belong to each shell itself.
        let own = |name: &[u8]| matches!(name, b"_" | b"SHLVL" | b"PWD" | b"OLDPWD" | b"PPID");
        let mut found = Vec::new();
        for (name, value) in all {
            if name == b"PWD" && *self.directory.borrow() != value {
                if let Err(message) = self.go_to(Some(value)) {
                    self.complain(&format!("eval: {message}"));
                }
            }
            found.push(name);
            let old = self.variable(name);
            // bash gives its functions other names.
            if words::is_name(name)
                && !own(name)
                && !filled.is_only_lent(name, value, old.is_some())
                && old.as_deref() != Some(value)
            {
                self.variables.borrow_mut().set(name, Some(value));
            }
        }
        let gone =
            |name: &&Bytes| words::is_name(name) && !own(name) && !found.contains(&&name[..]);
        let names = self.variables.borrow();
        let gone: Vec<_> = names
            .iter()
            .map(|(name, _)| name)
            .filter(gone)
            .cloned()
            .collect();
        drop(names);
        for name in gone {
            self.variables.borrow_mut().set(&name, None);
        }
    }

    /// `set`: show the variables, or change how the shell works.
    fn set(&self, args: &[Bytes]) -> Result<Bytes, String> {
        let mut out = Bytes::new();
        if args.is_empty() {
            for (name, value) in self.variables.borrow().iter() {
                out.extend([name, &b"="[..], &quote::word(value), b"\n"].concat());
            }
            return Ok(out);
        }
        let mut rest = args;
        while let Some((word, after)) = rest.split_first() {
            rest = after;
            let on = word.starts_with(b"-");
            let group = match word.strip_prefix(b"-").or_else(|| word.strip_prefix(b"+")) {
                Some(group) if !group.is_empty() && group != b"-" => group,
                _ => return Err("the arguments of a script are in the array args".into()),
            };
            for letter in group {
                if *letter != b'o' {
                    let known = SWITCHES.iter().find(|(own, _)| *own == Some(*letter));
                    let Some((_, name)) = known else {
                        return Err(format!("there is no option -{}", shown(&[*letter])));
                    };
                    self.switch(name, on);
                    continue;
                }
                let Some((name, after)) = rest.split_first() else {
                    for (_, name) in SWITCHES {
                        let set = self.is_on(name);
                        out.extend(
                            match on {
                                true => format!("{name:<15}\t{}\n", if set { "on" } else { "off" }),
                                false => format!("set {}o {name}\n", if set { '-' } else { '+' }),
                            }
                            .into_bytes(),
                        );
                    }
                    return Ok(out);
                };
                rest = after;
                let known = SWITCHES.iter().find(|(_, own)| own.as_bytes() == name);
                let Some((_, name)) = known else {
                    return Err(format!("{}: there is no such option", shown(name)));
                };
                self.switch(name, on);
            }
        }
        Ok(out)
    }
    fn is_on(&self, name: &str) -> bool {
        match name {
            "noglob" => self.noglob.get(),
            "xtrace" => self.xtrace.get(),
            _ => {
                self.prepare_keys();
                // Without a prompt there is no editor.
                self.interactive.get() && self.editor.borrow().is_vi() == (name == "vi")
            }
        }
    }
    fn switch(&self, name: &str, on: bool) {
        match name {
            "noglob" => self.noglob.set(on),
            "xtrace" => self.xtrace.set(on),
            // One of the two is always on here.
            _ => {
                self.prepare_keys();
                let editor = &mut *self.editor.borrow_mut();
                editor.set_vi((name == "vi") == on);
                // `bind` changes the keys of the mode that is on.
                editor.target = Target {
                    mode: editor.mode,
                    start: b"",
                };
            }
        }
    }
    /// Show the words of a program for `set -x`.
    pub fn trace(&self, words: &[Bytes]) {
        if self.xtrace.get() {
            let words: Vec<_> = words.iter().map(|word| quote::word(word)).collect();
            let text = [b"+ ", &words.join(&b' ')[..], b"\n"].concat();
            // The terminal must not obey the name of a file.
            let hides = |c: char| c.is_control() && !matches!(c, '\n' | '\t');
            let text = String::from_utf8_lossy(&text).replace(hides, "?");
            self.error_text(text.as_bytes());
        }
    }

    /// `disown`: forget programs in the background, which go on.
    fn disown(&self, args: &[Bytes]) -> Result<i32, String> {
        let (options, ids) = letters(args, b"ahr")?;
        let has = |letter| options.contains(&letter);
        self.look();
        let mut chosen = Vec::new();
        for id in ids {
            let pid = shown(id).parse::<i32>().ok();
            let runs = self.runs.borrow();
            let own = runs.iter().find(|run| Some(run.pid) == pid).cloned();
            drop(runs);
            chosen.push(own.map_or_else(|| self.find_job(id), Ok)?);
        }
        if ids.is_empty() {
            if has(b'a') || has(b'r') {
                let runs = self.runs.borrow();
                let listed = runs.iter().filter(|run| run.number.get() != 0);
                let wanted = listed.filter(|run| !has(b'r') || self.state(run) == State::Running);
                chosen.extend(wanted.cloned());
            } else {
                chosen.push(self.find_job(b"%+")?);
            }
        }
        // No program hears of the end of this shell, so there is nothing to keep from them.
        if has(b'h') {
            return Ok(0);
        }
        for run in chosen {
            if run.promise.borrow().is_some() {
                return Err("a promise of the script waits for this job".into());
            }
            if let State::Stopped(_) = self.state(&run) {
                let number = run.number.get();
                self.complain(&format!("disown: warning: job {number} is stopped"));
            }
            self.let_go(&run);
        }
        Ok(0)
    }

    /// `read`: a line of standard input into variables.
    fn read_input(&self, vm: &mut Vm, args: &[Bytes]) -> Res<i32> {
        let wrong = |message: String| {
            self.complain(&format!("read: {message}"));
            Ok(1)
        };
        let mut asked = match read_options(args, b"dnNprst", true) {
            Ok(asked) => asked,
            Err(Wrong::Option(letter)) => {
                return wrong(format!("there is no option -{}", shown(&[letter])));
            }
            Err(Wrong::Lacks(letter)) => {
                return wrong(format!("the option -{} needs a value", shown(&[letter])));
            }
            Err(Wrong::About(value, reason)) => {
                return wrong(format!("{}: {reason}", shown(value)));
            }
        };
        if let Some(name) = asked.names.iter().find(|name| !words::is_name(name)) {
            return wrong(format!("'{}' is no name of a variable", shown(name)));
        }
        if asked.time == Some(Duration::ZERO) {
            // Only say whether there is something to read.
            let ready = poll_input(Some(io::stdin().as_fd()), Duration::ZERO);
            return Ok((!ready.unwrap_or(false)).into());
        }
        let modes = |error: &io::Error| {
            let why = file_error(error);
            wrong(format!("cannot set the terminal's modes: {why}"))
        };
        let terminal = match terminal_input() {
            Ok(terminal) => terminal,
            // What is typed could show. Reading says it when there is no input at all.
            Err(error) if asked.silent && error.raw_os_error() != Some(EBADF) => {
                return modes(&error);
            }
            Err(_) => false,
        };
        let limit = asked.time.and_then(|time| Instant::now().checked_add(time));
        asked.reading.deadline = limit;
        let mut off = 0;
        if asked.reading.count.is_some() || asked.reading.delimiter != b'\n' {
            off |= lflag::ICANON;
        }
        if asked.silent {
            off |= lflag::ECHO | lflag::ECHOK;
        }
        self.flush();
        let mut got = Got::default();
        let mut prompt = asked.prompt.filter(|_| terminal);
        let end = loop {
            let raw = match terminal && off != 0 {
                true => Raw::checked(off).map(Some),
                false => Ok(None),
            };
            let raw = match raw {
                Ok(raw) => raw,
                Err(error) => return modes(&error),
            };
            // It comes after the modes, so that an answer that is not to be seen never is.
            if let Some(prompt) = prompt.take() {
                self.error_text(prompt);
            }
            let stops = || {
                self.is_interrupted()
                    || self.last_signal().is_some()
                    || self.pending_trap().is_some()
            };
            let end = asked.reading.line(&mut got, Charset::Utf8, stops, || {
                if terminal && self.interactive.get() {
                    self.error_text(b"> ");
                }
            });
            drop(raw);
            match end {
                Ok(End::Signal) if self.is_interrupted() || self.last_signal().is_some() => {
                    self.broken.set(Some(Broken::Interrupted));
                    return Err(Value::Empty);
                }
                Ok(End::Signal) => self.run_traps(vm)?,
                Ok(end) => break end,
                Err(error) => return wrong(format!("read error: {}", file_error(&error))),
            }
        };
        let (names, fields) = if asked.names.is_empty() {
            (vec![b"REPLY".to_vec()], vec![got.line])
        } else if asked.reading.exact {
            (asked.names.to_vec(), vec![got.line])
        } else {
            let own = self.variable(b"IFS");
            let separators = Separators::new(own.as_deref(), || Charset::Utf8);
            let names = asked.names.to_vec();
            let fields = separators.split_line(&got.line, &got.escaped, names.len());
            (names, fields)
        };
        let mut fields = fields.into_iter();
        for name in names {
            let value = fields.next().unwrap_or_default();
            // On a command line that of JavaScript would hide the one of the environment.
            match self.own_variable(vm, &name) {
                Some(_) => self.assign(vm, &name, &value)?,
                None => self.variables.borrow_mut().set(&name, Some(&value)),
            }
        }
        Ok(match end {
            input::End::Delimiter | End::Full => 0,
            End::File => 1,
            End::Time | End::Signal => 128 + SIGALRM,
        })
    }
}
