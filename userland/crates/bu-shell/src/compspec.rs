//! What this shell has for the words that a person gives a command for its completion, and the
//! built-ins `complete`, `compgen`, and `compopt`. The rules themselves are in `bu_prompt`.
use crate::{
    ast::Bytes,
    builtins::{names, usage, write_out},
    complete::{directory_of, Words, BREAKS},
    exec::is_executable,
    expand::Text,
    help::topics,
    input::Input,
    parser::{keywords, Parser},
    pattern::Pattern,
    quote,
    shell::{Flow, Shell, Unwind},
    toggles::Toggle,
    traps,
    variables::{Own, Value, Variable},
};
use bu_prompt::{
    commands::{Said, Speaks},
    complete::{Kind, Matches},
    editor::Host,
    programmed::{expands, host_names, list_words, with_start, Completes, Scene},
    rules::{self, Action, Spec, Specs},
    settings::Settings,
    words::Word,
};

/// The variables that a function or command reads.
const LINE: [&str; 6] = [
    "COMP_LINE",
    "COMP_POINT",
    "COMP_KEY",
    "COMP_TYPE",
    "COMP_WORDS",
    "COMP_CWORD",
];

impl Shell {
    /// Give a function or command what it knows of the line, run it, and
    /// take that back. A function can make words for another command.
    fn with_line<T>(
        &mut self,
        scene: &Scene,
        exports: bool,
        run: impl FnOnce(&mut Self) -> Flow<T>,
    ) -> Flow<T> {
        let old = LINE.map(|name| self.variables.remove(name.as_bytes()));
        let point = self.charset().units(&scene.line[..scene.point]).count();
        let numbers = [point, scene.key.into(), scene.how.into()];
        let numbers = numbers.map(|number| number.to_string().into_bytes());
        let text = [&scene.line].into_iter().chain(&numbers);
        for (name, value) in LINE.iter().zip(text) {
            self.set_default(name, value);
            self.variable(name.as_bytes()).export = exports;
        }
        if !exports {
            // `compgen` has no words, and shows those that there are.
            let there = LINE
                .iter()
                .zip(&old)
                .find(|(name, _)| **name == "COMP_WORDS");
            let there = there.and_then(|(_, old)| old.clone());
            if let Some(words) = there.filter(|_| !scene.typed) {
                self.variables.insert(b"COMP_WORDS".to_vec(), words);
            } else {
                let words = (0..).zip(scene.words.iter().cloned()).collect();
                self.variable(b"COMP_WORDS").value = Value::List(words);
            }
            let current = scene.current.map_or(-1, |at| at as i64);
            self.set_default("COMP_CWORD", current.to_string().as_bytes());
        }
        let (status, statuses) = (self.status, self.statuses.clone());
        let (last, line) = (self.last_word.clone(), self.line);
        let result = run(self);
        for (name, old) in LINE.iter().zip(old) {
            match old {
                Some(old) => drop(self.variables.insert(name.as_bytes().to_vec(), old)),
                None => drop(self.variables.remove(name.as_bytes())),
            }
        }
        if !matches!(result, Err(Unwind::Exit)) {
            self.status = status;
        }
        self.statuses = statuses;
        (self.last_word, self.line) = (last, line);
        result
    }

    /// Write a message below the line of the editor.
    fn complain(&mut self, message: &[u8]) {
        self.error_text(&[b"\n", &self.located(message)[..]].concat());
        self.specs.complained = true;
    }

    /// Find what a word of the line can be, with the functions and commands
    /// of the user. The editor and the history are back in the shell.
    pub fn completed(
        &mut self,
        line: &[u8],
        point: usize,
        key: u8,
        how: u8,
    ) -> Flow<Option<Matches>> {
        match self.programmed(line, point, key, how) {
            Err(unwind @ (Unwind::Exit | Unwind::Interrupt)) => Err(unwind),
            Err(_) => {
                self.specs.complained = true;
                Ok(None)
            }
            result => result,
        }
    }
}

impl Speaks for Shell {
    type Stop = Unwind;

