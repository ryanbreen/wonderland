//! The rules for the arguments of a command, and the keys of the editor: `complete`, `compgen`,
//! `compopt`, and `bind`, which bash has too.
use crate::{
    complete::Words,
    library,
    lines::{BUILTINS, KEYWORDS},
    programs::{Order, Stage, To},
    session::Shell,
    text::{shown, Bytes},
    traps::{trap_name, EXIT},
    words::{self, Piece, Stop},
};
use bu_glob::Text;
use bu_jobs::{
    path::{is_executable, program_names},
    State,
};
use bu_js::{Handle, JsStr, Res, Value, Vm};
use bu_prompt::{
    commands::{self, Binds, Said, Speaks},
    complete::{Kind, Matches},
    editor::{Editor, Host},
    history::History,
    programmed::{expands, list_words, without_quote, Completes, Scene},
    quote,
    rules::{self, Action, Spec, Specs},
    settings::Settings,
    words::{unquoted, Word, BREAKS},
};
use bu_sys::signal::signame;
use std::{collections::BTreeMap, io};

/// What a session knows of the completion of arguments.
#[derive(Default)]
pub struct Rules {
    specs: Specs,
    /// The functions that a script gave, by the mark of their rules. The rule of an array has a mark
    /// too.
    functions: BTreeMap<u32, Handle>,
    last: u32,
}

/// The shell while one of these commands runs.
pub struct Ruler<'a> {
    pub shell: &'a Shell,
    pub vm: &'a mut Vm,
    /// What the command writes.
    pub out: Bytes,
    /// Its errors, if a script is to have them.
    errors: Option<Vec<String>>,
}

impl<'a> Ruler<'a> {
    pub fn new(shell: &'a Shell, vm: &'a mut Vm) -> Self {
        Self {
            shell,
            vm,
            out: Bytes::new(),
            errors: None,
        }
    }

    /// Run a command with the arguments after its name. The result is the status.
    fn run(&mut self, name: &str, args: &[Bytes]) -> Res<i32> {
        match name {
            "complete" => {
                let status = rules::complete(self, args);
                self.forget_functions();
                status
            }
            "compopt" => rules::compopt(self, args),
            "compgen" => {
                let (names, status) = rules::compgen(self, args)?;
                let lines = names.iter().flat_map(|name| [name, &b"\n"[..]].concat());
                self.out.extend(lines);
                Ok(status)
            }
            _ => {
                if !self.shell.interactive.get() {
                    self.shell
                        .complain("bind: warning: line editing not enabled");
                }
                self.shell.prepare_keys();
                commands::bind(self, args)
            }
        }
    }

    /// Let go of the functions that no rule has.
    fn forget_functions(&mut self) {
        let mut rules = self.shell.rules.borrow_mut();
        let Rules {
            specs, functions, ..
        } = &mut *rules;
        let marks = specs.marks();
        let gone = |mark: &u32| !marks.contains(mark);
        for mark in functions.keys().copied().filter(gone).collect::<Vec<_>>() {
            if let Some(own) = functions.remove(&mark) {
                self.vm.release(own);
            }
        }
    }

    /// Mark a rule as one of the script, with its function if it has one.
    fn mark(&mut self, name: &[u8], function: Option<Value>) {
        let handle = function.map(|function| self.vm.keep(function));
        let mut rules = self.shell.rules.borrow_mut();
        rules.last = rules.last.wrapping_add(1);
        let mark = rules.last;
        rules.specs.mark(name, mark);
        rules.functions.extend(handle.map(|own| (mark, own)));
    }

    /// What a function or a program can know of the line.
    fn about(&mut self, scene: &Scene) -> Value {
        let own = self.vm.new_object();
        let words = library::list(self.vm, &scene.words);
        let line = library::text(self.vm, &scene.line);
        let before = crate::text::to_js(&scene.line[..scene.point]).len();
        let current = scene.current.map_or(-1.0, |at| at as f64);
        let key = self.vm.text(&*char::from(scene.key).to_string());
        let how = self.vm.text(&*char::from(scene.how).to_string());
        for (name, v) in [
            ("words", words),
            ("current", current.into()),
            ("line", line),
            ("point", (before as f64).into()),
            ("key", key),
            ("type", how),
        ] {
            self.vm.define_visible(own, name, v);
        }
        own.into()
    }

