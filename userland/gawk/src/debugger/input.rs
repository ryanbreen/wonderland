//! Where the commands of the debugger come from, and where its own output goes.
use super::command::{Described, COMMANDS, TOPICS};
use crate::{raw, syntax};
use bu_prompt::{
    complete::{Kind, Matches},
    editor::Host,
    history::Entry,
    reader::{Reader, Signals, Typed},
    settings::{Settings, Switch},
    terminal::window,
};
use bu_sys::{
    handlers::caught,
    signal::{kill, sigaction, Sigaction, SIGINT},
    OpenFlags,
};
use std::{
    cell::Cell,
    collections::VecDeque,
    fs::{File, Permissions},
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    rc::Rc,
};

const HISTORY: &str = ".gawk_history";
const SETTINGS: &str = ".gawkrc";
pub(super) const STDOUT: &str = "/dev/stdout";

pub(super) struct Options {
    history_size: usize,
    pub(super) listsize: usize,
    pub(super) outfile: String,
    pub(super) prompt: String,
    save_history: bool,
    save_options: bool,
    /// Whether each instruction is shown before it runs.
    pub(super) trace: bool,
}
const NAMES: [&str; 7] = [
    "history_size",
    "listsize",
    "outfile",
    "prompt",
    "save_history",
    "save_options",
    "trace",
];
impl Options {
    fn get(&self, name: &str) -> Option<String> {
        let switch = |on| u8::from(on).to_string();
        Some(match name {
            "history_size" => self.history_size.to_string(),
            "listsize" => self.listsize.to_string(),
            "outfile" => format!("\"{}\"", self.outfile),
            "prompt" => format!("\"{}\"", self.prompt),
            "save_history" => switch(self.save_history),
            "save_options" => switch(self.save_options),
            "trace" => switch(self.trace),
            _ => return None,
        })
    }
    /// The option NAME as it is shown, or all of them.
    pub(super) fn shown(&self, name: Option<&str>) -> Result<Vec<String>, String> {
        let line = |name: &str| Some(format!("{name} = {}", self.get(name)?));
        match name {
            None => Ok(NAMES.iter().filter_map(|name| line(name)).collect()),
            Some(name) => line(name)
                .map(|line| vec![line])
                .ok_or_else(|| unknown(name)),
        }
    }
    /// Give the option NAME the value of TEXT. An output file is not opened here.
    pub(super) fn set(&mut self, name: &str, text: String) -> Result<(), String> {
        let count = || {
            let n = text.parse().ok().filter(|&n| n > 0);
            n.ok_or_else(|| String::from("error: invalid number"))
        };
        let switch = || match text.as_str() {
            "on" | "1" => Ok(true),
            "off" | "0" => Ok(false),
            _ => Err(format!("error: option: neither on nor off - `{text}'")),
        };
        match name {
            "history_size" => self.history_size = count()?,
            "listsize" => self.listsize = count()?,
            "outfile" => self.outfile = text,
            "prompt" => self.prompt = text,
            "save_history" => self.save_history = switch()?,
            "save_options" => self.save_options = switch()?,
            "trace" => self.trace = switch()?,
            _ => return Err(unknown(name)),
        }
        Ok(())
    }
}
fn unknown(name: &str) -> String {
    format!("error: option: invalid parameter - `{name}'")
}

struct Script {
    name: String,
    lines: VecDeque<String>,
    /// Whether the debugger ends with it.
    only: bool,
}

/// What came when a line was asked for.
pub(super) enum Got {
    Line(String),
    /// Standard input has ended, or nobody reads the output.
    End,
    /// The file that --debug names has ended.
    Done,
}

pub(super) struct Input {
    pub(super) options: Options,
    /// Whether a user types the commands.
    pub(super) terminal: bool,
    reader: Option<Reader>,
    scripts: Vec<Script>,
    /// The commands that were typed, for `save`.
    typed: Vec<String>,
    out: Rc<File>,
    /// The folder where the session started. The program can go to another one.
    folder: io::Result<PathBuf>,
    /// Whether the output is lost.
    deaf: bool,
}

/// Whether the interrupt key was hit since a count of it.
struct Interrupts(Cell<u32>);
impl Signals for Interrupts {
    fn interrupted(&self) -> bool {
        self.0.get() != caught(SIGINT)
    }
    fn clear(&self) {
        self.0.set(caught(SIGINT));
    }
}

