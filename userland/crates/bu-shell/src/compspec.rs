//! The words that a person gives a command for its completion, which bash(1)
//! describes under Programmable Completion, and the built-ins `complete`,
//! `compgen`, and `compopt`.
use crate::{
    ast::Bytes,
    builtins::{names as builtin_names, usage, write_out},
    complete::{is_directory, unquoted, Place, Word},
    exec::is_executable,
    expand::Text,
    input::Input,
    parser::{keywords, Parser},
    pattern::Pattern,
    quote,
    shell::{Flow, Opt, Shell, Unwind},
    traps,
    variables::{Own, Value, Variable},
};
use bu_diag::TROUBLE;
use bu_prompt::functions::FUNCTIONS;
use std::{collections::BTreeMap, fs, rc::Rc};

/// A kind of words that the shell knows, with the letter of its option.
/// `complete -p` writes those with a letter first.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Alias,
    Builtin,
    Command,
    Directory,
    Export,
    File,
    Group,
    Job,
    Keyword,
    Service,
    User,
    Variable,
    ArrayVar,
    Binding,
    Disabled,
    Enabled,
    Function,
    HelpTopic,
    HostName,
    Running,
    SetOpt,
    Shopt,
    Signal,
    Stopped,
}
use Action::*;

const ACTIONS: [(Action, u8, &str); 24] = [
    (Alias, b'a', "alias"),
    (Builtin, b'b', "builtin"),
    (Command, b'c', "command"),
    (Directory, b'd', "directory"),
    (Export, b'e', "export"),
    (File, b'f', "file"),
    (Group, b'g', "group"),
    (Job, b'j', "job"),
    (Keyword, b'k', "keyword"),
    (Service, b's', "service"),
    (User, b'u', "user"),
    (Action::Variable, b'v', "variable"),
    (ArrayVar, 0, "arrayvar"),
    (Binding, 0, "binding"),
    (Disabled, 0, "disabled"),
    (Enabled, 0, "enabled"),
    (Function, 0, "function"),
    (HelpTopic, 0, "helptopic"),
    (HostName, 0, "hostname"),
    (Running, 0, "running"),
    (SetOpt, 0, "setopt"),
    (Shopt, 0, "shopt"),
    (Signal, 0, "signal"),
    (Stopped, 0, "stopped"),
];

/// The order in which the kinds give their words.
const ORDER: [Action; 24] = [
    Alias,
    ArrayVar,
    Binding,
    Builtin,
    Disabled,
    Enabled,
    Export,
    Function,
    Group,
    HelpTopic,
    HostName,
    Job,
    Keyword,
    Running,
    Service,
    SetOpt,
    Shopt,
    Signal,
    Stopped,
    User,
    Action::Variable,
    Command,
    File,
    Directory,
];

/// What `-o` can ask for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    BashDefault,
    Default,
    DirNames,
    FileNames,
    NoQuote,
    NoSort,
    NoSpace,
    PlusDirs,
}

const OPTIONS: [&str; 8] = [
    "bashdefault",
    "default",
    "dirnames",
    "filenames",
    "noquote",
    "nosort",
    "nospace",
    "plusdirs",
];

/// The options with a text, in the order in which `complete -p` has them.
const TEXTS: &[u8; 7] = b"GWPSXCF";

/// How the words for a command come about.
#[derive(Clone, Debug, Default)]
pub struct Spec {
    /// A bit for each of `ACTIONS`, and one for each of `OPTIONS`.
    actions: u32,
    options: u8,
    texts: [Option<Bytes>; TEXTS.len()],
}

impl Spec {
    fn is(&self, how: How) -> bool {
        self.options & 1 << how as u8 != 0
    }
    fn makes(&self, action: Action) -> bool {
        self.actions & 1 << action as u32 != 0
    }
    fn text(&self, letter: u8) -> Option<&Bytes> {
        let place = TEXTS.iter().position(|own| *own == letter)?;
        self.texts[place].as_ref()
    }
    /// Whether its words can be files from the start.
    fn has_files(&self) -> bool {
        let files = [File, Directory, Command];
        files.into_iter().any(|own| self.makes(own)) || self.text(b'G').is_some()
    }