    /// Run a command of sh, and take what it writes.
    fn output_of(&mut self, command: Bytes, variables: &[(Bytes, Option<Bytes>)]) -> Res<Bytes> {
        let words = self.shell.words_for_sh(&command, command.clone());
        let mut order = Order::new(vec![Stage::new(words)]);
        order.text = command;
        order.output = To::Script;
        order.front = false;
        order.variables = Some(self.shell.variables.borrow().changed(variables));
        let run = match self.shell.start(order) {
            Ok(run) => run,
            Err(message) => {
                self.shell.complain(&message);
                return Ok(Bytes::new());
            }
        };
        let waited = self.shell.wait_for(&run);
        let ended = run.ended.borrow().clone().unwrap_or_default();
        // One that Ctrl-Z stopped is a job now.
        if !matches!(self.shell.state(&run), State::Stopped(_)) {
            self.shell.forget(&run);
        }
        if let Err(broken) = waited {
            self.shell.broken.set(Some(broken));
            return Err(Value::Empty);
        }
        self.shell.run_traps(self.vm)?;
        Ok(ended.texts.into_iter().next().unwrap_or_default())
    }

    /// Find what a word of the line can be. The editor and the history are back in the shell. An
    /// error is one that ends the line.
    pub fn completed(
        &mut self,
        line: &[u8],
        point: usize,
        key: u8,
        how: u8,
    ) -> Res<Option<Matches>> {
        let status = self.shell.status.get();
        let result = match self.programmed(line, point, key, how) {
            Err(error) if error != Value::Empty => {
                self.shell.report(self.vm, error);
                Ok(None)
            }
            result => result,
        };
        self.shell.status.set(status);
        result
    }
}

impl Speaks for Ruler<'_> {
    type Stop = Value;

    fn say(&mut self, what: Said) -> Res<i32> {
        let message = match what {
            Said::Text(_, text) => {
                self.out.extend(text);
                return Ok(0);
            }
            Said::About(subject, reason) if reason.is_empty() => shown(&subject),
            Said::About(subject, reason) => format!("{}: {reason}", shown(&subject)),
            Said::Warning(subject, reason) => format!("warning: {}: {reason}", shown(&subject)),
            Said::Usage(name, synopsis) => {
                if self.errors.is_none() {
                    let text = format!("{name}: usage: {name} {synopsis}\n");
                    self.shell.error_text(text.as_bytes());
                }
                return Ok(bu_diag::TROUBLE.into());
            }
            Said::Whole(text) => shown(text.trim_ascii_end()),
        };
        match &mut self.errors {
            Some(errors) => errors.push(message),
            None => self.shell.complain(&message),
        }
        Ok(0)
    }
}

impl Binds for Ruler<'_> {
    fn with_editor<T>(&mut self, use_them: impl FnOnce(&mut Editor, &mut History) -> T) -> T {
        let mut history = self.shell.history.borrow_mut();
        use_them(&mut self.shell.editor.borrow_mut(), &mut history)
    }

    fn read_keys(&mut self, name: &[u8]) -> io::Result<()> {
        self.shell.read_keys(name)
    }
}