/// The names that Tab completes.
pub(super) struct Names<'a> {
    pub(super) functions: &'a [Described],
    pub(super) files: &'a [String],
    pub(super) variables: Vec<&'a str>,
}
impl Host for Names<'_> {
    fn matches(&mut self, line: &[u8], point: usize, _: Kind, _: &Settings) -> Option<Matches> {
        let line = syntax(line.get(..point)?);
        let start = line.rfind([' ', '\t', ',', '@', '[']).map_or(0, |i| i + 1);
        let typed = &line[start..];
        let command = line.split_ascii_whitespace().next().unwrap_or_default();
        let commands = || COMMANDS.iter().map(|c| c.0).collect();
        let first = line[..start].trim_start().is_empty();
        let names: Vec<&str> = match super::command::named(command) {
            _ if first => commands(),
            Some("help") => commands(),
            Some("info") => TOPICS.to_vec(),
            Some("option") => NAMES.to_vec(),
            Some("enable") => vec!["once", "del"],
            Some("break" | "tbreak" | "clear" | "list" | "until") => {
                let functions = self.functions.iter().map(|f| f.name.as_str());
                functions
                    .chain(self.files.iter().map(String::as_str))
                    .collect()
            }
            Some("print" | "printf" | "display" | "watch" | "set") => self.variables.clone(),
            _ => return None,
        };
        let names = names.into_iter().filter(|name| name.starts_with(typed));
        let mut names: Vec<Vec<u8>> = names.map(raw).collect();
        names.sort_unstable();
        names.dedup();
        names.retain(|name| !name.is_empty());
        Some(Matches {
            start,
            typed: typed.len(),
            names,
            ready: true,
            suffix: b" ".to_vec(),
            ..Matches::default()
        })
    }
}

fn lines(text: &[u8]) -> VecDeque<String> {
    text.split_inclusive(|&b| b == b'\n')
        .map(|line| syntax(line.strip_suffix(b"\n").unwrap_or(line)))
        .collect()
}

/// What the file NAME of a session before this one has. Another user can have made it, so nothing
/// waits for a FIFO.
fn saved(name: &str) -> VecDeque<String> {
    let read = || -> io::Result<Vec<u8>> {
        let mut how = File::options();
        let mut file = how
            .read(true)
            .custom_flags(OpenFlags::NONBLOCK as i32)
            .open(name)?;
        let mut text = Vec::new();
        if file.metadata()?.is_file() {
            file.read_to_end(&mut text)?;
        }
        Ok(text)
    };
    lines(&read().unwrap_or_default())
}
/// Open the file NAME to write it again, for this user alone. The folder can be anyone's, so what
/// leads to a file of another name or of another user stays as it is.
fn private(name: &Path) -> io::Result<File> {
    let mut how = File::options();
    how.write(true)
        .mode(0o600)
        .custom_flags((OpenFlags::NOFOLLOW | OpenFlags::NONBLOCK) as i32);
    let file = match how.clone().create_new(true).open(name) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => how.open(name)?,
        new => return new,
    };
    let data = file.metadata()?;
    if !data.is_file() || data.nlink() > 1 || data.uid() != bu_sys::user_ids().1 {
        return Err(io::Error::other("it is not a file of this user alone"));
    }
    file.set_permissions(Permissions::from_mode(0o600))?;
    file.set_len(0)?;
    Ok(file)
}