    fn say(&mut self, what: Said) -> Flow<i32> {
        match what {
            Said::Text(name, text) => return write_out(self, name.as_bytes(), &text),
            Said::About(subject, reason) if reason.is_empty() => self.error(&subject),
            Said::About(subject, reason) => self.error_about(&subject, &reason),
            Said::Warning(subject, reason) => {
                self.complain(&[b"warning: ", &subject[..], b": ", reason.as_bytes()].concat());
            }
            Said::Usage(name, synopsis) => return Ok(usage(self, name, synopsis)),
            Said::Whole(text) => self.error_text(&text),
        }
        Ok(0)
    }
}

impl Completes for Shell {
    fn with_specs<T>(&mut self, use_them: impl FnOnce(&mut Specs) -> T) -> T {
        use_them(&mut self.specs)
    }

    fn settings(&self) -> Settings {
        self.typing.editor.settings.clone()
    }

    fn breaks(&self) -> Bytes {
        let breaks = self.value(b"COMP_WORDBREAKS");
        breaks.unwrap_or_else(|| BREAKS.to_vec())
    }

    fn alias(&self, name: &[u8]) -> Option<Bytes> {
        let own = self.aliases.get(name);
        own.filter(|_| self.toggles.is(Toggle::ProgCompAlias))
            .cloned()
    }

    fn known(&mut self, action: Action, word: &[u8]) -> Vec<Bytes> {
        let words = |names: &mut dyn Iterator<Item = &str>| {
            let names = names.map(|name| name.as_bytes().to_vec());
            names.collect::<Vec<_>>()
        };
        let sorted = |names: &mut dyn Iterator<Item = &str>| {
            let mut names = words(names);
            names.sort_unstable();
            names.dedup();
            names
        };
        let wants = |which: &dyn Fn(&Variable) -> bool| {
            let own = self.names();
            let own = own.filter(|name| self.variables.get(*name).is_some_and(which));
            with_start(own.cloned(), word)
        };
        match action {
            Action::Alias => with_start(self.aliases.keys().cloned(), word),
            Action::ArrayVar => {
                let is_list = |own: &Variable| matches!(own.value, Value::List(_));
                let is_list = |name: &Bytes| self.with_variable(name, is_list);
                let names = self.names();
                let names = names.filter(|name| is_list(name) == Some(true));
                with_start(names.cloned(), word)
            }
            Action::Builtin => sorted(&mut names(self)),
            Action::Enabled | Action::Disabled => {
                let mut names = sorted(&mut names(self));
                names.retain(|name| self.disabled.contains(name) == (action == Action::Disabled));
                names
            }
            Action::Export => wants(&|variable| variable.export),
            Action::Function => with_start(self.functions.keys().cloned(), word),
            Action::HelpTopic => words(&mut topics(self).iter().map(|topic| topic.name)),
            Action::Job => self.job_names(None),
            Action::Running => self.job_names(Some(false)),
            Action::Stopped => self.job_names(Some(true)),
            Action::Keyword => words(&mut keywords()),
            Action::SetOpt => sorted(&mut self.known_options().iter().map(|(_, name)| *name)),
            Action::Shopt => words(&mut crate::toggles::all_names()),
            Action::Signal => traps::conditions(),
            // `FUNCNAME` has no value outside a function.
            Action::Variable => {
                let calls = !self.calls.is_empty();
                wants(&|v| calls || v.own != Some(Own::Functions))
            }
            Action::Command => {
                let settings = self.typing.editor.settings.clone();
                self.command_names(word, &settings)
            }
            // The rules know these.
            _ => Vec::new(),
        }
    }

    fn hosts(&self) -> Vec<Bytes> {
        host_names(self.value(b"HOSTFILE"))
    }

    fn is_program(&self, path: &[u8]) -> bool {
        is_executable(path)
    }

    fn listed(&mut self, list: &[u8]) -> Flow<Vec<Bytes>> {
        let separators = self.value(b"IFS").unwrap_or_else(|| b" \t\n".to_vec());
        let mut fields = Vec::new();
        for text in list_words(list, &separators) {
            if !expands(&text) {
                fields.push(text);
                continue;
            }
            let mut input = Input::fragment(text.clone(), self.line);
            let Some(word) = Parser::new(&mut input, self).whole_words() else {
                self.error_about(&text, "bad substitution");
                continue;
            };
            // The names of files do not come from here.
            self.expand_into(&word, &mut fields, false)?;
        }
        Ok(fields)
    }