impl Completes for Ruler<'_> {
    fn with_specs<T>(&mut self, use_them: impl FnOnce(&mut Specs) -> T) -> T {
        use_them(&mut self.shell.rules.borrow_mut().specs)
    }

    fn settings(&self) -> Settings {
        self.shell.editor.borrow().settings.clone()
    }

    fn breaks(&self) -> Bytes {
        BREAKS.to_vec()
    }

    fn alias(&self, name: &[u8]) -> Option<Bytes> {
        self.shell.aliases.borrow().get(name).cloned()
    }

    /// A rule for every command must not hide the one that an alias leads to.
    fn aliases_first(&self) -> bool {
        true
    }

    /// What JavaScript gives is a value, and stays one word.
    fn has_values(&self, spec: &Spec) -> bool {
        spec.marked().is_some() || spec.text(b'F').is_some()
    }

    fn lacks(&self, action: Action) -> bool {
        use Action::{ArrayVar, Disabled, HelpTopic, SetOpt, Shopt};
        [ArrayVar, Disabled, HelpTopic, SetOpt, Shopt].contains(&action)
    }

    fn known(&mut self, action: Action, word: &[u8]) -> Vec<Bytes> {
        let texts = |names: &[&str]| names.iter().map(|name| name.as_bytes().to_vec()).collect();
        let shell = self.shell;
        let jobs = |wanted: &dyn Fn(State) -> bool| {
            shell.look();
            let jobs = shell.jobs.borrow();
            let own = jobs.list.iter().filter(|job| wanted(job.state()));
            let first = |text: &[u8]| {
                text.split(u8::is_ascii_whitespace)
                    .next()
                    .map(<[u8]>::to_vec)
            };
            own.filter_map(|job| first(&job.text)).collect()
        };
        let mut names: Vec<Bytes> = match action {
            Action::Alias => shell.aliases.borrow().keys().cloned().collect(),
            Action::Builtin | Action::Enabled => texts(&BUILTINS),
            Action::Export | Action::Variable => {
                let variables = shell.variables.borrow();
                variables.iter().map(|(name, _)| name.clone()).collect()
            }
            Action::Function => {
                let mut names = self.vm.variable_names();
                names.retain(|name| {
                    let own = self.vm.variable(name);
                    own.is_some_and(|own| self.vm.is_callable(own))
                });
                let name = |name: &String| crate::text::from_js(&JsStr::from(&**name));
                names.iter().map(name).collect()
            }
            Action::Job => jobs(&|_| true),
            Action::Running => jobs(&|state| state == State::Running),
            Action::Stopped => jobs(&|state| matches!(state, State::Stopped(_))),
            Action::Keyword => texts(&KEYWORDS),
            Action::Signal => {
                let known = (1..=64).map(signame).filter(|name| name.starts_with("SIG"));
                let all: Vec<_> = [trap_name(EXIT)].into_iter().chain(known).collect();
                return texts(&all);
            }
            Action::Command => {
                let mut names = program_names(word, &shell.search_list(), &self.settings());
                names.extend(BUILTINS.map(|name| name.as_bytes().to_vec()));
                names.extend(shell.aliases.borrow().keys().cloned());
                names
            }
            _ => Vec::new(),
        };
        names.sort_unstable();
        names.dedup();
        names
    }

    fn hosts(&self) -> Vec<Bytes> {
        bu_prompt::programmed::host_names(self.shell.variable(b"HOSTFILE"))
    }

    fn is_program(&self, path: &[u8]) -> bool {
        is_executable(path)
    }

    fn listed(&mut self, list: &[u8]) -> Res<Vec<Bytes>> {
        let mut out = Vec::new();
        for text in list_words(list, b" \t\n") {
            if !expands(&text) {
                out.push(text);
                continue;
            }
            match words::parse(vec![Piece::Text(&text)], &|_| None) {
                Ok(list) => {
                    let commands = list.iter().flat_map(|own| &own.commands);
                    let words = commands.flat_map(|command| &command.words);
                    out.extend(words.flat_map(|word| word.expand(self.shell)));
                }
                // What only sh can expand, it does.
                Err(Stop::Shell(_)) => {
                    let command = [b"printf '%s\\0' ", &text[..]].concat();
                    let all = self.output_of(command, &[])?;
                    let all = all.strip_suffix(b"\0").unwrap_or(&all);
                    out.extend(all.split(|b| *b == 0).map(<[u8]>::to_vec));
                }
                Err(_) => self
                    .shell
                    .complain(&format!("{}: bad substitution", shown(&text))),
            }
        }
        Ok(out)
    }

    fn found(&mut self, pattern: &[u8]) -> Vec<Bytes> {
        self.shell.paths(&Text::pattern(pattern))
    }

    /// Ask a function of JavaScript for the words, of which those count that start like the one at
    /// the cursor. As in bash, it can answer 124 to have its command looked for again.
    fn call(&mut self, spec: &Spec, name: &[u8], scene: &Scene) -> Res<(Vec<Bytes>, i32)> {
        let own = spec.marked().and_then(|mark| {
            let rules = self.shell.rules.borrow();
            rules.functions.get(&mark).map(|own| self.vm.kept(own))
        });
        let own = own.or_else(|| self.vm.variable(&String::from_utf8_lossy(name)));
        let Some(function) = own.filter(|own| self.vm.is_callable(*own)) else {
            let message = format!("completion: function '{}' not found", shown(name));
            self.shell.complain(&message);
            return Ok((Vec::new(), 1));
        };
        let start = without_quote(&scene.word, scene.quote);
        let mut args = Vec::new();
        for word in [&scene.name, &start, &unquoted(&scene.before)] {
            args.push(library::text(self.vm, word));
        }
        args.push(self.about(scene));
        let mut answer = self.vm.call(function, Value::Undefined, &args)?;
        if let Some(promise) = self.vm.is_promise(answer) {
            answer = self.shell.finish_promise(self.vm, promise)?;
        }
        if answer.is_nullish() {
            return Ok((Vec::new(), 0));
        }
        if let Value::Num(status) = answer {
            return Ok((Vec::new(), status as i32));
        }
        if !self.vm.is_list(answer) {
            let why = "a function for complete has to give an array of words";
            return self.vm.type_error(why);
        }
        let mut out = Vec::new();
        library::arguments(self.vm, answer, &mut out)?;
        out.retain(|word| word.starts_with(&start));
        Ok((out, 0))
    }

    fn lines_of(&mut self, command: &[u8], scene: &Scene) -> Res<Vec<Bytes>> {
        let mut text = command.to_vec();
        for word in [&scene.name, &scene.word, &scene.before] {
            text.push(b' ');
            text.extend(quote::single(word));
        }
        let point = String::from_utf8_lossy(&scene.line[..scene.point])
            .chars()
            .count();
        let variables = [
            ("COMP_LINE", scene.line.clone()),
            ("COMP_POINT", point.to_string().into()),
            ("COMP_KEY", scene.key.to_string().into()),
            ("COMP_TYPE", scene.how.to_string().into()),
        ];
        let variables = variables.map(|(name, value)| (name.as_bytes().to_vec(), Some(value)));
        let text = self.output_of(text, &variables)?;
        let text = &text[..text.len() - text.iter().rev().take_while(|b| **b == b'\n').count()];
        Ok(match text.is_empty() {
            true => Vec::new(),
            false => text.split(|b| *b == b'\n').map(<[u8]>::to_vec).collect(),
        })
    }

    fn matching(&self, pattern: &Text, names: &[Bytes]) -> Vec<bool> {
        self.shell.matching(pattern, names)
    }

    fn directory(&mut self, word: &Word) -> (Bytes, Bytes) {
        let place = &word.place;
        let head = &word.line[place.start..place.tail];
        let inside = place.quote.filter(|(_, at)| *at < place.tail);
        let words = Words {
            shell: self.shell,
            vm: self.vm,
            script: false,
        };
        let directory = words.directory(head, inside.map(|(quote, _)| quote));
        (head.to_vec(), directory)
    }

    fn home_of(&mut self, user: &[u8]) -> Option<Bytes> {
        self.shell.home(user)
    }

    fn quiet(&mut self, text: &[u8]) -> Bytes {
        let words = Words {
            shell: self.shell,
            vm: self.vm,
            script: false,
        };
        words.directory(text, None)
    }

    fn usual(&mut self, line: &[u8], point: usize, kind: Kind, _: bool) -> Option<Matches> {
        let settings = self.settings();
        let mut words = Words {
            shell: self.shell,
            vm: self.vm,
            script: false,
        };
        words.matches(line, point, kind, &settings)
    }
}