impl Input {
    /// The commands come from standard input, or from SCRIPT if that has a name.
    pub(super) fn new(script: &std::ffi::OsStr) -> Result<Self, String> {
        use std::os::unix::ffi::OsStrExt;
        // Editing in place changes standard output.
        let out = io::stdout().as_fd().try_clone_to_owned();
        let out = out.map_err(|e| bu_diag::file_error(&e).to_string())?;
        let mut input = Self {
            options: Options {
                history_size: 100,
                listsize: 15,
                outfile: STDOUT.into(),
                prompt: "gawk> ".into(),
                save_history: true,
                save_options: true,
                trace: false,
            },
            terminal: script.is_empty() && bu_sys::isatty_fd(0),
            reader: None,
            scripts: Vec::new(),
            typed: Vec::new(),
            out: Rc::new(out.into()),
            folder: std::env::current_dir(),
            deaf: false,
        };
        if !script.is_empty() {
            input.open(&syntax(script.as_bytes()), true)?;
        }
        input.remember();
        if input.terminal {
            let mut reader = Reader::default();
            let messages = reader.configure("gawk");
            let _ = io::stderr().write_all(&messages);
            // One Tab shows what there is.
            reader
                .editor
                .settings
                .turn(Switch::ShowAllIfAmbiguous, true);
            for line in saved(HISTORY) {
                reader.history.push(Entry::new(&raw(&line), None));
            }
            input.reader = Some(reader);
        }
        Ok(input)
    }
    /// Take the options that a session before this one saved. The file is in the current folder,
    /// which can be anyone's, so nothing else in it counts, and it opens no file.
    fn remember(&mut self) {
        for line in saved(SETTINGS) {
            let known = super::command::Known {
                functions: &[],
                files: &[],
            };
            let read = super::command::parse(&line, &known);
            if let Ok(super::command::Command::Option(Some((name, Some(mut value))))) = read {
                // A prompt gives the terminal no commands.
                value.retain(|c| !c.is_ascii_control());
                if name != "outfile" {
                    let _ = self.options.set(&name, value);
                }
            }
        }
    }
    /// Write the history and the options, if a user typed the commands.
    pub(super) fn keep(&self) {
        let Some(reader) = &self.reader else { return };
        let mut failed = Vec::new();
        let mut write = |name: &str, text: Vec<u8>| {
            let folder = self.folder.as_ref().map_err(bu_diag::file_error);
            let written = folder.map(|folder| private(&folder.join(name)));
            let written = written.and_then(|file| {
                let written = file.and_then(|mut file| file.write_all(&text));
                written.map_err(|e| bu_diag::file_error(&e))
            });
            if let Err(e) = written {
                failed.push(format!("gawk: warning: cannot write `{name}': {e}"));
            }
        };
        if self.options.save_history {
            let past = reader
                .history
                .len()
                .saturating_sub(self.options.history_size);
            let last = reader.history.iter().skip(past);
            write(
                HISTORY,
                last.flat_map(|e| [&e.text[..], b"\n"].concat()).collect(),
            );
        }
        if self.options.save_options {
            let shown = self.options.shown(None).unwrap_or_default();
            let lines = shown.iter().map(|line| format!("option {line}\n"));
            write(SETTINGS, raw(&lines.collect::<String>()));
        }
        for line in failed {
            bu_sys::eprintln!("{line}");
        }
    }
    /// Write the commands that were typed, except those that save them.
    pub(super) fn save(&self, name: &str) -> Result<(), String> {
        if !self.terminal {
            return Err(format!("error: save: `{name}': command not permitted"));
        }
        let saves = |line: &&String| {
            let word = line.split_ascii_whitespace().next();
            word.and_then(super::command::named) == Some("save")
        };
        let text: String = self
            .typed
            .iter()
            .filter(|line| !saves(line))
            .map(|line| format!("{line}\n"))
            .collect();
        let shown = || -> Result<(), io::Error> { std::fs::write(path(name), raw(&text)) };
        shown().map_err(|e| {
            let why = bu_diag::file_error(&e);
            format!("error: could not open `{name}' for writing: {why}")
        })
    }
    /// Write what `dump` shows to the file NAME.
    pub(super) fn keep_dump(&self, name: &str, text: &str) -> Result<(), String> {
        std::fs::write(path(name), raw(text)).map_err(|e| {
            let why = bu_diag::file_error(&e);
            format!("error: could not open `{name}' for writing: {why}")
        })
    }
    /// Take the next commands from the file NAME.
    pub(super) fn open(&mut self, name: &str, only: bool) -> Result<(), String> {
        if self.scripts.iter().any(|script| script.name == name) {
            return Err(format!("error: source: `{name}': already sourced"));
        }
        let text = std::fs::read(path(name)).map_err(|e| {
            let why = bu_diag::file_error(&e);
            let error = if only { "" } else { "error: " };
            format!("{error}cannot open source file `{name}' for reading: {why}")
        })?;
        self.scripts.push(Script {
            name: name.to_owned(),
            lines: lines(&text),
            only,
        });
        Ok(())
    }
    /// The file that `source` reads the commands from.
    pub(super) fn script(&self) -> Option<&str> {
        let script = self.scripts.last()?;
        (!script.only).then_some(&script.name)
    }
    /// How many files the commands come from, one in the other, that have some left.
    pub(super) fn open_scripts(&mut self) -> usize {
        while matches!(self.scripts.last(), Some(s) if !s.only && s.lines.is_empty()) {
            self.scripts.pop();
        }
        self.scripts.len()
    }
    /// Another way to write where the debugger does.
    pub(super) fn aside(&self) -> Rc<File> {
        self.out.clone()
    }
    /// Go to the folder where the session started. One that is gone counts as this one, if this one
    /// is gone too.
    pub(super) fn go_back(&self) -> Result<(), String> {
        let gone = |e: &io::Error| bu_diag::file_error(e).to_string();
        let folder = self.folder.as_ref().map_err(gone);
        let went = folder.and_then(|to| std::env::set_current_dir(to).map_err(|e| gone(&e)));
        went.or_else(|e| std::env::current_dir().map_or(Ok(()), |_| Err(e)))
    }
    /// Take no more commands from it.
    pub(super) fn give_up(&mut self) {
        self.scripts.pop();
    }