    /// The command that makes this again.
    fn written(&self, name: &[u8]) -> Bytes {
        let mut text = b"complete".to_vec();
        for (index, name) in OPTIONS.iter().enumerate() {
            if self.options & 1 << index != 0 {
                text.extend(format!(" -o {name}").as_bytes());
            }
        }
        for (action, letter, name) in ACTIONS {
            if self.makes(action) {
                text.extend(match letter {
                    0 => format!(" -A {name}").into_bytes(),
                    _ => vec![b' ', b'-', letter],
                });
            }
        }
        for (letter, value) in TEXTS.iter().zip(&self.texts) {
            let Some(value) = value else { continue };
            text.extend([b' ', b'-', *letter, b' ']);
            text.extend(match letter {
                b'F' => value.clone(),
                _ => quote::single(value),
            });
        }
        text.push(b' ');
        text.extend(written_name(name));
        text.push(b'\n');
        text
    }
}

/// The names that stand for a command without a specification, for an empty
/// line, and for the first word of a command, with their letters.
pub const DEFAULT: &[u8] = b"_DefaultCmD_";
pub const EMPTY: &[u8] = b"_EmptycmD_";
pub const INITIAL: &[u8] = b"_InitialWorD_";
const SPECIAL: [(u8, &[u8]); 3] = [(b'D', DEFAULT), (b'E', EMPTY), (b'I', INITIAL)];

fn written_name(name: &[u8]) -> Bytes {
    match SPECIAL.iter().find(|(_, own)| *own == name) {
        Some((letter, _)) => vec![b'-', *letter],
        None if name.is_empty() => b"''".to_vec(),
        None => quote::word(name),
    }
}

/// The words that a function makes for the line of the editor now.
struct Now {
    /// The command, and the options that `compopt` changes.
    name: Bytes,
    options: u8,
    /// The quote that is open at the cursor.
    quote: Option<u8>,
}

/// The specifications of all commands.
#[derive(Default)]
pub struct Specs {
    all: BTreeMap<Bytes, Rc<Spec>>,
    now: Option<Now>,
    /// Whether a message was written while the editor had a line.
    pub complained: bool,
}

impl Specs {
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
    /// The specification for a command as it is typed, or for the name after
    /// its last slash.
    pub fn find(&self, name: &[u8]) -> Option<Rc<Spec>> {
        let short = name.rsplit(|&b| b == b'/').next().unwrap_or(name);
        let own = self.all.get(name).or_else(|| self.all.get(short));
        own.cloned()
    }
    pub fn get(&self, name: &[u8]) -> Option<Rc<Spec>> {
        self.all.get(name).cloned()
    }
}

/// The line for which the shell makes words. Without one it is empty.
#[derive(Clone, Debug)]
pub struct Scene {
    /// The first three arguments of a function or command.
    pub name: Bytes,
    pub word: Bytes,
    pub before: Bytes,
    /// `COMP_LINE`, `COMP_POINT`, `COMP_KEY`, and `COMP_TYPE`.
    pub line: Bytes,
    pub point: usize,
    pub key: u8,
    pub how: u8,
    /// `COMP_WORDS` and `COMP_CWORD`.
    pub words: Vec<Bytes>,
    pub current: Option<usize>,
    /// Whether this is for the line of the editor, where the word can have
    /// quotes, and the one that is open.
    pub typed: bool,
    pub quote: Option<u8>,
}

/// What a specification gave.
#[derive(Debug, Default)]
pub struct Made {
    pub names: Vec<Bytes>,
    pub options: u8,
    /// Whether they are files.
    pub files: bool,
    /// Whether the function asks to look for its command again.
    pub again: bool,
}

impl Made {
    pub fn is(&self, how: How) -> bool {
        self.options & 1 << how as u8 != 0
    }
}