/// Whether one of these commands changes nothing in the shell.
pub fn only_shows(name: &str, args: &[Bytes]) -> bool {
    match name {
        "complete" => rules::only_shows(args),
        "bind" => commands::only_shows(args),
        "compgen" => true,
        _ => false,
    }
}

/// Run one of these commands. The result is its output and its status.
pub fn command(shell: &Shell, vm: &mut Vm, name: &str, args: &[Bytes]) -> Res<(Bytes, i32)> {
    let mut own = Ruler::new(shell, vm);
    let status = own.run(name, args)?;
    Ok((own.out, status))
}

/// The function of JavaScript for one of these commands: its text, or an array for `compgen`.
pub fn function(shell: &Shell, vm: &mut Vm, name: &str, args: Vec<Value>) -> Res {
    if let ("complete", [_, action, ..]) = (name, &args[..]) {
        if !matches!(action, Value::Str(_)) {
            return rule(shell, vm, &args);
        }
    }
    let mut words = Vec::new();
    for v in args {
        library::arguments(vm, v, &mut words)?;
    }
    let out = silent(shell, vm, name, &words)?;
    if name == "compgen" {
        let lines = out
            .strip_suffix(b"\n")
            .map(|out| out.split(|b| *b == b'\n'));
        let names: Vec<_> = lines.into_iter().flatten().map(<[u8]>::to_vec).collect();
        return Ok(library::list(vm, &names));
    }
    Ok(match out.is_empty() {
        true => Value::Undefined,
        false => library::text(vm, &out),
    })
}