    /// Whether a user types the next command.
    pub(super) fn asks(&self) -> bool {
        self.terminal && self.scripts.is_empty()
    }
    /// The next line. With `new`, it starts a command. The rest is as for `ask`.
    pub(super) fn line(&mut self, prompt: &str, names: &mut Names, new: bool, edited: bool) -> Got {
        while let Some(script) = self.scripts.last_mut() {
            if let Some(line) = script.lines.pop_front() {
                return Got::Line(line);
            }
            if script.only {
                return Got::Done;
            }
            self.scripts.pop();
            if !new {
                // What it started has to end in it.
                return Got::Line("end".into());
            }
        }
        if self.deaf {
            return Got::End;
        }
        let line = if self.terminal {
            self.ask(prompt, names, true, edited)
        } else {
            unbuffered()
        };
        match line {
            Some(line) => {
                if !line.trim().is_empty() {
                    self.typed.push(line.clone());
                }
                Got::Line(line)
            }
            None => Got::End,
        }
    }
    /// Remember the last command again, without its count.
    pub(super) fn repeat(&mut self) {
        let last = self.typed.last().and_then(|line| {
            let word = line.split_ascii_whitespace().next()?;
            Some(word.to_owned())
        });
        if let Some(word) = last {
            if let Some(reader) = &mut self.reader {
                reader.history.push(Entry::new(&raw(&word), None));
            }
            self.typed.push(word);
        }
    }
    /// Read a line at the terminal. Only one to KEEP goes into the history. If standard output is
    /// a file that is EDITED in place, it is the terminal until the line is there.
    pub(super) fn ask(
        &mut self,
        prompt: &str,
        names: &mut Names,
        keep: bool,
        edited: bool,
    ) -> Option<String> {
        if edited {
            self.swap_output();
        }
        let line = self.read(prompt, names, keep);
        if edited {
            self.swap_output();
        }
        line
    }
    fn read(&mut self, prompt: &str, names: &mut Names, keep: bool) -> Option<String> {
        let reader = self.reader.as_mut()?;
        let signals = Interrupts(Cell::new(caught(SIGINT)));
        let mut before = Sigaction::default_action();
        let _ = sigaction(SIGINT, Some(&Sigaction::counted()), Some(&mut before));
        let read = reader.read(&raw(prompt), names, &signals);
        let _ = sigaction(SIGINT, Some(&before), None);
        match read.ok()? {
            Typed::Line(line) => {
                if !keep && !line.trim_ascii().is_empty() {
                    reader.history.remove(reader.history.len() - 1);
                }
                Some(syntax(&line))
            }
            Typed::End => None,
            Typed::Interrupted => {
                let id = i32::try_from(std::process::id()).ok()?;
                let _ = kill(id, SIGINT);
                None
            }
        }
    }

    /// Write TEXT where the user sees it, whatever the program does with its output.
    pub(super) fn write(&mut self, text: &str) {
        self.write_bytes(&raw(text));
    }
    pub(super) fn write_bytes(&mut self, text: &[u8]) {
        if !self.deaf {
            self.deaf = (&*self.out).write_all(text).is_err();
        }
    }
    /// Let the terminal be standard output, or what was there before, which this gives back.
    fn swap_output(&mut self) {
        let now = io::stdout().as_fd().try_clone_to_owned();
        if let (Ok(now), Ok(())) = (now, bu_sys::launch::redirect(&*self.out, 1)) {
            self.out = Rc::new(now.into());
        }
    }
    /// How many lines are shown before the user is asked to go on.
    pub(super) fn page(&self) -> Option<usize> {
        self.asks().then(|| window().0.saturating_sub(1).max(1))
    }
}

fn path(name: &str) -> std::ffi::OsString {
    std::os::unix::ffi::OsStringExt::from_vec(raw(name))
}

/// A line of standard input, of which the program can read the rest.
fn unbuffered() -> Option<String> {
    let mut line = Vec::new();
    let mut byte = [0];
    loop {
        match bu_sys::shell::read(0, &mut byte) {
            Ok(1) if byte[0] == b'\n' => break,
            Ok(1) => line.push(byte[0]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            _ if line.is_empty() => return None,
            _ => break,
        }
    }
    Some(syntax(&line))
}