/// The subjects of `help`: the built-ins, and parts of the language.
const TOPICS: [&str; 76] = [
    "%",
    "(( ... ))",
    ".",
    ":",
    "[",
    "[[ ... ]]",
    "alias",
    "bg",
    "bind",
    "break",
    "builtin",
    "caller",
    "case",
    "cd",
    "command",
    "compgen",
    "complete",
    "compopt",
    "continue",
    "coproc",
    "declare",
    "dirs",
    "disown",
    "echo",
    "enable",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "fc",
    "fg",
    "for",
    "for ((",
    "function",
    "getopts",
    "hash",
    "help",
    "history",
    "if",
    "jobs",
    "kill",
    "let",
    "local",
    "logout",
    "mapfile",
    "popd",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "readonly",
    "return",
    "select",
    "set",
    "shift",
    "shopt",
    "source",
    "suspend",
    "test",
    "time",
    "times",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unset",
    "until",
    "variables",
    "wait",
    "while",
    "{ ... }",
];

/// The variables that a function or command reads.
const LINE: [&str; 6] = [
    "COMP_LINE",
    "COMP_POINT",
    "COMP_KEY",
    "COMP_TYPE",
    "COMP_WORDS",
    "COMP_CWORD",
];

/// The names that start with a text.
fn with_start(names: impl Iterator<Item = Bytes>, start: &[u8]) -> Vec<Bytes> {
    let mut names: Vec<_> = names.filter(|name| name.starts_with(start)).collect();
    names.sort_unstable();
    names
}

/// A word as text, where a quote can be open already before it.
fn without_quote(word: &[u8], quote: Option<u8>) -> Bytes {
    let whole: Bytes = quote.into_iter().chain(word.iter().copied()).collect();
    unquoted(&whole)
}

/// The place after the last slash.
fn after_slash(path: &[u8]) -> usize {
    let slash = path.iter().rposition(|&b| b == b'/');
    slash.map_or(0, |at| at + 1)
}