    fn found(&mut self, pattern: &[u8]) -> Vec<Bytes> {
        self.found_paths(&Text::pattern(pattern))
    }

    /// The words that a function leaves in `COMPREPLY`, and its status.
    fn call(&mut self, _: &Spec, function: &[u8], scene: &Scene) -> Flow<(Vec<Bytes>, i32)> {
        let Some(body) = self.functions.get(function).cloned() else {
            let message = [b"completion: function `", function, b"' not found"].concat();
            if scene.typed {
                self.complain(&message);
            } else {
                self.error(&message);
            }
            return Ok((Vec::new(), 1));
        };
        let words = [function, &scene.name, &scene.word, &scene.before];
        let words = words.map(<[u8]>::to_vec).to_vec();
        self.with_line(scene, false, |shell| {
            // A failure in it does not end the shell.
            let guarded = std::mem::replace(&mut shell.guarded, true);
            let result = Shell::call(shell, &body, words);
            shell.guarded = guarded;
            let status = shell.status;
            let names = shell.element_values(b"COMPREPLY");
            let is_map = shell.is_map(b"COMPREPLY");
            shell.variables.remove(&b"COMPREPLY"[..]);
            result?;
            Ok((if is_map { Vec::new() } else { names }, status))
        })
    }

    fn lines_of(&mut self, command: &[u8], scene: &Scene) -> Flow<Vec<Bytes>> {
        let mut text = [b"$(", command].concat();
        for word in [&scene.name, &scene.word, &scene.before] {
            text.push(b' ');
            text.extend(quote::single(word));
        }
        text.extend(b"\n)");
        let mut input = Input::fragment(text, self.line);
        let Some(word) = Parser::new(&mut input, self).whole_word() else {
            self.error_about(command, "syntax error in a command for completion");
            return Ok(Vec::new());
        };
        let text = self.with_line(scene, true, |shell| shell.expand_text(&word))?;
        let lines = text.split(|&b| b == b'\n');
        Ok(match text.is_empty() {
            true => Vec::new(),
            false => lines.map(<[u8]>::to_vec).collect(),
        })
    }

    fn matching(&self, pattern: &Text, names: &[Bytes]) -> Vec<bool> {
        let pattern = Pattern::new(pattern, self.rules(), &|| self.collation());
        names.iter().map(|name| pattern.matches(name)).collect()
    }

    fn directory(&mut self, word: &Word) -> (Bytes, Bytes) {
        directory_of(word, self)
    }

    fn home_of(&mut self, user: &[u8]) -> Option<Bytes> {
        match user {
            b"" => self.home(),
            user => bu_sys::shell::home_directory(user),
        }
    }

    fn quiet(&mut self, text: &[u8]) -> Bytes {
        self.quiet_text(text)
    }

    fn drop_ignored(&self, names: &mut Vec<Bytes>) {
        Shell::drop_ignored(self, names);
    }

    fn usual(&mut self, line: &[u8], point: usize, kind: Kind, command: bool) -> Option<Matches> {
        let settings = self.settings();
        let mut words = Words {
            shell: self,
            command,
            bare: false,
        };
        words.matches(line, point, kind, &settings)
    }

    fn has_own(&self, line: &[u8], point: usize) -> bool {
        self.has_offers(line, point)
    }

    fn own_words(&mut self, line: &[u8], point: usize, key: u8, how: u8) -> Flow<Option<Matches>> {
        self.offers(line, point, key, how)
    }

    fn finish(&mut self, line: &[u8], point: usize, found: &mut Matches) {
        let words = Words {
            shell: self,
            command: true,
            bare: false,
        };
        words.unquote_events(line, point, found);
    }
}

pub fn complete(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    rules::complete(shell, &args[1..])
}

pub fn compgen(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (names, status) = match rules::compgen(shell, &args[1..]) {
        Err(Unwind::Discard | Unwind::Abort | Unwind::Fatal) => return Ok(1),
        result => result?,
    };
    let lines = names.iter().flat_map(|name| [name, &b"\n"[..]].concat());
    let text: Bytes = lines.collect();
    Ok(write_out(shell, b"compgen", &text)?.max(status))
}

pub fn compopt(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    rules::compopt(shell, &args[1..])
}