/// Run a command, and make what it complains of the error of the script.
fn silent(shell: &Shell, vm: &mut Vm, name: &str, words: &[Bytes]) -> Res<Bytes> {
    let mut own = Ruler::new(shell, vm);
    own.errors = Some(Vec::new());
    let status = match own.run(name, words) {
        // A key ended it, and with it the script.
        Err(Value::Empty) => return own.vm.end(),
        result => result?,
    };
    let (out, errors) = (own.out, own.errors.unwrap_or_default());
    match errors.first() {
        Some(_) if status != 0 || name == "bind" => vm.type_error(errors.join("\n")),
        _ => Ok(out),
    }
}

/// `complete(name, words, options)`: the words are an array, or a function that gives one.
fn rule(shell: &Shell, vm: &mut Vm, args: &[Value]) -> Res {
    let mut names = Vec::new();
    library::arguments(vm, args[0], &mut names)?;
    let mut words: Vec<Bytes> = Vec::new();
    if let Some(v) = args.get(2).filter(|v| !v.is_undefined()) {
        let mut options = Vec::new();
        library::arguments(vm, *v, &mut options)?;
        words.extend(options.into_iter().flat_map(|own| [b"-o".to_vec(), own]));
    }
    let action = args[1];
    let function = vm.is_callable(action);
    if function {
        let name = vm.peek(action, "name").map(|name| vm.to_text(name));
        let name = name.transpose()?.filter(|name| {
            let plain = |b: u8| b.is_ascii_alphanumeric() || b"_$".contains(&b);
            !name.is_empty() && name.bytes().all(plain) && !name.contains('$')
        });
        let name = name.unwrap_or_else(|| "function".into());
        words.extend([b"-F".to_vec(), name.into()]);
    } else if vm.is_list(action) {
        let mut list = Vec::new();
        library::arguments(vm, action, &mut list)?;
        let list: Vec<_> = list.iter().map(|own| quote::word(own)).collect();
        words.extend([b"-W".to_vec(), list.join(&b' ')]);
    } else if action.is_nullish() {
        words = vec![b"-r".to_vec()];
    } else {
        return vm.type_error("the words are an array, or a function that gives one");
    }
    // `-D` and its like stand for no command.
    let (options, commands): (Vec<_>, Vec<_>) = names
        .iter()
        .cloned()
        .partition(|name| name.starts_with(b"-"));
    words.extend(options);
    words.push(b"--".to_vec());
    words.extend(commands);
    silent(shell, vm, "complete", &words)?;
    if !action.is_nullish() {
        let mut own = Ruler::new(shell, vm);
        for name in &names {
            own.mark(name, function.then_some(action));
        }
    }
    Ok(Value::Undefined)
}