/// The names of the services of the system.
fn services() -> Vec<Bytes> {
    let text = fs::read("/etc/services").unwrap_or_default();
    let lines = text.split(|&b| b == b'\n');
    let words = lines.flat_map(|line| {
        let line = line.split(|&b| b == b'#').next().unwrap_or(line);
        let words = line.split(u8::is_ascii_whitespace);
        let words = words.filter(|word| !word.is_empty());
        // The port comes second.
        let words = words.enumerate().filter(|(i, _)| *i != 1);
        words.map(|(_, word)| word.to_vec())
    });
    let mut names: Vec<_> = words.collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The words of the list that `-W` has. Characters that the shell would read
/// as syntax get a backslash, and a quote that has no end gets one.
fn list_words(list: &[u8], separators: &[u8]) -> Vec<Bytes> {
    let blank = |b: &u8| matches!(b, b' ' | b'\t' | b'\n');
    let mut words = Vec::new();
    let mut word: Option<Bytes> = None;
    let mut at = 0;
    while let Some(&b) = list.get(at) {
        if separators.contains(&b) {
            // Blanks in a row are one separator, and others are one each.
            if word.is_some() || !blank(&b) {
                words.push(word.take().unwrap_or_default());
            }
            at += 1;
            if blank(&b) {
                let more = list[at..].iter();
                at += more
                    .take_while(|b| blank(b) && separators.contains(b))
                    .count();
            }
            continue;
        }
        let own = word.get_or_insert_with(Vec::new);
        let next = list.get(at + 1);
        let end = match b {
            b'\'' | b'"' | b'`' | b'\\' => bu_prompt::expansion::after_quoted(list, at),
            b'$' if next == Some(&b'(') => bu_prompt::expansion::after_quoted(list, at),
            b'$' if next == Some(&b'{') => crate::complete::after_braces(list, at),
            _ => at + 1,
        };
        let part = &list[at..end];
        let quoted = b == b'$' && matches!(next, Some(b'\'' | b'"'));
        let syntax = b" \t\n;&|<>()#".contains(&b) || quoted;
        // A newline after a backslash would be gone.
        if b == b'\n' {
            own.extend(b"'\n'");
        } else {
            own.extend(syntax.then_some(b'\\'));
            own.extend(part);
        }
        let closed = part.len() > 1 && part.ends_with(&[b]);
        if matches!(b, b'\'' | b'"') && end == list.len() && !closed {
            own.push(b);
        }
        at = end;
    }
    words.extend(word);
    words
}

impl Shell {
    /// The words of `-W`, after its expansions.
    fn listed(&mut self, list: &[u8]) -> Flow<Vec<Bytes>> {
        let separators = self.value(b"IFS").unwrap_or_else(|| b" \t\n".to_vec());
        let words = list_words(list, &separators);
        let mut fields = Vec::new();
        // The names of files do not come from here.
        let globs = self.option(Opt::NoGlob);
        for text in words {
            if !text.iter().any(|b| b"\\\"'$`{~".contains(b)) {
                fields.push(text);
                continue;
            }
            let mut input = Input::fragment(text.clone(), self.line);
            let Some(word) = Parser::new(&mut input, self).whole_words() else {
                self.error_about(&text, "bad substitution");
                continue;
            };
            self.set_option(Opt::NoGlob as usize, true);
            let result = self.expand_fields(&word, &mut fields);
            self.set_option(Opt::NoGlob as usize, globs);
            result?;
        }
        Ok(fields)
    }

    /// The files whose names start with the word, without those that the
    /// caller does not want. In a line, the start can have expansions.
    /// `only` is whether they are directories.
    fn paths(&mut self, scene: &Scene, only: bool, wants: fn(&[u8]) -> bool) -> Vec<Bytes> {
        let settings = self.typing.editor.settings.clone();
        let (shown, directory, typed);
        if scene.typed {
            let line: Bytes = scene.quote.into_iter().chain(scene.word.clone()).collect();
            let place = Place::find(&line, b"");
            shown = unquoted(&line[place.start..place.tail]);
            let word = Word::new(&line, place, &settings);
            directory = word.directory(self).1;
            typed = word.typed;
        } else {
            // A function gives on the word that it got, which can have quotes
            // of its own. For files they can come twice.
            let quote = self.specs.now.as_ref().map(|now| now.quote);
            let mut word = match quote {
                Some(quote) => without_quote(&scene.word, quote),
                None => scene.word.clone(),
            };
            shown = word[..after_slash(&word)].to_vec();
            if let Some(quote @ Some(_)) = quote.filter(|_| !only) {
                word = without_quote(&word, quote);
            }
            let (start, end) = word.split_at(after_slash(&word));
            typed = end.to_vec();
            let name = start.strip_prefix(b"~").unwrap_or_default();
            let name = &name[..name.iter().position(|&b| b == b'/').unwrap_or(0)];
            let home = match name {
                _ if !start.starts_with(b"~") => None,
                b"" => self.home(),
                _ => bu_sys::shell::home_directory(name),
            };
            directory = match home {
                Some(home) => [&home[..], &start[name.len() + 1..]].concat(),
                None if quote.is_some() => self.quiet_text(start),
                None => start.to_vec(),
            };
        }
        let names = self.file_names(&directory, &typed, &settings).into_iter();
        let names = names.filter(|name| wants(&[&directory[..], name].concat()));
        names.map(|name| [&shown[..], &name].concat()).collect()
    }

    fn action(&mut self, action: Action, scene: &Scene) -> Vec<Bytes> {
        let word = if scene.typed {
            unquoted(&scene.word)
        } else {
            scene.word.clone()
        };
        let words = |names: &mut dyn Iterator<Item = &str>| {
            let names = names.map(|name| name.as_bytes().to_vec());
            names
                .filter(|name| name.starts_with(&word))
                .collect::<Vec<_>>()
        };
        let wants = |which: &dyn Fn(&Variable) -> bool| {
            let own = self.variables.iter();
            let own = own.filter(|(_, variable)| which(variable));
            with_start(own.map(|(name, _)| name.clone()), &word)
        };
        match action {
            Alias => with_start(self.aliases.keys().cloned(), &word),
            ArrayVar => {
                let is_list = |own: &Variable| matches!(own.value, Value::List(_));
                let is_list = |name: &Bytes| self.with_variable(name, is_list);
                let names = self.variables.keys();
                let names = names.filter(|name| is_list(name) == Some(true));
                with_start(names.cloned(), &word)
            }
            Binding => {
                let mut names = words(&mut FUNCTIONS.iter().map(|(name, _)| *name));
                names.sort_unstable();
                names
            }
            Builtin | Enabled => {
                let mut names = words(&mut builtin_names());
                names.sort_unstable();
                names.dedup();
                names
            }
            // No built-in can be turned off.
            Disabled => Vec::new(),
            Export => wants(&|variable| variable.export),
            Function => with_start(self.functions.keys().cloned(), &word),
            Group => {
                let groups = bu_sys::accounts::database::groups().into_iter();
                with_start(groups.map(|group| group.name), &word)
            }
            HelpTopic => words(&mut TOPICS.into_iter()),
            HostName => {
                // The word can start with the sign that the host follows.
                let sign = &word[..usize::from(word.starts_with(b"@"))];
                let names = self.host_names().into_iter();
                let names = names.map(|name| [sign, &name].concat());
                names.filter(|name| name.starts_with(&word)).collect()
            }
            Job | Running | Stopped => {
                let stopped = (action != Job).then_some(action == Stopped);
                let names = self.job_names(stopped).into_iter();
                names.filter(|name| name.starts_with(&word)).collect()
            }
            Keyword => words(&mut keywords()),
            Service => with_start(services().into_iter(), &word),
            SetOpt => {
                let mut names = words(&mut self.known_options().iter().map(|(_, name)| *name));
                names.sort_unstable();
                names
            }
            Shopt => words(&mut crate::toggles::all_names()),
            Signal => {
                let names = traps::conditions().into_iter();
                names.filter(|name| name.starts_with(&word)).collect()
            }
            User => {
                let users = bu_sys::accounts::database::users().into_iter();
                let (sign, start) = match word.strip_prefix(b"~") {
                    Some(start) => (&b"~"[..], start),
                    None => (&b""[..], &word[..]),
                };
                let names = with_start(users.map(|user| user.name), start).into_iter();
                names.map(|name| [sign, &name].concat()).collect()
            }
            // `FUNCNAME` has no value outside a function.
            Action::Variable => {
                let calls = !self.calls.is_empty();
                wants(&|v| calls || v.own != Some(Own::Functions))
            }
            Command if !word.contains(&b'/') => {
                let settings = self.typing.editor.settings.clone();
                self.command_names(&word, &settings)
            }
            Command => self.paths(scene, false, |path| {
                is_directory(path) || is_executable(path)
            }),
            File => self.paths(scene, false, |_| true),
            Directory => self.paths(scene, true, is_directory),
        }
    }

    /// Give a function or command what it knows of the line, run it, and
    /// take that back. A function can make words for another command.
    fn with_line<T>(
        &mut self,
        scene: &Scene,
        exports: bool,
        run: impl FnOnce(&mut Self) -> Flow<T>,
    ) -> Flow<T> {
        let old = LINE.map(|name| self.variables.remove(name.as_bytes()));
        let numbers = [scene.point, scene.key.into(), scene.how.into()];
        let numbers = numbers.map(|number| number.to_string().into_bytes());
        let text = [&scene.line].into_iter().chain(&numbers);
        for (name, value) in LINE.iter().zip(text) {
            self.set_default(name, value);
            self.variable(name.as_bytes()).export = exports;
        }
        if !exports {
            let words = (0..).zip(scene.words.iter().cloned()).collect();
            self.variable(b"COMP_WORDS").value = Value::List(words);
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

    /// The words that a function leaves in `COMPREPLY`, and its status.
    fn from_function(&mut self, function: &[u8], scene: &Scene) -> Flow<(Vec<Bytes>, i32)> {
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
            let result = shell.call(&body, words, Vec::new());
            shell.guarded = guarded;
            let status = shell.status;
            let names = shell.element_values(b"COMPREPLY");
            let is_map = shell.is_map(b"COMPREPLY");
            shell.variables.remove(&b"COMPREPLY"[..]);
            result?;
            Ok((if is_map { Vec::new() } else { names }, status))
        })
    }

    /// The lines that a command writes.
    fn from_command(&mut self, command: &[u8], scene: &Scene) -> Flow<Vec<Bytes>> {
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

    /// Take the words out that `-X` matches, or with `!` those that it does
    /// not. An `&` stands for the word that is being completed.
    fn filter(&self, names: &mut Vec<Bytes>, filter: &[u8], word: &[u8]) {
        let (inverse, filter) = match filter.strip_prefix(b"!") {
            Some(rest) => (true, rest),
            None => (false, filter),
        };
        if filter.is_empty() && !inverse {
            return;
        }
        let mut text = Text::default();
        let mut at = 0;
        while let Some(&b) = filter.get(at) {
            match (b, filter.get(at + 1)) {
                (b'\\', Some(&next)) => {
                    text.add(&[next], true);
                    at += 1;
                }
                (b'&', _) => text.add(word, true),
                _ => text.add(&[b], false),
            }
            at += 1;
        }
        let pattern = Pattern::new(&text, self.rules(), &|| self.collation());
        names.retain(|name| pattern.matches(name) == inverse);
    }

    /// Make the words of a specification.
    pub fn generate(&mut self, name: &[u8], spec: &Spec, scene: &Scene) -> Flow<Made> {
        let word = unquoted(&scene.word);
        let mut made = Made {
            files: spec.has_files(),
            options: spec.options,
            ..Made::default()
        };
        let names = &mut made.names;
        for action in ORDER {
            if spec.makes(action) {
                names.extend(self.action(action, scene));
            }
        }
        if let Some(pattern) = spec.text(b'G') {
            names.extend(self.found_paths(&Text::pattern(pattern)));
        }
        if let Some(list) = spec.text(b'W') {
            let list = self.listed(list)?.into_iter();
            names.extend(list.filter(|name| name.starts_with(&word)));
        }
        if let Some(function) = spec.text(b'F') {
            let outer = self.specs.now.take();
            if scene.typed {
                self.specs.now = Some(Now {
                    name: name.to_vec(),
                    options: spec.options,
                    quote: scene.quote,
                });
            }
            let result = self.from_function(function, scene);
            let now = std::mem::replace(&mut self.specs.now, outer);
            made.options = now.map_or(spec.options, |now| now.options);
            let (own, status) = result?;
            if status == 124 {
                made.again = true;
                return Ok(made);
            }
            names.extend(own);
        }
        if let Some(command) = spec.text(b'C') {
            names.extend(self.from_command(command, scene)?);
        }
        if let Some(filter) = spec.text(b'X') {
            self.filter(names, filter, &word);
        }
        let ends = [spec.text(b'P'), spec.text(b'S')];
        if ends.iter().any(Option::is_some) {
            let [start, end] = ends.map(|text| text.cloned().unwrap_or_default());
            for name in names.iter_mut() {
                *name = [&start[..], name, &end].concat();
            }
        }
        if made.is(How::PlusDirs) || made.is(How::DirNames) && made.names.is_empty() {
            made.names.extend(self.paths(scene, true, is_directory));
            made.files = true;
        }
        made.files |= made.is(How::FileNames);
        Ok(made)
    }
}

// The built-ins.

const LETTERS: &[u8] = b"abcdefgjksuv";
const COMPLETE: &str = "[-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] \
                        [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] \
                        [-S suffix] [name ...]";
const COMPGEN: &str = "[-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] \
                       [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]";
const COMPOPT: &str = "[-o|+o option] [-DEI] [name ...]";

/// The options of a built-in: a specification, the letters without a value,
/// and the operands.
struct Parsed<'a> {
    spec: Spec,
    flags: Bytes,
    names: &'a [Bytes],
}

fn option_index(shell: &Shell, command: &str, name: &[u8]) -> Result<usize, i32> {
    let place = OPTIONS.iter().position(|own| own.as_bytes() == name);
    place.ok_or_else(|| {
        let subject = [command.as_bytes(), b": ", name].concat();
        shell.error_about(&subject, "invalid option name");
        TROUBLE.into()
    })
}

fn parse<'a>(
    shell: &Shell,
    args: &'a [Bytes],
    flags: &[u8],
    synopsis: &str,
) -> Result<Parsed<'a>, i32> {
    let command = std::str::from_utf8(&args[0]).unwrap_or("complete");
    let refuse = |letter: u8, reason: &str| {
        let subject = [command.as_bytes(), b": -", &[letter]].concat();
        shell.error_about(&subject, reason);
        Err(usage(shell, command, synopsis))
    };
    let mut parsed = Parsed {
        spec: Spec::default(),
        flags: Vec::new(),
        names: &args[1..],
    };
    while let Some((word, rest)) = parsed.names.split_first() {
        let Some(mut group) = word.strip_prefix(b"-").filter(|group| !group.is_empty()) else {
            break;
        };
        parsed.names = rest;
        if group == b"-" {
            break;
        }
        while let Some((&letter, after)) = group.split_first() {
            group = after;
            if let Some(place) = LETTERS.iter().position(|own| *own == letter) {
                parsed.spec.actions |= 1 << place;
                continue;
            }
            if flags.contains(&letter) {
                parsed.flags.push(letter);
                continue;
            }
            if !b"oA".contains(&letter) && !TEXTS.contains(&letter) {
                return refuse(letter, "invalid option");
            }
            let value = if !group.is_empty() {
                std::mem::take(&mut group).to_vec()
            } else if let Some((value, rest)) = parsed.names.split_first() {
                parsed.names = rest;
                value.clone()
            } else {
                return refuse(letter, "option requires an argument");
            };
            match letter {
                b'o' => {
                    let index = option_index(shell, command, &value)?;
                    parsed.spec.options |= 1 << index;
                }
                b'A' => {
                    let place = ACTIONS.iter().position(|(.., own)| own.as_bytes() == value);
                    let Some(place) = place else {
                        let subject = [command.as_bytes(), b": ", &value].concat();
                        shell.error_about(&subject, "invalid action name");
                        return Err(TROUBLE.into());
                    };
                    parsed.spec.actions |= 1 << place;
                }
                _ => {
                    // Text that is not a name could mean more in `complete -p`.
                    let strange = |b: &u8| b"|&;()<>$`\\\"' \t\n".contains(b);
                    if letter == b'F' && value.iter().any(strange) {
                        let subject = [command.as_bytes(), b": `", &value, b"'"].concat();
                        shell.error_about(&subject, "not a valid identifier");
                        return Err(TROUBLE.into());
                    }
                    let place = TEXTS.iter().position(|own| *own == letter);
                    parsed.spec.texts[place.unwrap_or(0)] = Some(value);
                }
            }
        }
    }
    Ok(parsed)
}

/// The name that `-D`, `-E`, or `-I` asks for.
fn special_name(flags: &[u8]) -> Option<Bytes> {
    let found = SPECIAL.iter().find(|(letter, _)| flags.contains(letter));
    found.map(|(_, name)| name.to_vec())
}

fn missing(shell: &Shell, command: &str, name: &[u8]) -> i32 {
    let subject = [command.as_bytes(), b": ", name].concat();
    shell.error_about(&subject, "no completion specification");
    1
}

pub fn complete(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let parsed = match parse(shell, args, b"prDEI", COMPLETE) {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let own = special_name(&parsed.flags).map(|name| vec![name]);
    let names = own.as_deref().unwrap_or(parsed.names);
    let mut status = 0;
    if parsed.flags.contains(&b'p') || args.len() == 1 {
        let mut text = Vec::new();
        if names.is_empty() {
            let all = shell.specs.all.iter();
            text = all.flat_map(|(name, spec)| spec.written(name)).collect();
        }
        for name in names {
            match shell.specs.all.get(name) {
                Some(spec) => text.extend(spec.written(name)),
                None => status = missing(shell, "complete", name),
            }
        }
        return Ok(write_out(shell, b"complete", &text)?.max(status));
    }
    if parsed.flags.contains(&b'r') {
        if names.is_empty() || shell.specs.all.is_empty() {
            shell.specs.all.clear();
            return Ok(0);
        }
        for name in names {
            if shell.specs.all.remove(name).is_none() {
                status = missing(shell, "complete", name);
            }
        }
        return Ok(status);
    }
    if names.is_empty() {
        return Ok(usage(shell, "complete", COMPLETE));
    }
    let spec = Rc::new(parsed.spec);
    for name in names {
        shell.specs.all.insert(name.clone(), spec.clone());
    }
    Ok(0)
}

pub fn compgen(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let parsed = match parse(shell, args, b"", COMPGEN) {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if args.len() == 1 {
        return Ok(0);
    }
    let spec = parsed.spec;
    for letter in *b"FC" {
        if spec.text(letter).is_some() {
            let option = format!("-{} option may not work as you expect", letter as char);
            shell.error_about(b"compgen: warning", &option);
        }
    }
    let scene = Scene {
        name: args[0].clone(),
        word: parsed.names.first().cloned().unwrap_or_default(),
        before: Bytes::new(),
        line: Bytes::new(),
        point: 0,
        key: 0,
        how: 0,
        words: Vec::new(),
        current: None,
        typed: false,
        quote: None,
    };
    let made = match shell.generate(b"compgen", &spec, &scene) {
        Err(Unwind::Discard | Unwind::Abort | Unwind::Fatal) => return Ok(1),
        made => made?,
    };
    let mut names = made.names;
    if names.is_empty() && !made.again && spec.is(How::Default) {
        names = shell.paths(&scene, false, |_| true);
    }
    let text: Bytes = names
        .iter()
        .flat_map(|name| [name, &b"\n"[..]].concat())
        .collect();
    let status = write_out(shell, b"compgen", &text)?;
    let asked = spec.actions != 0 || spec.options != 0 || spec.texts.iter().any(Option::is_some);
    Ok(status.max((asked && names.is_empty()).into()))
}

pub fn compopt(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (mut on, mut off, mut flags) = (0, 0, Vec::new());
    let mut rest = &args[1..];
    while let Some((word, after)) = rest.split_first() {
        let sign = word.first().copied().unwrap_or(0);
        if !b"-+".contains(&sign) || word.len() < 2 {
            break;
        }
        rest = after;
        if word == b"--" {
            break;
        }
        let mut group = &word[1..];
        while let Some((&letter, after)) = group.split_first() {
            group = after;
            if b"DEI".contains(&letter) && sign == b'-' {
                flags.push(letter);
                continue;
            }
            let value = if letter != b'o' {
                Err("invalid option")
            } else if !group.is_empty() {
                Ok(std::mem::take(&mut group))
            } else if let Some((value, after)) = rest.split_first() {
                rest = after;
                Ok(&value[..])
            } else {
                Err("option requires an argument")
            };
            let value = match value {
                Ok(value) => value,
                Err(reason) => {
                    shell.error_about(&[b"compopt: ", &[sign, letter][..]].concat(), reason);
                    return Ok(usage(shell, "compopt", COMPOPT));
                }
            };
            let index = match option_index(shell, "compopt", value) {
                Ok(index) => index,
                Err(status) => return Ok(status),
            };
            *(if sign == b'-' { &mut on } else { &mut off }) |= 1 << index;
        }
    }
    let own = special_name(&flags).map(|name| vec![name]);
    let names = own.as_deref().unwrap_or(rest);
    let line = |options: u8, name: &[u8]| {
        let mut text = b"compopt".to_vec();
        for (index, own) in OPTIONS.iter().enumerate() {
            let sign = if options & 1 << index != 0 { '-' } else { '+' };
            text.extend(format!(" {sign}o {own}").as_bytes());
        }
        text.push(b' ');
        text.extend(written_name(name));
        text.push(b'\n');
        text
    };
    let shows = on | off == 0;
    let mut text = Vec::new();
    let mut status = 0;
    if names.is_empty() {
        let Some(Now { name, options, .. }) = &mut shell.specs.now else {
            shell.error(b"compopt: not currently executing completion function");
            return Ok(1);
        };
        *options = (*options | on) & !off;
        if shows {
            text = line(*options, name);
        }
    }
    for name in names {
        let Some(spec) = shell.specs.all.get_mut(name) else {
            status = missing(shell, "compopt", name);
            continue;
        };
        if shows {
            text.extend(line(spec.options, name));
        } else {
            let spec = Rc::make_mut(spec);
            spec.options = (spec.options | on) & !off;
        }
    }
    Ok(write_out(shell, b"compopt", &text)?.max(status))
}
