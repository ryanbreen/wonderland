//! Command execution, POSIX.1-2024 XCU 2.9.
use crate::{
    ast::*,
    builtins::{self, number, Builtin},
    complete::is_directory,
    directory,
    expand::written_all,
    help,
    input::Input,
    jobs::Job,
    options,
    parser::{is_name, Parser, SyntaxError, UNEXPECTED},
    pattern::Pattern,
    quote,
    scope::Given,
    script::Script,
    shell::{write_all, Call, Flow, Frame, Function, Opt, Shell, Substitution, Unwind, Variable},
    toggles::Toggle,
    traps::{Session, DEBUG, ERR},
    variables::{split_reference, Item as Member, Place, BAD_SUBSCRIPT, NEEDS_SUBSCRIPT},
};
use bu_diag::{file_error, CANNOT_EXECUTE, FAILURE, NOT_FOUND, TROUBLE};
pub use bu_jobs::path::{candidates, is_executable, search, Found};
use bu_sys::{
    screen::poll_input,
    shell::{self as sys, Fork},
    signal::{SignalSet, SIGCHLD, SIGINT},
    terminal_attributes,
};
use std::{
    borrow::Cow,
    collections::VecDeque,
    ffi::{CString, OsStr},
    fs,
    io::{self, ErrorKind, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, IntoRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
    rc::Rc,
    time::Duration,
};

/// sh(1p) gives this status when the shell cannot read its commands.
const READ_ERROR: i32 = 128;

/// What reading a terminal that is gone fails with.
const EIO: i32 = 5;

/// What reading a descriptor that is closed fails with.
const EBADF: i32 = 9;

/// The turn of a loop, or the command of a script, from which on the shell
/// keeps memory for more of them.
const LONG_LOOP: u64 = 100;

/// The assignments before a command, each with the variable that it is to.
struct Before<'a> {
    all: Vec<(Bytes, &'a Assignment)>,
    /// How many functions run where the variables belong, and the number of
    /// the command, which for a function is 0.
    depth: usize,
    command: u64,
}

/// `[key]=value` or `[key]+=value`.
fn assigned_element(key: &[u8], append: bool, value: &[u8]) -> Bytes {
    let sign: &[u8] = if append { b"]+=" } else { b"]=" };
    [b"[", key, sign, value].concat()
}

/// A subscript as it is in the source, with its quotes.
fn written_subscript(parts: &[Part]) -> Bytes {
    let written = |part: &Part| match part {
        Part::Quoted(text) => match &text[..] {
            [b] => vec![b'\\', *b],
            _ => [b"'", &text[..], b"'"].concat(),
        },
        _ => written_all(std::slice::from_ref(part)),
    };
    parts.iter().flat_map(written).collect()
}

/// About how an element was written, for a message.
fn written_element(element: &Element) -> Bytes {
    match element {
        Element::Word(word) => written_all(&word.0),
        Element::Keyed {
            subscript,
            append,
            value,
        } => assigned_element(&written_all(subscript), *append, &written_all(&value.0)),
    }
}

/// Whether all of a list is the name of a job, as in `%1 &`.
fn names_job(and_or: &AndOr) -> bool {
    let [command] = &and_or.first.commands[..] else {
        return false;
    };
    let Kind::Simple(simple) = &command.kind else {
        return false;
    };
    let named = match simple.words.first() {
        Some(Argument::Word(word)) => {
            matches!(word.0.first(), Some(Part::Lit(text)) if text.starts_with(b"%"))
        }
        _ => false,
    };
    named && and_or.rest.is_empty() && !and_or.first.bang
}

/// Whether the standard input is a terminal that has gone away, as when a connection is cut.
pub fn terminal_is_gone() -> bool {
    let error = terminal_attributes(std::io::stdin().as_fd()).err();
    error.is_some_and(|error| error.raw_os_error() == Some(EIO))
}

/// What a command that is not a special built-in runs.
enum Run {
    Function(Function),
    Builtin(&'static Builtin),
    File,
}

/// How a simple command is looked up.
#[derive(Clone, Copy, PartialEq)]
pub enum Lookup {
    All,
    /// `command` skips functions, and a special built-in is then ordinary.
    NoFunctions,
    /// `builtin` skips files too.
    Builtins,
}

impl Shell {
    /// Read and run commands to the end of the input.
    pub fn run(&mut self, input: &mut Input, label: &str) -> Flow {
        if self.dash {
            return crate::dash::run(self, input);
        }
        input.runs = self.bash;
        if !self.bash {
            return self.run_input(input, label);
        }
        self.with_history(input, |shell, input| shell.run_input(input, label))
    }

    fn run_input(&mut self, input: &mut Input, label: &str) -> Flow {
        let typed = self.interactive && (input.is_stdin() || input.again);
        // The history of bash gets each line when it is read.
        let kept = typed && !self.bash;
        // How much of the entry the history has.
        let mut recorded = 0;
        let mut pushed = false;
        loop {
            if kept && input.at_line() {
                self.settle_history();
                recorded = 0;
            }
            self.count_turn();
            if self.bash && (typed || self.option(Opt::HistExpand)) {
                self.line = input.line.saturating_sub(1);
            }
            let command = Parser::new(input, self).complete_command();
            if let Some(unwind) = self.unwind.take() {
                input.resume();
                if typed && self.bash {
                    // The line that the interrupt ended counts as well.
                    input.line += 1;
                }
                return Err(unwind);
            }
            if let Some(error) = &input.failed {
                if self.interactive && error.raw_os_error() == Some(EIO) {
                    self.wait_for_hangup()?;
                }
                // Without a standard input there are no commands.
                let closed = error.raw_os_error() == Some(EBADF) && sys::access(0).is_err();
                if self.bash && input.own && closed {
                    self.status = 0;
                    return Ok(());
                }
                // What was read with the failure does not run either.
                self.line = input.line;
                if self.bash && input.own {
                    self.say_unread(error);
                    self.status = TROUBLE.into();
                } else {
                    self.error_about(b"read error", &file_error(error));
                    self.status = READ_ERROR;
                }
                return Err(Unwind::Abort);
            }
            if command.is_err() {
                input.line += usize::from(input.newline_waits());
                input.discard_line();
            }
            if kept && input.entry.len() > recorded {
                if recorded > 0 {
                    self.forget_current();
                }
                recorded = input.entry.len();
                let function = matches!(&command, Ok(Some(list)) if list.defines());
                self.record(&input.entry, function);
            }
            match command {
                Ok(None) => {
                    // On macOS the terminal can still answer then, but the signal is there.
                    if typed && (self.traps.is_hung_up() || terminal_is_gone()) {
                        self.wait_for_hangup()?;
                    }
                    break;
                }
                Ok(Some(list)) => {
                    let outer = self.levels == 0 && !self.starting && label.is_empty();
                    if self.skips() || list.0.is_empty() {
                        // An empty line is that one command too.
                        if outer && self.option(Opt::OneCommand) {
                            return Err(Unwind::Exit);
                        }
                        continue;
                    }
                    input.ran = true;
                    // An end of the input that ended this command does not end the shell.
                    if typed && !self.bash {
                        input.reopen();
                    }
                    // The commands of a script count too, but not those of
                    // a file that it runs.
                    let own = self.bash && !self.session && outer;
                    self.entries += usize::from(typed || own);
                    if typed && self.bash {
                        self.runs_typed = true;
                        self.line = input.line.saturating_sub(1);
                        self.show_start_prompt();
                    }
                    if !self.bash {
                        self.jobs.warned = self.jobs.warned.saturating_sub(1);
                    }
                    // The last command of `-c` can take the shell's place.
                    let tail = label == "-c" && input.ended();
                    let result = self.list(&list, tail);
                    self.runs_typed &= !typed;
                    match result {
                        Err(Unwind::Abort) if self.interactive => {}
                        // `command` excuses an error of `eval` or `.`, but not
                        // one in the commands that they run.
                        Err(Unwind::Abort) => return Err(Unwind::Fatal),
                        // The status is that of the error. A subshell ends.
                        Err(Unwind::Discard) if self.subshells == 0 => {}
                        // The copy that `push` started goes on here, but not with a script.
                        Err(Unwind::Interrupt) if std::mem::take(&mut self.pushed) => {
                            self.subshells = 0;
                            let script = self.levels == 0 && label.is_empty();
                            if script && !input.is_stdin() {
                                return Err(Unwind::Exit);
                            }
                            pushed = !input.is_stdin();
                        }
                        result => result?,
                    }
                    if outer && self.option(Opt::OneCommand) {
                        return Err(Unwind::Exit);
                    }
                }
                Err(error) => {
                    let light = error.light && self.bash && !self.watched();
                    // The end of the input inside quotes leaves the status of
                    // the command before it, which ends a script.
                    let own = self.bash && self.levels == 0 && matches!(label, "" | "-c");
                    let stays = own && error.in_quotes && !light && self.status != 0;
                    self.syntax_error(&error, label);
                    if !stays {
                        self.status = if light { FAILURE } else { TROUBLE }.into();
                    }
                    input.ran = true;
                    if light {
                        continue;
                    }
                    if self.bash && self.watched() {
                        return Err(Unwind::Exit);
                    }
                    // A quote that `eval` leaves open ends only that, in POSIX mode too.
                    if self.bash && label == "eval" && error.in_quotes {
                        return Ok(());
                    }
                    if !self.interactive {
                        return Err(Unwind::Abort);
                    }
                    // It ends a file, but not the session.
                    if self.bash && !typed {
                        return Ok(());
                    }
                    // Nor does one that left it without its rest.
                    if !self.bash {
                        input.reopen();
                    }
                }
            }
        }
        if pushed {
            return Err(Unwind::Exit);
        }
        // What a startup file left is the status of commands that do nothing.
        if !(input.ran || input.own && self.bash) {
            self.status = 0;
        }
        Ok(())
    }

    /// Say that bash cannot read its commands.
    pub fn say_unread(&self, error: &std::io::Error) {
        let reason = file_error(error);
        let text = b": error reading input file: ";
        self.error_text(&[self.short_name(), text, reason.as_bytes(), b"\n"].concat());
    }

    /// When a terminal goes away, reading fails or ends a moment before SIGHUP comes,
    /// which ends the shell and its jobs in the way that they expect.
    pub fn wait_for_hangup(&mut self) -> Flow {
        for _ in 0..50 {
            if self.traps.interrupting().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        self.traps.drop_hangup();
        self.run_traps()
    }

    pub fn syntax_error(&mut self, error: &SyntaxError, label: &str) {
        let mut prefix = self.shown_source().to_vec();
        let own = self.bash && self.session;
        // At a prompt a message names the file that has the error, and the
        // shell without its folder.
        let file = own && label.is_empty() && !self.scripts.is_empty();
        if own {
            prefix = self.short_name().to_vec();
        }
        if file {
            prefix.extend([b": ", &self.source[..]].concat());
        }
        if !label.is_empty() && (!own || self.prompts) {
            prefix.extend(format!(": {label}").as_bytes());
        }
        let lines = file || !self.session || self.prompts;
        let gnu = self.toggles.is(Toggle::GnuErrors);
        let start = |line: usize| {
            let place = match (lines, gnu) {
                (false, _) => ": ".to_owned(),
                (_, true) => format!(":{line}: "),
                _ => format!(": line {line}: "),
            };
            [&prefix[..], place.as_bytes()].concat()
        };
        let mut text = Vec::new();
        // After `set -e` the first line of bash is its last.
        let brief = self.bash && self.watched();
        for (line, message) in &error.reasons {
            text.extend([&start(*line)[..], message, b"\n"].concat());
            if brief {
                return self.error_text(&text);
            }
        }
        let prefix = start(error.line);
        let token = error.message.strip_prefix(UNEXPECTED);
        if let Some(token) = token.and_then(|token| token.strip_suffix(b"'")) {
            text.extend([&prefix[..], UNEXPECTED, &self.readable(token), b"'\n"].concat());
        } else {
            text.extend([&prefix[..], &error.message, b"\n"].concat());
        }
        if let Some(source) = error.source.as_ref().filter(|_| lines && !brief) {
            text.extend([&prefix[..], b"`", source, b"'\n"].concat());
        }
        self.error_text(&text);
    }

    /// Whether `set -n` is in effect, also for commands that were already read.
    /// An interactive shell ignores it, and so do its subshells. A shell that
    /// lists its strings runs nothing, whatever the option says.
    pub fn skips(&self) -> bool {
        self.strings.is_some() || self.option(Opt::NoExec) && !self.session
    }

    /// Run a list. With `tail`, the process ends after it.
    pub fn list(&mut self, list: &List, tail: bool) -> Flow {
        let last = list.0.len().wrapping_sub(1);
        for (i, item) in list.0.iter().enumerate() {
            if self.skips() {
                break;
            }
            let result = if item.background {
                self.settling_stops(|shell| shell.run_background(item))
            } else {
                self.and_or(&item.and_or, tail && i == last)
            };
            if last > 0 {
                self.left(result)?;
            } else {
                return result;
            }
        }
        self.check_end()
    }

    /// The result of a part of several commands. An interrupt that leaves the
    /// others is the status of them all, whatever a pipeline had.
    fn left(&mut self, result: Flow) -> Flow {
        let interrupt = 128 + SIGINT;
        let thrown = matches!(result, Err(Unwind::Interrupt)) && self.bash;
        if thrown && self.interrupted {
            self.status = interrupt;
            self.statuses = vec![interrupt];
        }
        result
    }

    fn and_or(&mut self, list: &AndOr, tail: bool) -> Flow {
        if list.rest.is_empty() {
            return self.pipeline(&list.first, tail);
        }
        let result = self.joined(list, tail);
        self.left(result)
    }

    fn joined(&mut self, list: &AndOr, tail: bool) -> Flow {
        // `set -e` watches only the last pipeline.
        self.guard(|shell| shell.pipeline(&list.first, false))?;
        for (i, (and, pipeline)) in list.rest.iter().enumerate() {
            if self.skips() {
                break;
            }
            if (self.status == 0) != *and {
                continue;
            }
            if i + 1 == list.rest.len() {
                self.pipeline(pipeline, tail)?;
            } else {
                self.guard(|shell| shell.pipeline(pipeline, false))?;
            }
        }
        self.check_end()
    }

    /// Run the commands of `eval`, a file, or a trap, which the traces of
    /// bash show as one level deeper.
    pub fn run_inside(&mut self, input: &mut Input, label: &str) -> Flow {
        let levels = self.levels;
        self.levels += usize::from(self.bash);
        let excused = std::mem::replace(&mut self.excused, self.guarded);
        let in_builtin = std::mem::take(&mut self.in_builtin);
        let (line, running) = (self.line, self.bash.then(|| self.running.clone()));
        let result = self.undone(|shell| shell.run(input, label));
        if let Some(running) = running {
            // A trap that comes next is about the command that ran them.
            (self.line, self.running) = (line, running);
            self.returned = self.returned.map(|_| line);
        }
        self.in_builtin = in_builtin;
        self.excused = excused;
        self.levels = levels;
        result
    }

    /// Run commands that are a text of their own. In bash the redirections of their `exit` end
    /// before the action for EXIT runs.
    pub fn undone(&mut self, run: impl FnOnce(&mut Self) -> Flow) -> Flow {
        let scope = self.saved.len();
        let result = run(self);
        if self.bash && matches!(result, Err(Unwind::Exit)) {
            self.restore(scope);
        }
        result
    }

    /// Run commands whose failure is an answer.
    #[inline(never)]
    fn guard(&mut self, run: impl FnOnce(&mut Self) -> Flow) -> Flow {
        let outer = std::mem::replace(&mut self.guarded, true);
        let result = run(self);
        self.guarded = outer;
        result
    }

    /// Run the traps that a finished command kept waiting, and then apply
    /// `set -e` to it.
    pub fn check(&mut self) -> Flow {
        self.check_for(self.traps.pseudo, false)
    }

    /// The same, with the trap for ERR only if it was there already when the
    /// command began, which can be a function that sets it.
    fn check_for(&mut self, watched: bool, simple: bool) -> Flow {
        self.check_signals()?;
        if self.status != 0 && !self.guarded {
            if watched {
                self.run_pseudo(ERR)?;
            }
            if self.option(Opt::ErrExit) {
                self.run_failure_action(simple);
                return Err(Unwind::Exit);
            }
        }
        Ok(())
    }

    fn check_signals(&mut self) -> Flow {
        if !self.traps.handles_any() || !self.bash && self.traps.has_none() {
            return Ok(());
        }
        let waits = self.dash && self.trapped.is_some() && self.traps.is_calm();
        if !waits {
            self.run_traps()?;
        }
        Ok(())
    }

    /// Act on the signals that came with a subshell of dash, once a command is over that has more
    /// in it than that. The other shells do so after the subshell.
    pub fn check_end(&mut self) -> Flow {
        if self.dash {
            self.check_signals()?;
        }
        Ok(())
    }

    /// Remember the status of a command that is a pipeline of its own.
    fn alone(&mut self) {
        if std::mem::take(&mut self.halted) {
            return;
        }
        self.statuses.clear();
        self.statuses.push(self.status);
    }

    /// Run the action for DEBUG before a command. False means that the action
    /// refuses the command.
    #[inline(never)]
    fn before(&mut self, command: &Command) -> Flow<bool> {
        if let (Some(text), None) = (&command.text, &self.trapped) {
            self.running = Some(text.clone());
        }
        self.ask_debug()
    }

    /// With `shopt -s extdebug`, the status of the action decides: 0 goes on,
    /// 2 returns from the function, and any other skips the command.
    fn ask_debug(&mut self) -> Flow<bool> {
        if !self.traps.pseudo {
            return Ok(true);
        }
        match self.debug_answer()? {
            0 => return Ok(true),
            2 if self.returns > 0 => {
                self.before_return = self.status;
                self.status = 2;
                return Err(Unwind::Return);
            }
            _ => self.status = 0,
        }
        Ok(false)
    }

    /// The status of the action for DEBUG, or 0 if that does not count.
    fn debug_answer(&mut self) -> Flow<i32> {
        self.trap_answer = 0;
        self.run_pseudo(DEBUG)?;
        let counts = self.toggles.is(Toggle::ExtDebug);
        Ok(if counts { self.trap_answer } else { 0 })
    }

    /// Do the same for the simple commands of a pipeline, before it starts.
    /// The result says which of them do not run.
    fn announce(&mut self, commands: &[Command]) -> Flow<Vec<bool>> {
        self.announced = false;
        let mut refused = vec![false; commands.len()];
        if !self.traps.pseudo {
            return Ok(refused);
        }
        for (command, refused) in commands.iter().zip(&mut refused) {
            self.line = self.line_of(command.line);
            match (&command.kind, &command.text, &self.trapped) {
                (Kind::Simple(_), ..) => *refused = !self.before(command)?,
                (Kind::Subshell(_), Some(text), None) => self.running = Some(text.clone()),
                _ => {}
            }
        }
        self.announced = true;
        Ok(refused)
    }

    /// Run the part of a process that was started for one command.
    fn stage(&mut self, command: &Command, refused: bool) -> Flow {
        if refused {
            self.status = 0;
            return Ok(());
        }
        self.starts = true;
        // In bash a process for a loop or a condition alone runs no action for EXIT.
        let without = matches!(
            command.kind,
            Kind::For(_) | Kind::Count { .. } | Kind::Loop { .. } | Kind::If { .. } | Kind::Case { .. }
        );
        self.traps.exiting |= self.bash && without;
        self.command(command, true)
    }

    /// Run a command of a list, whatever its kind is. This is where a Ctrl-Z that the shell
    /// noted is over: it counts only for the job that starts next, and only if no other command
    /// ran since the key. So it is gone when a command has ended, and when one begins inside
    /// another, such as the body of a loop, a function, or a script. Only the reading of a
    /// line (`Traps::wait_input` and `watch_keys`) and the end of a substitution, which is no
    /// command of this shell, forget it as well.
    fn settling_stops(&mut self, run: impl FnOnce(&mut Self) -> Flow) -> Flow {
        let inside = std::mem::replace(&mut self.inside, true);
        if inside {
            self.traps.take_stop();
        }
        let result = run(self);
        self.inside = inside;
        self.traps.take_stop();
        result
    }

    fn pipeline(&mut self, pipeline: &Pipeline, tail: bool) -> Flow {
        self.settling_stops(|shell| shell.timed(pipeline, tail))
    }

    fn timed(&mut self, pipeline: &Pipeline, tail: bool) -> Flow {
        if let Some(standard) = pipeline.timed {
            let start = self.start_clock();
            let result = self.answer(pipeline, false);
            // In POSIX mode `time` alone tells the times of the shell so far.
            if !self.lenient() && !standard && pipeline.is_empty() {
                self.show_own_times();
            } else {
                self.stop_clock(start, standard);
            }
            return result;
        }
        self.answer(pipeline, tail)
    }

    fn answer(&mut self, pipeline: &Pipeline, tail: bool) -> Flow {
        if pipeline.bang {
            self.guard(|shell| shell.stages(pipeline, false))?;
            if self.dash {
                self.check_signals()?;
            }
            self.status = (self.status == 0).into();
            return Ok(());
        }
        self.stages(pipeline, tail)
    }

    fn stages(&mut self, pipeline: &Pipeline, tail: bool) -> Flow {
        if self.dash {
            self.check_signals()?;
        }
        if let [only] = &pipeline.commands[..] {
            self.text.clone_from(&pipeline.text);
            return self.command(only, tail);
        }
        if self.toggles.is(Toggle::LastPipe) && !self.control {
            return self.last_here(pipeline);
        }
        let job = self.launch_pipeline(pipeline, true)?;
        let statuses = self.finish_foreground(job)?;
        self.statuses = statuses;
        self.check()
    }

    /// Run a pipeline whose last command is run by the shell itself, for
    /// `shopt -s lastpipe`.
    #[inline(never)]
    fn last_here(&mut self, pipeline: &Pipeline) -> Flow {
        let Some((last, others)) = pipeline.commands.split_last() else {
            return Ok(());
        };
        let refused = self.announce(others)?;
        self.line = self.line_of(others[0].line);
        let (reader, writer) = self.pipe()?;
        let end = reader.as_raw_fd();
        let mut job = self.new_job(pipeline.text.clone());
        self.start_stages(&mut job, others.len(), true, Some(writer), &|shell, i| {
            // A reader here would hide the end of the last command.
            sys::close(end);
            shell.outside = matches!(others[i].kind, Kind::Simple(_));
            shell.stage(&others[i], refused[i])
        })?;
        self.announced = false;
        let scope = self.saved.len();
        let result = if self.take_input(reader) {
            self.command(last, false)
        } else {
            self.status = FAILURE.into();
            Ok(())
        };
        self.restore(scope);
        if !matches!(result, Ok(()) | Err(Unwind::Break(_) | Unwind::Continue(_))) {
            // `return` and `exit` do not wait for the other commands.
            self.leave(job);
            return result;
        }
        let status = self.status;
        let mut statuses = match self.finish_foreground(job) {
            // What the last command asked for comes before an interrupt.
            Err(_) if result.is_err() => Vec::new(),
            statuses => statuses?,
        };
        statuses.push(status);
        self.status = status;
        if self.option(Opt::PipeFail) {
            let failed = statuses.iter().rfind(|status| **status != 0);
            self.status = failed.copied().unwrap_or(0);
        }
        self.statuses = statuses;
        result?;
        self.check()
    }

    fn launch_pipeline(&mut self, pipeline: &Pipeline, foreground: bool) -> Flow<Job> {
        let commands = &pipeline.commands;
        let refused = self.announce(commands)?;
        self.line = self.line_of(commands[0].line);
        if self.dash && foreground {
            self.own.programs = self.named_programs(commands);
        }
        let text = pipeline.text.clone();
        let job = self.launch(commands.len(), text, foreground, &|shell, i| {
            // The words of a simple command there count as those of the shell.
            shell.outside = foreground && matches!(commands[i].kind, Kind::Simple(_));
            shell.own.keeps = !foreground && commands.len() == 1;
            shell.stage(&commands[i], refused[i])
        });
        self.announced = false;
        self.own.programs.clear();
        // The trap for ERR shows the line of the last one.
        let counts = |command: &&Command| !matches!(command.kind, Kind::Brace(_));
        if let Some(last) = commands.iter().rfind(counts) {
            self.line = self.line_of(last.line);
        }
        job
    }

    /// The programs that the parts of a pipeline of dash name. The shell looks for each before
    /// its process starts, and so remembers it.
    fn named_programs(&self, commands: &[Command]) -> VecDeque<Option<Bytes>> {
        let named = commands.iter().map(|command| {
            let words = match &command.kind {
                Kind::Simple(simple) => &simple.words[..],
                Kind::Brace(list) if command.redirects.is_empty() => list.only_command()?.1,
                _ => return None,
            };
            let Argument::Word(word) = words.first()? else {
                return None;
            };
            let [Part::Lit(name)] = &word.0[..] else {
                return None;
            };
            let other = name.is_empty()
                || name.contains(&b'/')
                || self.functions.contains_key(name)
                || builtins::known(name, self).is_some();
            (!other).then(|| name.clone())
        });
        named.collect()
    }

    /// Start processes that are joined by pipes. The last one writes to
    /// `output`, if there is one.
    pub fn start_stages(
        &mut self,
        job: &mut Job,
        count: usize,
        foreground: bool,
        output: Option<OwnedFd>,
        run: &dyn Fn(&mut Shell, usize) -> Flow,
    ) -> Flow {
        let result = self.fork_stages(job, count, foreground, output, run);
        self.hand_over(job);
        result
    }

    fn fork_stages(
        &mut self,
        job: &mut Job,
        count: usize,
        foreground: bool,
        mut output: Option<OwnedFd>,
        run: &dyn Fn(&mut Shell, usize) -> Flow,
    ) -> Flow {
        let detached = !foreground && !self.control;
        let mut input: Option<OwnedFd> = None;
        for i in 0..count {
            let (reader, writer) = if i + 1 == count {
                (None, output.take())
            } else {
                let (reader, writer) = self.pipe()?;
                (Some(reader), Some(writer))
            };
            if let Some(Some(name)) = self.own.programs.pop_front() {
                self.look_up(&name);
            }
            match self.spawn(Some((job, foreground)))? {
                Fork::Child => {
                    self.own.programs.clear();
                    self.leave_coprocesses();
                    drop(reader);
                    if i == 0 && detached {
                        read_nothing();
                    }
                    self.guarded &= foreground || !self.dash;
                    for (end, fd) in [(input, 0), (writer, 1)] {
                        if let Some(end) = end {
                            // The pipe's own number closes on exec or here.
                            let _ = sys::replace(end.as_raw_fd(), fd);
                        }
                    }
                    self.finish_child(|shell| run(shell, i));
                }
                Fork::Parent(pid) => job.join(pid),
            }
            input = reader;
        }
        Ok(())
    }

    /// A pipe whose ends stay clear of the standard descriptors.
    pub fn pipe(&mut self) -> Flow<(OwnedFd, OwnedFd)> {
        let result = std::io::pipe().and_then(|(reader, writer)| {
            let mut ends = [OwnedFd::from(reader), OwnedFd::from(writer)];
            // Keep each low end until both have moved, or it would be reused.
            let mut low = Vec::new();
            for end in &mut ends {
                while end.as_raw_fd() <= 2 {
                    let next = end.try_clone()?;
                    low.push(std::mem::replace(end, next));
                }
            }
            Ok(ends)
        });
        match result {
            Ok([reader, writer]) => Ok((reader, writer)),
            Err(error) => {
                self.error_about(b"cannot make pipe", &file_error(&error));
                self.status = FAILURE.into();
                Err(Unwind::Abort)
            }
        }
    }

    /// Run a child's part and leave the process.
    pub fn finish_child(&mut self, run: impl FnOnce(&mut Self) -> Flow) -> ! {
        if self.dash && self.from_string && self.scripts.is_empty() {
            self.own.read = 1;
        }
        // A `break` or `return` ends at the edge of the child.
        let _ = run(self);
        self.run_exit_trap();
        self.close_ends(0);
        // bash's commands may leave text in a buffer of std.
        if self.dash {
            sys::leave(self.status & 0xff);
        }
        std::process::exit(self.status & 0xff)
    }

    /// Whether the shell has something to do after its last command, so that
    /// the command cannot take its place.
    fn stays(&self) -> bool {
        self.control || self.traps.any() || self.ends.iter().any(Substitution::stays)
    }

    #[inline(never)]
    fn run_background(&mut self, item: &Item) -> Flow {
        self.poll_jobs();
        let and_or = &item.and_or;
        if self.bash && self.control && names_job(and_or) {
            self.behind = true;
            let result = self.and_or(and_or, false);
            self.behind = false;
            return result;
        }
        let first = &and_or.first;
        let plain = and_or.rest.is_empty() && !first.bang && first.timed.is_none();
        let job = if plain {
            self.launch_pipeline(&and_or.first, false)?
        } else {
            self.launch(1, item.text.clone(), false, &|shell, _| {
                shell.nested = true;
                // As with a loop, bash runs no action for EXIT at the end.
                shell.traps.exiting |= shell.bash;
                shell.and_or(and_or, true)
            })?
        };
        self.finish_background(job);
        Ok(())
    }

    /// Run a command substitution and return its output.
    #[inline(never)]
    pub fn substitute(&mut self, list: &Rc<List>) -> Flow<Bytes> {
        if let Some((command, given)) = self.set_aside.take() {
            self.give_back(given);
            let result = self.substitute(list);
            self.set_aside = Some((command, self.take_given(command)));
            return result;
        }
        if list.0.is_empty() {
            let before = self.substituted.filter(|_| self.dash);
            self.substituted = before.or(Some(0));
            return Ok(Vec::new());
        }
        if self.dash && !self.own.assignments.is_empty() {
            // The commands in it do not show those that the outer one has.
            let outer = std::mem::take(&mut self.own.assignments);
            let result = self.substitute(list);
            self.own.assignments = outer;
            return result;
        }
        if let Some(text) = self.capture_directly(list)? {
            return Ok(text);
        }
        self.capture(list.ends_in_program(), |shell| match list.only_reads() {
            Some(redirects) if !shell.dash => shell.copy_file(redirects),
            _ => shell.list(list, true),
        })
    }

    /// Run a substitution that is one simple command and cannot change the shell
    /// without a copy of the shell: `echo` and `printf` in the shell, and a program
    /// from it. This gives nothing where the copy is needed.
    fn capture_directly(&mut self, list: &List) -> Flow<Option<Bytes>> {
        let Some((command, words)) = list.only_command() else {
            return Ok(None);
        };
        let redirects = &command.redirects[..];
        let settled = words.iter().all(|word| match word {
            Argument::Word(word) => self.is_settled(&word.0),
            Argument::Assignment(_) => false,
        });
        // An action or a trace would run in the copy, and an error end it.
        let quiet = !self.option(Opt::XTrace)
            && !self.option(Opt::Keyword)
            && !self.toggles.is(Toggle::FailGlob)
            && !self.traps.pseudo;
        if !settled || !quiet || self.restricted || !self.starts_directly(0, redirects)? {
            return Ok(None);
        }
        if !Self::opens_beside_pipe(redirects) {
            return Ok(None);
        }
        let mut fields = Vec::new();
        for word in words {
            if let Argument::Word(word) = word {
                self.expand_fields(word, &mut fields)?;
            }
        }
        let Some(name) = fields.first() else {
            return Ok(None);
        };
        if self.functions.contains_key(name) {
            return Ok(None);
        }
        if let Some(builtin) = builtins::known(name, self) {
            // The end of a copy is a signal that can have an action.
            let ends = self.traps.has(SIGCHLD);
            if ends || !redirects.is_empty() || !builtins::only_writes(&fields) {
                return Ok(None);
            }
            let outer = self.sink.replace(Some(Vec::new()));
            let line = self.line;
            self.line = self.line_of(command.line);
            let status = self.act(builtin, &fields);
            self.line = line;
            let text = self.sink.replace(outer).unwrap_or_default();
            let status = status? & 0xff;
            self.end_capture(status);
            return Ok(Some(self.captured_text(text)));
        }
        // A copy turns errexit off, which the program could see.
        let exported = |shell: &Self| {
            let options = shell.variables.get(&b"SHELLOPTS"[..]);
            options.is_some_and(|options| options.export)
        };
        if self.drops_errexit() && self.option(Opt::ErrExit) && exported(self) {
            return Ok(None);
        }
        let Some(defaults) = self.traps.defaults(self.control) else {
            return Ok(None);
        };
        // What a subshell finds is not remembered.
        let known = self.option(Opt::HashAll).then(|| self.known_path(name));
        let path = match known.flatten() {
            Some((path, _)) => path,
            None => match self.search_path(name, &self.value(b"PATH").unwrap_or_default()) {
                Found::Path(path) => path,
                _ => return Ok(None),
            },
        };
        let (mut reader, writer) = self.pipe()?;
        if !redirects.is_empty() {
            // A script can name the lower numbers.
            match sys::duplicate_owned(reader.as_fd()) {
                Ok(high) => reader = high,
                Err(_) => return Ok(None),
            }
        }
        let scope = self.saved.len();
        let ready = self
            .save(1)
            .and_then(|()| sys::replace(writer.as_raw_fd(), 1));
        drop(writer);
        if ready.is_err() {
            self.restore_apart(scope);
            return Ok(None);
        }
        let opened = self.redirect(redirects);
        if !matches!(opened, Ok(true)) {
            self.restore_apart(scope);
            opened?;
            self.end_capture(self.failure());
            return Ok(Some(Vec::new()));
        }
        let pid = match self.start(&fields, &path, defaults) {
            Ok(pid) => Ok(pid),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                self.restore_apart(scope);
                return Err(self.cannot_fork(&error));
            }
            // The copy has the files that are open now, because opening one again
            // can fail, wait, or lose what is in it.
            Err(_) => self.copy_for_capture(&reader, |shell| {
                shell.line = shell.line_of(command.line);
                shell.execute(&fields, Found::Path(path))
            }),
        };
        self.restore_apart(scope);
        let pid = pid?;
        // In bash, a program with redirections has a process in that of the subshell,
        // which does not say how it died.
        let whole = list.ends_in_program();
        let captured = self.captured;
        self.captured |= self.bash && !whole;
        let text = self.finish_capture(reader, pid, whole);
        self.captured = captured;
        text.map(Some)
    }

    /// Run something in a subshell, and give what it writes. `whole` is that
    /// of `wait_child`.
    #[inline(never)]
    pub fn capture(&mut self, whole: bool, run: impl FnOnce(&mut Self) -> Flow) -> Flow<Bytes> {
        let (reader, writer) = self.pipe()?;
        let end = writer.as_raw_fd();
        let pid = self.copy_for_capture(&reader, |shell| {
            let _ = sys::replace(end, 1);
            sys::close(end);
            run(shell)
        })?;
        drop(writer);
        self.finish_capture(reader, pid, whole)
    }

    /// Start the copy of the shell for a substitution whose text comes from `reader`.
    fn copy_for_capture(
        &mut self,
        reader: &OwnedFd,
        run: impl FnOnce(&mut Self) -> Flow,
    ) -> Flow<i32> {
        // Except in psh, `break` ends a substitution that is inside a loop.
        let loops = if self.bash || self.dash {
            self.loops
        } else {
            0
        };
        match self.spawn(None)? {
            Fork::Child => {
                self.loops = loops;
                sys::close(reader.as_raw_fd());
                if self.drops_errexit() {
                    self.set_option(Opt::ErrExit as usize, false);
                }
                self.levels += 1;
                self.captured = true;
                // In dash `set -e` counts in every substitution.
                self.guarded &= !self.dash;
                self.past.keeps = false;
                self.substitutes = true;
                self.nested = true;
                self.finish_child(|shell| shell.undone(run))
            }
            Fork::Parent(pid) => Ok(pid),
        }
    }

    /// Whether `set -e` ends at a command substitution.
    fn drops_errexit(&self) -> bool {
        self.lenient() && !self.toggles.is(Toggle::InheritErrExit)
    }

    /// Whether redirections that `starts_directly` allows do the same in the shell as
    /// in a copy of it while the shell holds a pipe. They name no descriptor that
    /// could be an end of it, and no message about them gets into it.
    fn opens_beside_pipe(redirects: &[Redirect]) -> bool {
        const STANDARD: [&[u8]; 4] = [b"0", b"1", b"2", b"-"];
        let standard = |redirect: &Redirect| {
            let named = match &redirect.target {
                Target::Duplicate { word, .. } => match &word.0[..] {
                    [Part::Lit(name)] => STANDARD.contains(&&name[..]),
                    _ => false,
                },
                _ => true,
            };
            named && redirect.fd.is_none_or(|fd| fd <= 2)
        };
        let errors = |redirect: &Redirect| {
            redirect.fd == Some(2) || matches!(redirect.target, Target::Both { .. })
        };
        let last = redirects.len().saturating_sub(1);
        redirects.iter().all(standard) && !redirects[..last].iter().any(errors)
    }

    /// Read what a process writes for a substitution, and wait for it.
    fn finish_capture(&mut self, reader: OwnedFd, pid: i32, whole: bool) -> Flow<Bytes> {
        let mut text = Vec::new();
        if self.interactive && self.control {
            self.jobs.apart.push(pid);
        }
        // This fails if the text does not fit in memory, too.
        let (result, status) = self.outlast(|shell| {
            let result = shell.read_capture(reader.into(), pid, &mut text);
            (result, shell.wait_child(pid, whole))
        });
        let status = status?;
        if self.interactive {
            // The prompt tells of a job that ended while its substitution ran.
            self.poll_jobs();
            // Ctrl-Z was for the substitution, which does not stop, and not for the next job.
            self.traps.take_stop();
        }
        self.end_capture(status);
        if self.interactive && self.traps.interrupting().is_some() {
            self.run_traps()?;
            self.substituted = Some(status);
        }
        self.heed_interrupt()?;
        if let Err(error) = result {
            self.error_about(b"command substitution", &file_error(&error));
            return Err(self.abort());
        }
        Ok(self.captured_text(text))
    }

    /// Read the output of the process of a substitution. After Ctrl-C, bash does not wait for
    /// a command with `&` that still has the pipe when that process has ended.
    fn read_capture(
        &mut self,
        mut reader: fs::File,
        pid: i32,
        text: &mut Bytes,
    ) -> std::io::Result<()> {
        if !self.interactive && !self.traps.apart {
            if !self.traps.handles_any() {
                return reader.read_to_end(text).map(|_| ());
            }
            // One that ends the shell does not wait for the end of the output.
            while self.traps.wait_output(reader.as_fd())?
                && sys::read_more(reader.as_fd(), text, 1 << 16)? > 0
            {}
            return Ok(());
        }
        // `wait_child` ends what this begins.
        if self.traps.apart {
            self.traps.relay(true);
        }
        const PAUSE: Duration = Duration::from_millis(10);
        let mut part = vec![0; 1 << 16];
        while !self.traps.relayed() {
            if self.bash && self.traps.interrupting() == Some(SIGINT) {
                let ended = self.has_ended(pid);
                match poll_input(Some(reader.as_fd()), PAUSE) {
                    Ok(true) => {}
                    Ok(false) if ended => return Ok(()),
                    _ => continue,
                }
            }
            match reader.read(&mut part) {
                Ok(0) => return Ok(()),
                Ok(count) => text.extend_from_slice(&part[..count]),
                Err(error) if error.kind() == ErrorKind::Interrupted => self.wake_apart(),
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// `$?` keeps the status of the last command of this shell, except in bash.
    fn end_capture(&mut self, status: i32) {
        self.substituted = Some(status);
        if self.bash {
            self.status = status;
        }
    }

    /// The text that a substitution stands for.
    fn captured_text(&self, mut text: Bytes) -> Bytes {
        while text.last() == Some(&b'\n') {
            text.pop();
        }
        if text.contains(&0) {
            text.retain(|&b| b != 0);
            if self.bash {
                self.error(b"warning: command substitution: ignored null byte in input");
            }
        }
        text
    }

    /// The substitution `$(<file)`, which is the text of the file.
    fn copy_file(&mut self, redirects: &[Redirect]) -> Flow {
        // The name of the file can hold `$?`.
        let opened = self.redirect(redirects)?;
        self.status = FAILURE.into();
        if opened {
            match copy_input() {
                Ok(()) => self.status = 0,
                Err(error) => self.error_about(b"command substitution", &file_error(&error)),
            }
        }
        Ok(())
    }

    pub fn command(&mut self, command: &Command, tail: bool) -> Flow {
        self.line = self.line_of(command.line);
        let ends = self.ends.len();
        let announced = std::mem::take(&mut self.announced);
        let starts = std::mem::take(&mut self.starts);
        if starts {
            // A process that was started for a subshell is that one subshell.
            self.subshells -= usize::from(matches!(command.kind, Kind::Subshell(_)));
            self.nested |= !matches!(command.kind, Kind::Simple(_));
        }
        if let Kind::Simple(simple) = &command.kind {
            if !announced && !self.before(command)? {
                return Ok(());
            }
            self.halted = false;
            self.settles = starts;
            let watched = self.traps.pseudo && self.traps.has(ERR);
            let result = self.simple(simple, &command.redirects, tail);
            if self.ends.len() > ends {
                self.close_ends(ends);
            }
            let left = self.halted && matches!(result, Err(Unwind::Exit));
            if self.bash && !left {
                self.alone();
            }
            result?;
            if starts {
                // The shell that started the process sees the failure.
                return self.check_signals();
            }
            return self.check_for(watched, true);
        }
        if command.redirects.is_empty() {
            let result = self.compound(command, tail, starts);
            if self.ends.len() > ends {
                self.close_ends(ends);
            }
            return result;
        }
        let result = self.redirected(command, tail, starts);
        self.close_ends(ends);
        result
    }

    /// Run a compound command with its redirections. In a process of its own
    /// they stay, so that it does not hold what it had before them.
    #[inline(never)]
    fn redirected(&mut self, command: &Command, tail: bool, starts: bool) -> Flow {
        // In dash such a subshell takes the place of the process, with what it writes.
        let replaces = self.dash
            && matches!(command.kind, Kind::Subshell(_))
            && (starts || tail && !self.stays());
        if self.in_subshell(command) && !starts && !replaces {
            return self.compound(command, false, starts);
        }
        let keeps = std::mem::take(&mut self.own.keeps);
        let scope = self.saved.len();
        self.line = self.line_of(if self.dash { command.line } else { command.end });
        // In dash the action for EXIT comes after their end, except with `&`.
        let stay = replaces || starts && (!self.dash || keeps);
        let opened = if stay {
            self.redirect_for_good(&command.redirects)
        } else {
            self.redirect(&command.redirects)
        };
        if let Ok(true) = opened {
            self.line = self.line_of(command.line);
        }
        let result = match opened {
            Ok(true) if stay => self.compound(command, true, starts),
            Ok(true) if matches!(command.kind, Kind::Subshell(_)) => {
                let outer = self.trace_scope.replace(scope);
                let result = self.compound(command, false, false);
                self.trace_scope = outer;
                result
            }
            Ok(true) => self.compound(command, false, false),
            Ok(false) => {
                self.status = self.failure();
                self.check()
            }
            Err(error) => Err(error),
        };
        if let Kind::Subshell(_) = command.kind {
            self.restore_apart(scope);
        } else {
            // `set -e` ends it here as well, outside of every function and built-in that has
            // redirections, but an error of an expansion goes back to the start.
            let fails = !self.halted && self.redirected == 0;
            self.restore_unless_last(scope, &result, fails);
        }
        result
    }

    /// Undo the redirections of a command, unless `exit` or else `fails` ends the shell in it:
    /// in bash the action for EXIT writes to where the command did.
    fn restore_unless_last(&mut self, scope: usize, result: &Flow, fails: bool) {
        let ends = self.bash && matches!(result, Err(Unwind::Exit));
        if !(ends && (self.leaves || fails)) {
            self.restore(scope);
        }
    }

    /// `starts` says that this process was started for the command.
    fn compound(&mut self, command: &Command, tail: bool, starts: bool) -> Flow {
        let result = self.compound_itself(command, tail, starts);
        match command.kind {
            Kind::If { .. } | Kind::Case { .. } | Kind::For(_) | Kind::Loop { .. } => {
                result.and_then(|()| self.check_end())
            }
            _ => result,
        }
    }

    fn compound_itself(&mut self, command: &Command, tail: bool, starts: bool) -> Flow {
        match &command.kind {
            Kind::Simple(_) => unreachable!("the caller ran it"),
            Kind::Brace(list) => self.list(list, tail),
            Kind::Subshell(list) => self.subshell(command, list, tail, starts),
            Kind::For(each) => {
                let words = each.words.as_deref();
                self.for_each(command, &each.name, words, &each.body, each.menu)
            }
            Kind::Count { parts, body } => self.count(command, parts, body),
            Kind::Arith(parts) => {
                if !self.before(command)? {
                    self.alone();
                    return Ok(());
                }
                let (text, made) = self.expression(parts)?;
                self.trace_arithmetic(&text)?;
                let value = self.arithmetic(&text, &made)?;
                self.status = value.map_or(1, |value| (value == 0).into());
                self.alone();
                self.pass_line();
                self.check()
            }
            Kind::Coprocess { name, body } => self.coprocess(name, body),
            Kind::Loop {
                until,
                condition,
                body,
            } => self.looped(|shell| {
                let mut status = 0;
                loop {
                    let ended = match shell.guard(|shell| shell.list(condition, false)) {
                        // `continue` goes back to the condition.
                        Err(Unwind::Continue(1)) => continue,
                        result => shell.iteration_of(|_| result)?,
                    };
                    shell.check_end()?;
                    if ended || (shell.status == 0) == *until {
                        // After `break` the status is 0, and after a command
                        // that stopped it is not.
                        if !ended || !until && shell.status != 0 {
                            shell.status = status;
                        }
                        return Ok(());
                    }
                    if shell.iteration(body)? {
                        return Ok(());
                    }
                    status = shell.status;
                }
            }),
            Kind::If { arms, otherwise } => {
                for (condition, body) in arms {
                    self.guard(|shell| shell.list(condition, false))?;
                    self.check_end()?;
                    if self.status == 0 {
                        return self.list(body, tail);
                    }
                }
                if let Some(list) = otherwise {
                    return self.list(list, tail);
                }
                self.status = 0;
                Ok(())
            }
            Kind::Case { word, arms } => {
                let source = command.text.as_ref();
                if let (true, Some(source)) = (self.option(Opt::XTrace), source) {
                    self.trace(&self.header_text(source, b"esac"))?;
                }
                if !self.before(command)? {
                    return Ok(());
                }
                let text = self.expand_single(word)?;
                if self.option(Opt::XTrace) && source.is_none() && !self.dash {
                    self.trace(&[b"case ", &self.quoted(&text)[..], b" in"].concat())?;
                }
                // Whether the commands of the next arm run without a match.
                let mut falls = false;
                let mut any = false;
                for arm in arms {
                    let mut matched = std::mem::take(&mut falls);
                    for pattern in &arm.patterns {
                        matched = matched || self.matches(pattern, &text)?;
                    }
                    if matched {
                        any = true;
                        if arm.body.0.is_empty() {
                            self.status = 0;
                        }
                        let last = self.dash && matches!(arm.end, ArmEnd::Leave);
                        self.list(&arm.body, tail && last)?;
                        match arm.end {
                            ArmEnd::Leave => break,
                            ArmEnd::Continue => falls = true,
                            ArmEnd::Test => {}
                        }
                    }
                }
                if !any {
                    self.status = 0;
                }
                Ok(())
            }
            Kind::Test(condition) => {
                if !self.before(command)? {
                    self.alone();
                    return Ok(());
                }
                self.status = self.condition(condition)?;
                self.alone();
                self.pass_line();
                self.check()
            }
            Kind::Function { name, body, source } => self.define(name, body, source),
        }
    }

    /// In the action for ERR, calls after `[[ ]]` and `(( ))` have the line of
    /// that, and no longer the one of the command that failed.
    fn pass_line(&mut self) {
        if let Some(line) = &mut self.failed_line {
            *line = self.line;
        }
    }

    /// Whether the process of a subshell makes its redirections, so that what
    /// they expand never reaches the shell.
    fn in_subshell(&self, command: &Command) -> bool {
        if !matches!(command.kind, Kind::Subshell(_)) {
            return false;
        }
        let mut redirects = command.redirects.iter();
        let is_text = |redirect: &Redirect| matches!(redirect.target, Target::Here { .. });
        match self.dash {
            // Its texts are those of the subshell.
            true => redirects.any(is_text),
            false => self.bash && !redirects.all(Redirect::is_plain),
        }
    }

    #[inline(never)]
    fn subshell(&mut self, command: &Command, list: &List, tail: bool, starts: bool) -> Flow {
        if starts || tail && !self.stays() {
            self.traps.nest(self.bash);
            self.nested = true;
            self.failed_line = None;
            self.subshells += 1;
            self.substitutes = false;
            self.jobs.nest(self.bash || self.dash);
            self.forget_loops();
            return self.list(list, true).or(Err(Unwind::Exit));
        }
        let text = self.text.clone();
        let later = if self.in_subshell(command) && !starts {
            &command.redirects[..]
        } else {
            &[]
        };
        let job = self.launch(1, text, true, &|shell, _| {
            if !later.is_empty() {
                shell.line = shell.line_of(if shell.dash {
                    command.line
                } else {
                    command.end
                });
                if !shell.redirect(later)? {
                    shell.status = shell.failure();
                    return Ok(());
                }
                shell.line = shell.line_of(command.line);
            }
            shell.nested = true;
            shell.failed_line = None;
            shell.jobs.nest(shell.bash || shell.dash);
            shell.list(list, true)
        })?;
        let statuses = self.finish_foreground(job)?;
        self.statuses = statuses;
        if let (Some(text), None) = (&command.text, &self.trapped) {
            self.running = Some(text.clone());
        }
        if starts {
            return self.check_signals();
        }
        if self.dash {
            // The command around it acts on a signal, once the redirections are over.
            let ends = self.status != 0 && !self.guarded && self.option(Opt::ErrExit);
            return if ends { Err(Unwind::Exit) } else { Ok(()) };
        }
        self.check()
    }

    #[inline(never)]
    fn for_each(
        &mut self,
        command: &Command,
        name: &Bytes,
        words: Option<&[Word]>,
        body: &List,
        menu: bool,
    ) -> Flow {
        let line = self.line;
        let mut values = Vec::new();
        if let (true, Some(text)) = (menu && self.option(Opt::XTrace), &command.text) {
            self.trace(&self.header_text(text, b"do :; done"))?;
        }
        match words {
            Some(words) => {
                for word in words {
                    self.expand_fields(word, &mut values)?;
                }
            }
            None => values.extend_from_slice(&self.parameters),
        }
        if !self.dash && !self.check_name("", name) {
            if self.lenient() {
                self.status = 1;
                return Ok(());
            }
            self.status = TROUBLE.into();
            return Err(Unwind::Abort);
        }
        if menu {
            return self.menu(command, name, &values, body);
        }
        if values.is_empty() {
            self.status = 0;
        }
        let header = match &command.text {
            _ if self.dash => None,
            Some(source) => Some(source.to_vec()),
            None => self.option(Opt::XTrace).then(|| {
                let mut text = [b"for ", &name[..], b" in"].concat();
                for value in &values {
                    text.push(b' ');
                    text.extend(self.quoted(value));
                }
                text
            }),
        };
        self.looped(|shell| {
            for value in values {
                if !shell.dash {
                    shell.line = line;
                }
                // The body can begin and end the trace.
                if let (Some(header), true) = (&header, shell.option(Opt::XTrace)) {
                    if shell.bash {
                        shell.trace(&shell.header_text(header, b"do :; done"))?;
                    } else {
                        shell.trace(header)?;
                    }
                }
                if !shell.before(command)? {
                    shell.status = shell.trap_answer;
                    continue;
                }
                if !shell.assign_loop(name, value)? {
                    return shell.check();
                }
                if shell.iteration(body)? {
                    break;
                }
            }
            Ok(())
        })
    }

    #[inline(never)]
    fn define(
        &mut self,
        name: &Bytes,
        body: &Rc<Command>,
        source: &std::cell::RefCell<Bytes>,
    ) -> Flow {
        let special = builtins::find(name).is_some_and(|b| b.special)
            || builtins::known(name, self).is_some_and(|b| b.special);
        // The grammar of dash has refused such a name.
        let special = special && !self.lenient() && !self.dash;
        if special {
            self.error(&[b"`", &name[..], b"': is a special builtin"].concat());
        }
        if special || !self.lenient() && !self.dash && !self.check_name("", name) {
            self.status = TROUBLE.into();
            return Err(Unwind::Abort);
        }
        if self.bash && name.iter().any(|b| b"'\"\\$".contains(b)) {
            self.check_name("", name);
            self.status = 1;
            return self.check();
        }
        if self.functions.get(name).is_some_and(|f| f.readonly) {
            self.error_about(name, "readonly function");
            self.status = 1;
            return self.check();
        }
        let function = Function {
            body: body.clone(),
            source: source.borrow()[..].into(),
            file: self.file(),
            line: self.line,
            // psh has no source of a function to give away.
            export: self.bash && self.option(Opt::AllExport),
            readonly: false,
            trace: false,
        };
        self.functions.insert(name.clone(), function);
        self.status = 0;
        Ok(())
    }

    fn trace_arithmetic(&mut self, text: &[u8]) -> Flow {
        if self.option(Opt::XTrace) {
            self.trace(&[b"(( ", text, b" ))"].concat())?;
        }
        Ok(())
    }

    /// Evaluate an expression that is a command. An error writes a message
    /// and gives nothing.
    #[inline(never)]
    fn arithmetic(&mut self, text: &[u8], made: &[bool]) -> Flow<Option<i64>> {
        // An error here is the status of the command, also for `set -e`.
        let excused = std::mem::replace(&mut self.excused, true);
        let result = crate::arith::evaluate_expanded(text, made, self);
        self.excused = excused;
        match result {
            Ok(value) => Ok(Some(value)),
            Err(message) if message.ends_with(crate::arith::UNBOUND) => {
                Err(self.arithmetic_error(&message, b""))
            }
            Err(message) if message.is_empty() => match self.failed_part.take() {
                Some(unwind) => Err(unwind),
                None => self.pass_error().map(|()| None),
            },
            Err(message) => {
                self.error(&[b"((: ", &message[..]].concat());
                Ok(None)
            }
        }
    }

    /// `for ((first; condition; step))`.
    #[inline(never)]
    fn count(&mut self, command: &Command, parts: &[Vec<Part>; 3], body: &List) -> Flow {
        let line = self.line;
        let [first, condition, step] = parts;
        // One that is not there counts as true.
        let absent = [Part::Lit(b"1".to_vec())];
        let part = |shell: &mut Self, parts: &[Part]| {
            let parts = if parts.is_empty() { &absent } else { parts };
            shell.line = line;
            if let (Some(_), None) = (&command.text, &shell.trapped) {
                let text = written_all(parts);
                shell.running = Some([b"((", &text[..], b"))"].concat().into());
            }
            let (text, made) = shell.expression(parts)?;
            shell.trace_arithmetic(&text)?;
            if !shell.ask_debug()? {
                return Ok(Some(0));
            }
            shell.arithmetic(&text, &made)
        };
        if part(self, first)?.is_none() {
            self.status = 1;
            return Ok(());
        }
        self.status = 0;
        self.looped(|shell| loop {
            let status = shell.status;
            match part(shell, condition)? {
                Some(0) => return Ok(()),
                Some(_) => shell.status = status,
                None => {
                    shell.status = 1;
                    return Ok(());
                }
            }
            if shell.iteration(body)? {
                return Ok(());
            }
            let status = shell.status;
            if part(shell, step)?.is_none() {
                shell.status = 1;
                return Ok(());
            }
            shell.status = status;
        })
    }

    /// `select`: show the words with their numbers, and run the body for each
    /// answer.
    fn menu(&mut self, command: &Command, name: &[u8], words: &[Bytes], body: &List) -> Flow {
        self.status = 0;
        if words.is_empty() {
            return Ok(());
        }
        if !self.before(command)? {
            return Ok(());
        }
        let menu = self.numbered(words);
        let mut shown = false;
        self.looped(|shell| loop {
            if !std::mem::replace(&mut shown, true) {
                shell.error_text(&menu);
            }
            let prompt = shell.value(b"PS3").unwrap_or_else(|| b"#? ".to_vec());
            shell.error_text(&prompt);
            let status = shell.status;
            let reply = [b"read".to_vec(), b"-r".to_vec()];
            if builtins::read(shell, &reply)? != 0 {
                shell.check_signals()?;
                let ended = write_all(1, b"\n").is_ok();
                shell.status = i32::from(ended);
                return Ok(());
            }
            shell.status = status;
            let answer = shell.value(b"REPLY").unwrap_or_default();
            let answer = answer.trim_ascii();
            if answer.is_empty() {
                shown = false;
                continue;
            }
            let number = std::str::from_utf8(answer).ok();
            let number = number.and_then(|n| n.parse::<usize>().ok());
            let word = number.and_then(|n| words.get(n.checked_sub(1)?));
            if !shell.assign_loop(name, word.cloned().unwrap_or_default())? {
                return shell.check();
            }
            if shell.iteration(body)? {
                return Ok(());
            }
            // A body that empties the answer asks for the menu again.
            shown = shell.value(b"REPLY").is_none_or(|own| !own.is_empty());
        })
    }

    /// Give the variable of a loop its next value. A name reference gets a
    /// new target. False means that the variable is read-only, or that this is
    /// no target, which ends only the loop.
    fn assign_loop(&mut self, name: &[u8], value: Bytes) -> Flow<bool> {
        let lenient = self.lenient();
        match self.variables.get_mut(name) {
            Some(variable) if variable.readonly && lenient => {
                self.can_change(name);
                self.status = 1;
                return self.pass_error().map(|()| false);
            }
            Some(variable) if variable.reference => {
                if split_reference(&value).is_none() {
                    self.error(&[b"`", &value[..], b"': not a valid identifier"].concat());
                    self.status = 1;
                    return self.pass_error().map(|()| false);
                }
                self.put_target(name, value)?;
            }
            _ => self.assign(name, value)?,
        }
        Ok(true)
    }

    fn looped(&mut self, run: impl FnOnce(&mut Self) -> Flow) -> Flow {
        self.loops += 1;
        let result = run(self);
        self.loops -= 1;
        self.left(result)
    }

    fn iteration(&mut self, body: &List) -> Flow<bool> {
        self.iteration_of(|shell| shell.list(body, false))
    }

    pub fn count_turn(&mut self) {
        self.turns += 1;
        if self.turns == LONG_LOOP {
            crate::hold_pages();
        }
    }

    /// Run part of a loop and report whether the loop ends.
    fn iteration_of(&mut self, run: impl FnOnce(&mut Self) -> Flow) -> Flow<bool> {
        self.count_turn();
        match run(self) {
            // No later command could end the loop.
            Ok(()) | Err(Unwind::Continue(1)) => Ok(self.skips()),
            Err(Unwind::Break(1)) => Ok(true),
            Err(Unwind::Continue(n)) => Err(Unwind::Continue(n - 1)),
            Err(Unwind::Break(n)) => Err(Unwind::Break(n - 1)),
            Err(other) => Err(other),
        }
    }

    /// Run a command that has assignments and redirections alone.
    #[inline(never)]
    fn assign_only(&mut self, simple: &Simple, redirects: &[Redirect]) -> Flow {
        let scope = self.saved.len();
        if self.dash {
            let opened = self.redirect(redirects);
            if !matches!(opened, Ok(true)) {
                self.restore_apart(scope);
                self.status = self.failure();
                return opened.map(|_| ());
            }
            let result = self.assign_all(&simple.assignments);
            self.restore(scope);
            result?;
            self.trace_command(&[])?;
            self.status = self.substituted.unwrap_or(0);
            return Ok(());
        }
        self.assign_all(&simple.assignments)?;
        // These redirections belong to a subshell environment, so what
        // their expansions assign does not last.
        let plain = redirects.iter().all(Redirect::is_plain);
        let outer = (!plain).then(|| (self.variables.clone(), self.getopts.clone()));
        let result = self.redirect(redirects);
        if let Ok(true) = result {
            self.restore(scope);
        } else {
            self.restore_apart(scope);
        }
        if let Some(outer) = outer {
            (self.variables, self.getopts) = outer;
        }
        if !result? {
            self.substituted = Some(FAILURE.into());
        }
        self.status = self.substituted.unwrap_or(0);
        self.last_word.clear();
        Ok(())
    }

    fn simple(&mut self, simple: &Simple, redirects: &[Redirect], tail: bool) -> Flow {
        let own;
        let simple = if self.option(Opt::Keyword) && !simple.words.is_empty() {
            own = self.with_keywords(simple);
            &own
        } else {
            simple
        };
        self.substituted = None;
        let mut words = Vec::new();
        let compounds = self.compounds.len();
        for argument in &simple.words {
            match argument {
                Argument::Word(word) => {
                    if self.dash && crate::dash::parser::declares(&words) {
                        if let Some(own) = crate::dash::parser::assignment_of(word) {
                            words.push(self.assignment_word(&own, &[])?);
                            continue;
                        }
                    }
                    self.expand_fields(word, &mut words)?;
                }
                Argument::Assignment(assignment) => {
                    let word = self.assignment_word(assignment, &words)?;
                    words.push(word);
                }
            }
        }
        let scope = self.saved.len();
        if words.is_empty() {
            return self.assign_only(simple, redirects);
        }
        let last = if self.bash {
            // What follows a NUL is a mark for the elements of an array.
            let last = words.last().and_then(|word| word.split(|&b| b == 0).next());
            last.map(<[u8]>::to_vec)
        } else {
            None
        };
        if self.bash && self.control && words[0].starts_with(b"%") {
            // The name of a job alone brings it to the front.
            let name: &[u8] = if self.behind { b"bg" } else { b"fg" };
            words.insert(0, name.to_vec());
        }
        // Those of `command prog` are the program's.
        let apart = !redirects.is_empty()
            && builtins::command_starts(&words, self)
            && !self.functions.contains_key(&words[0]);
        let result = self.run_words(words, &simple.assignments, redirects, Lookup::All, tail);
        self.last_word = last.unwrap_or_default();
        if apart {
            self.restore_apart(scope);
        } else {
            self.restore_unless_last(scope, &result, false);
        }
        self.compounds.truncate(compounds);
        result
    }

    /// The command with every assignment among its arguments in front of it,
    /// for `set -k`.
    #[inline(never)]
    fn with_keywords(&self, simple: &Simple) -> Simple {
        let mut own = Simple {
            assignments: simple.assignments.clone(),
            words: Vec::new(),
        };
        for argument in &simple.words {
            let Argument::Word(word) = argument else {
                if let Argument::Assignment(assignment) = argument {
                    own.assignments.push(assignment.as_ref().clone());
                }
                continue;
            };
            let split = match word.0.first() {
                Some(Part::Lit(text)) => text.iter().position(|&b| b == b'=').map(|at| (text, at)),
                _ => None,
            };
            let Some((text, at)) = split else {
                own.words.push(argument.clone());
                continue;
            };
            let name = &text[..at];
            let append = name.ends_with(b"+");
            let name = name.strip_suffix(b"+").unwrap_or(name);
            if !is_name(name) {
                own.words.push(argument.clone());
                continue;
            }
            let mut value = word.clone();
            value.0[0] = Part::Lit(text[at + 1..].to_vec());
            // The value of an assignment has no brace expansion.
            value.0 = without_braces(value.0);
            own.assignments.push(Assignment {
                name: name.to_vec(),
                subscript: None,
                append,
                value: Assigned::Word(value),
            });
        }
        own
    }

    /// Whether the words before an argument make it a new local variable, so
    /// that it is not of the kind of the one that has the name now.
    fn starts(&self, words: &[Bytes], assignment: &Assignment) -> bool {
        let names = [&b"local"[..], b"declare", b"typeset"];
        let global = |word: &Bytes| word.starts_with(b"-") && word.contains(&b'g');
        !self.frames.is_empty()
            && words.iter().any(|word| names.contains(&&word[..]))
            && !words.iter().any(global)
            && !self.has_own(&assignment.name)
    }

    /// The word for an assignment that is an argument, as of `declare`.
    fn assignment_word(&mut self, assignment: &Assignment, words: &[Bytes]) -> Flow<Bytes> {
        let mut word = assignment.name.clone();
        if let Some(subscript) = &assignment.subscript {
            word.push(b'[');
            word.extend(self.expand_subscript_of(&assignment.name, subscript)?);
            word.push(b']');
        }
        match &assignment.value {
            Assigned::Word(value) => {
                word.extend(if assignment.append { &b"+="[..] } else { b"=" });
                word.extend(self.expand_text(value)?);
            }
            Assigned::Array { elements, .. } => {
                let maps = |word: &Bytes| word.starts_with(b"-") && word.contains(&b'A');
                let given = words.iter().any(maps);
                let map = given || self.is_map(&assignment.name) && !self.starts(words, assignment);
                let keyed = matches!(elements.first(), Some(Element::Keyed { .. }));
                let mut items = Vec::new();
                for element in elements {
                    match element {
                        // Only with `-A` is this known before the expansions.
                        Element::Word(_) if given && keyed => {
                            items.push(Member::word(written_element(element)));
                        }
                        _ if given && !keyed => items.push(self.word_of(element)?),
                        _ => self.member(element, given, &mut items)?,
                    }
                }
                if self.option(Opt::XTrace) {
                    let sign: &[u8] = if assignment.append { b"+=" } else { b"=" };
                    let values = items.iter().map(|item| match &item.subscript {
                        Some(key) => {
                            let sign: &[u8] = if item.append { b"+=" } else { b"=" };
                            let key = quote::single(key);
                            [b"[", &key[..], b"]", sign, &quote::single(&item.value)].concat()
                        }
                        None => quote::single(&item.value),
                    });
                    let values = values.collect::<Vec<_>>().join(&b' ');
                    self.trace(&[&word[..], sign, b"(", &values, b")"].concat())?;
                }
                if map {
                    items = self.keyed_members(&assignment.name, items);
                }
                let sign = if assignment.append { "+" } else { "" };
                word.extend(format!("\0{sign}{}", self.compounds.len()).bytes());
                self.compounds.push(items);
            }
        }
        Ok(word)
    }

    /// Expand the elements for the array of a name, which is associative if
    /// `map` says so.
    pub fn members(&mut self, name: &[u8], elements: &[Element], map: bool) -> Flow<Vec<Member>> {
        let mut items = Vec::new();
        if !map {
            for element in elements {
                self.member(element, false, &mut items)?;
            }
            return Ok(items);
        }
        if let Some(Element::Word(_)) = elements.first() {
            // The first element decides that these are keys and values in turn.
            for pair in elements.chunks(2) {
                let key = self.word_of(&pair[0])?;
                if key.value.is_empty() {
                    self.error_about(&written_element(&pair[0]), BAD_SUBSCRIPT);
                    continue;
                }
                items.push(key);
                if let Some(value) = pair.get(1) {
                    items.push(self.word_of(value)?);
                }
            }
            return Ok(items);
        }
        for element in elements {
            match element {
                Element::Word(_) => {
                    let subject = [name, b": ", &written_element(element)].concat();
                    self.error_about(&subject, NEEDS_SUBSCRIPT);
                }
                Element::Keyed {
                    subscript,
                    append,
                    value,
                } => {
                    let key = self.expand_subscript(subscript)?;
                    if key.is_empty() {
                        self.error_about(&written_element(element), BAD_SUBSCRIPT);
                        continue;
                    }
                    items.push(Member {
                        subscript: Some(key),
                        append: *append,
                        value: self.expand_text(value)?,
                    });
                }
            }
        }
        Ok(items)
    }

    /// Expand an element of an array, which is associative if `map` says so.
    /// It can make several.
    fn member(&mut self, element: &Element, map: bool, items: &mut Vec<Member>) -> Flow {
        match element {
            Element::Word(word) => {
                let mut fields = Vec::new();
                self.expand_fields(word, &mut fields)?;
                items.extend(fields.into_iter().map(Member::word));
            }
            Element::Keyed {
                subscript,
                append,
                value,
            } => items.push(Member {
                subscript: Some(self.expand_subscript(subscript)?),
                append: *append,
                value: match map {
                    true => self.expand_text(value)?,
                    false => self.expand_single(value)?,
                },
            }),
        }
        Ok(())
    }

    /// Expand an element that is a key or a value by its place. There a
    /// subscript is only text.
    fn word_of(&mut self, element: &Element) -> Flow<Member> {
        Ok(match element {
            Element::Word(word) => Member::word(self.expand_single(word)?),
            Element::Keyed {
                subscript,
                append,
                value,
            } => Member::word(assigned_element(
                &self.expand_subscript(subscript)?,
                *append,
                &self.expand_single(value)?,
            )),
        })
    }

    /// The elements of `declare` that an associative array can have. It
    /// expands them all first, and its messages show the results.
    fn keyed_members(&mut self, name: &[u8], items: Vec<Member>) -> Vec<Member> {
        let mut kept = Vec::new();
        if items.first().is_some_and(|item| item.subscript.is_none()) {
            let mut words = items.into_iter().map(|item| match item.subscript {
                Some(key) => Member::word(assigned_element(&key, item.append, &item.value)),
                None => item,
            });
            while let Some(key) = words.next() {
                let value = words.next();
                if key.value.is_empty() {
                    self.error_about(b"''", BAD_SUBSCRIPT);
                    continue;
                }
                kept.push(key);
                kept.extend(value);
            }
            return kept;
        }
        for item in items {
            let value = quote::single(&item.value);
            match &item.subscript {
                Some(key) if key.is_empty() => {
                    let subject = assigned_element(b"''", item.append, &value);
                    self.error_about(&subject, BAD_SUBSCRIPT);
                }
                Some(_) => kept.push(item),
                None => self.error_about(&[name, b": ", &value].concat(), NEEDS_SUBSCRIPT),
            }
        }
        kept
    }

    fn assign_all(&mut self, assignments: &[Assignment]) -> Flow {
        for assignment in assignments {
            self.assign_one(assignment)?;
        }
        Ok(())
    }

    /// The assignments before a command. In bash, one to a read-only variable
    /// is only an error to report. Under POSIX rules it ends the line, or the
    /// script if the command is a special built-in.
    fn assign_for(&mut self, assignments: &Before, special: bool, stay: bool) -> Flow {
        for (name, assignment) in &assignments.all {
            if let (true, Some(subscript)) = (self.bash, &assignment.subscript) {
                let subscript = written_all(subscript);
                let name = [b"`", &assignment.name[..], b"[", &subscript, b"]'"].concat();
                self.error_about(&name, "not a valid identifier");
                continue;
            }
            let status = self.status;
            let depth = (!stay).then_some(assignments);
            let result = self.assign_given(name, assignment, depth);
            let ends = matches!(result, Ok(()) | Err(Unwind::Exit));
            let variable = self.variables.get(name);
            if ends || !self.bash || !variable.is_some_and(|v| v.readonly) {
                result?;
            } else if self.lenient() {
                self.status = status;
            } else {
                self.status = 1;
                return Err(match special {
                    true => Unwind::Abort,
                    false if self.watched() => Unwind::Exit,
                    false => Unwind::Discard,
                });
            }
        }
        Ok(())
    }

    /// Give a command a variable of its own, which hides the one that `name`
    /// has and none of the attributes of that one. It is traced once it is
    /// made, so that a `BASH_XTRACEFD` there counts for itself.
    fn assign_given(
        &mut self,
        name: &Bytes,
        assignment: &Assignment,
        before: Option<&Before>,
    ) -> Flow {
        let trace = self.option(Opt::XTrace);
        let append = assignment.append;
        let value = match &assignment.value {
            Assigned::Word(value) => self.expand_text(value)?,
            Assigned::Array { elements, .. } => self.array_text(elements)?,
        };
        let text = trace.then(|| {
            let sign: &[u8] = if append { b"+=" } else { b"=" };
            [&assignment.name[..], sign, &self.assigned(&value)].concat()
        });
        let hidden = self.variables.get(name);
        if hidden.is_some_and(|hidden| hidden.readonly) {
            if self.dash {
                self.can_change(name);
            } else {
                self.error_about(&assignment.name, "readonly variable");
            }
            return Err(self.abort());
        }
        let Some(before) = before else {
            self.assign(name, value)?;
            return text.map_or(Ok(()), |text| self.trace_assignment(text));
        };
        // The shell's own arrays, such as `FUNCNAME`, take no value.
        if !hidden.is_some_and(|hidden| hidden.own.is_some_and(|own| own.is_fixed().0)) {
            self.give(name, before.depth, before.command, append);
            let place = Place {
                name: name.clone(),
                key: None,
            };
            self.put(&place, value, append)?;
            let text = self.variables.get(name).and_then(Variable::text).cloned();
            let own = Variable {
                export: true,
                given: true,
                ..Variable::new(text.unwrap_or_default())
            };
            self.variables.insert(name.clone(), own);
        }
        text.map_or(Ok(()), |text| self.trace_assignment(text))
    }

    /// The value that `x=(...)` before a command has there, which is text.
    fn array_text(&mut self, elements: &[Element]) -> Flow<Bytes> {
        let mut words = Vec::new();
        for element in elements {
            let (mut text, value) = match element {
                Element::Word(word) => (Vec::new(), word),
                Element::Keyed {
                    subscript,
                    append,
                    value,
                } => {
                    let key = self.expand_subscript(subscript)?;
                    let sign: &[u8] = if *append { b"]+=" } else { b"]=" };
                    ([b"[", &key[..], sign].concat(), value)
                }
            };
            let mut value = value.clone();
            value.0 = without_braces(value.0);
            text.extend(self.expand_text(&value)?);
            words.push(text);
        }
        Ok([&b"("[..], &words.join(&b' '), b")"].concat())
    }

    fn assign_one(&mut self, assignment: &Assignment) -> Flow {
        let trace = self.option(Opt::XTrace);
        let sign: &[u8] = if assignment.append { b"+=" } else { b"=" };
        match (&assignment.value, &assignment.subscript) {
            (
                Assigned::Array {
                    member: Some(member),
                    ..
                },
                _,
            ) => {
                self.error_about(member, "cannot assign list to array member");
                return Err(self.abort());
            }
            (
                Assigned::Array {
                    elements, source, ..
                },
                _,
            ) => {
                let name = self.follow(&assignment.name).0;
                if trace {
                    self.trace(&[&assignment.name[..], sign, source].concat())?;
                }
                let items = self.members(&name, elements, self.is_map(&name))?;
                self.put_array(&name, items, assignment.append)
            }
            (Assigned::Word(value), None) if !assignment.append => {
                let value = self.expand_text(value)?;
                if trace {
                    let text = [&assignment.name[..], b"=", &self.assigned(&value)].concat();
                    self.trace_assignment(text)?;
                }
                self.assign(&assignment.name, value)
            }
            (Assigned::Word(value), subscript) => {
                // In bash the value comes before the subscript, also in the trace.
                let early = match subscript {
                    Some(_) if self.bash => Some(self.expand_text(value)?),
                    _ => None,
                };
                if let (Some(value), Some(subscript), true) = (&early, subscript, trace) {
                    let written = written_subscript(subscript);
                    let text = [&assignment.name[..], b"[", &written, b"]", sign];
                    self.trace(&[&text.concat()[..], &self.assigned(value)].concat())?;
                }
                let traced = early.is_some();
                let key = match subscript {
                    // One that only becomes empty is the first element.
                    Some(parts) if parts.is_empty() && !self.is_map(&assignment.name) => {
                        let subject = [&assignment.name[..], b"[]"].concat();
                        self.error_about(&subject, "bad array subscript");
                        return Err(self.abort());
                    }
                    Some(subscript) => {
                        let key = self.expand_subscript_of(&assignment.name, subscript)?;
                        if key.is_empty() && self.bash && self.is_map(&assignment.name) {
                            let written = written_all(subscript);
                            let subject = [&assignment.name[..], b"[", &written, b"]"].concat();
                            self.error_about(&subject, "bad array subscript");
                            return Err(self.abort());
                        }
                        Some(key)
                    }
                    None => None,
                };
                let value = match early {
                    Some(value) => value,
                    None => self.expand_text(value)?,
                };
                if trace && !traced {
                    let mut text = assignment.name.clone();
                    if let Some(key) = &key {
                        text.extend([b"[", &key[..], b"]"].concat());
                    }
                    text.extend(sign);
                    text.extend(self.assigned(&value));
                    self.trace(&text)?;
                }
                let place = self.place(&assignment.name, key.as_deref())?;
                self.put(&place, value, assignment.append)
            }
        }
    }

    /// Run an expanded command. The caller restores its redirections.
    pub fn run_words(
        &mut self,
        words: Vec<Bytes>,
        assignments: &[Assignment],
        redirects: &[Redirect],
        lookup: Lookup,
        tail: bool,
    ) -> Flow {
        let scope = self.saved.len();
        let builtin = builtins::known(&words[0], self);
        let special =
            builtin.is_some_and(|b| b.special) && lookup == Lookup::All && !self.lenient();
        let function = self
            .functions
            .get(&words[0])
            .filter(|_| lookup == Lookup::All && !special)
            .cloned();
        let run = match function {
            Some(body) => Run::Function(body),
            None => builtin.map_or(Run::File, Run::Builtin),
        };
        if let (Run::File, Lookup::Builtins) = (&run, lookup) {
            self.error_about(
                &[b"builtin: ", &words[0][..]].concat(),
                "not a shell builtin",
            );
            self.status = 1;
            return Ok(());
        }
        // In bash `command` and `builtin` have no trace besides their own.
        let shows = lookup == Lookup::All || !self.bash && !self.dash;
        let later = self.dash && !redirects.is_empty();
        if assignments.is_empty() && shows && !later {
            self.trace_command(&words)?;
        }
        let assignments = if assignments.is_empty() {
            None
        } else {
            let calls = matches!(run, Run::Function(_));
            self.commands += u64::from(!calls);
            Some(Before {
                all: self.name_assigned(assignments),
                depth: self.frames.len() + usize::from(calls),
                command: if calls { 0 } else { self.commands },
            })
        };
        let modes = assignments.as_ref().and_then(|before| self.modes(before));
        let given = Given {
            command: assignments.as_ref().map_or(0, |before| before.command),
            lasts: false,
        };
        // `command export` is the same as `export`.
        let outer = (lookup == Lookup::All).then(|| std::mem::replace(&mut self.given, given));
        let builtin = matches!(run, Run::Builtin(_));
        let in_builtin = std::mem::replace(&mut self.in_builtin, builtin);
        let redirected = !redirects.is_empty();
        self.redirected += usize::from(redirected);
        let result = self.run_with(&words, assignments.as_ref(), run, redirects, tail);
        self.redirected -= usize::from(redirected);
        self.in_builtin = in_builtin;
        // For `command exec` the redirections belong to `command`.
        if lookup == Lookup::All && std::mem::take(&mut self.keeps_redirects) {
            self.keep(scope);
        }
        // POSIX mode counts if it is on both before and after the command.
        let lasts = self.given.lasts && lookup == Lookup::All && !self.lenient();
        if let Some(outer) = outer {
            self.given = outer;
        }
        if let Some(before) = assignments.filter(|_| !self.ends_shell(&result)) {
            self.end_given(before.command, lasts, words[0] == b"command");
            if let Some(modes) = modes.filter(|_| !lasts) {
                for (toggle, on) in modes {
                    self.toggles.set(toggle, on);
                }
            }
        }
        if redirected && self.failing && result.is_err() {
            self.restore(scope);
            self.run_failure_action(false);
        }
        result
    }

    /// The variables that the assignments before a command are to. For a name
    /// reference it is the one that this leads to, or the reference itself if
    /// that is an element or nothing yet.
    fn name_assigned<'a>(&self, assignments: &'a [Assignment]) -> Vec<(Bytes, &'a Assignment)> {
        let named = assignments.iter().map(|assignment| {
            let mut name = assignment.name.clone();
            if self.is_reference(&name) {
                let (target, subscript) = self.follow(&name);
                if subscript.is_none() && is_name(&target) {
                    name = target;
                }
            }
            (name, assignment)
        });
        named.collect()
    }

    /// The settings that POSIX mode turns on, where it is for one command.
    fn modes(&self, before: &Before) -> Option<[(Toggle, bool); 3]> {
        let named = |(name, _): &(Bytes, &Assignment)| name == b"POSIXLY_CORRECT";
        let toggles = [
            Toggle::ExpandAliases,
            Toggle::InheritErrExit,
            Toggle::ShiftVerbose,
        ];
        (self.bash && before.all.iter().any(named))
            .then(|| toggles.map(|toggle| (toggle, self.toggles.is(toggle))))
    }

    /// Make the assignments before a command and its redirections, and run it.
    ///
    /// In bash the assignments come first. So what they expand, their trace,
    /// and their messages have the descriptors from before the command, whatever
    /// that is, and they are made also when a redirection fails. The redirections
    /// come after the trace of the command. Each one has the descriptors that
    /// those before it made, and none sees the assignments. Those of a program
    /// are made by its own process, so that the shell writes how it died, and
    /// runs a trap, with its own. No copy that the shell keeps of a descriptor
    /// is ever there for a process, or for a script to name.
    ///
    /// In `psh` the redirections come first, as POSIX says, and an assignment
    /// has them. Only the trace goes to the standard error from before.
    fn run_with(
        &mut self,
        words: &[Bytes],
        assignments: Option<&Before>,
        run: Run,
        redirects: &[Redirect],
        tail: bool,
    ) -> Flow {
        let scope = self.saved.len();
        let program = matches!(run, Run::File);
        let command = assignments.map_or(0, |before| before.command);
        let special = matches!(run, Run::Builtin(builtin) if builtin.special);
        // The keyboard can interrupt a child that waits to open a FIFO, but
        // not an interactive shell.
        let plain = self.interactive && redirects.iter().all(Redirect::is_plain);
        let in_child = program && (self.bash || plain && assignments.is_none());
        let (own, later) = redirects.split_at(if in_child { 0 } else { redirects.len() });
        let settles = std::mem::take(&mut self.settles);
        if self.bash {
            if settles {
                if program || words[0] == b"command" {
                    self.traps.passes = false;
                } else if self.traps.passes {
                    self.traps.unmute();
                }
            }
            if let Some(assignments) = assignments {
                self.assign_before(words, assignments, program, special)?;
            }
        }
        // Those of a built-in or a function in a pipeline count as inside it,
        // unlike the assignments.
        let outside = std::mem::take(&mut self.outside);
        let hidden = if assignments.is_some() { own } else { &[] };
        // Those of `command prog` are the program's.
        let calls = matches!(run, Run::Function(_));
        let programs = usize::from(outside && !calls && builtins::command_starts(words, self));
        self.subshells -= programs;
        // The other shells still write a trace, for which they need what was there before.
        let stay = settles && self.bash;
        let open = |shell: &mut Self| match stay {
            true => shell.redirect_for_good(own),
            false => shell.redirect(own),
        };
        let opened = if hidden.is_empty() {
            open(self)
        } else {
            self.without_given(command, open)
        };
        self.subshells += programs;
        self.outside = outside;
        if !opened? {
            self.status = self.failure();
            let ends = special && !self.lenient();
            return if ends { Err(Unwind::Abort) } else { Ok(()) };
        }
        if !self.bash && (assignments.is_some() || self.dash && !redirects.is_empty()) {
            let outer = self.trace_scope.replace(scope);
            let result = match assignments {
                Some(assignments) => self.assign_before(words, assignments, program, special),
                None => self.trace_command(words),
            };
            self.trace_scope = outer;
            result?;
        }
        if settles && (!self.dash || program) {
            self.keep(scope);
        }
        if assignments.is_some() {
            self.given.lasts = special && !self.lenient();
        }
        self.outside &= matches!(run, Run::File);
        self.heed_interrupt()?;
        match run {
            Run::Function(function) => self.call(&function, words.to_vec()),
            Run::Builtin(builtin) => {
                self.own.tail = tail;
                self.run_builtin(builtin, words)?;
                // One of `enable -f` does not know that it is a special one.
                let wrong = special && self.status == 2 && self.loaded.contains_key(builtin.name);
                match wrong && !self.lenient() {
                    true => Err(Unwind::Abort),
                    false => Ok(()),
                }
            }
            Run::File => self.run_program(words, command, scope, later, tail),
        }
    }

    /// Make the assignments before a command, and show it in a trace.
    fn assign_before(
        &mut self,
        words: &[Bytes],
        assignments: &Before,
        program: bool,
        special: bool,
    ) -> Flow {
        let assigning = std::mem::replace(&mut self.assigning, true);
        self.for_program = program;
        // In dash they stay after a special built-in, as others do that are not for a program.
        let stay = self.dash && special && !(words.len() > 1 && words[0] == b"exec");
        let result = self.assign_for(assignments, special, stay);
        self.for_program = false;
        self.assigning = assigning;
        result?;
        if self.bash && self.option(Opt::XTrace) && self.subshells == 0 {
            // The line does not see them, except in a subshell. One of them can
            // be PS4, which is for the command alone.
            let given = self.take_given(assignments.command);
            let outer = self.set_aside.replace((assignments.command, given));
            let result = self.trace_command(words);
            if let Some((_, given)) = std::mem::replace(&mut self.set_aside, outer) {
                self.give_back(given);
            }
            return result;
        }
        self.trace_command(words)
    }

    #[inline(never)]
    fn run_builtin(&mut self, builtin: &'static Builtin, words: &[Bytes]) -> Flow {
        if self.bash && words.get(1).is_some_and(|word| word == b"--help") {
            if let Some(shown) = help::for_builtin(self, &words[0]) {
                self.status = shown?;
                return Ok(());
            }
        }
        let status = self.act(builtin, words)?;
        // A signal that ends the shell leaves `$?` to the action for EXIT.
        let ends = self.bash && status > 128 && self.traps.ending().is_some();
        if !ends {
            self.status = status;
        }
        if self.interactive && self.bash {
            self.jobs.asks_again(&words[0]);
        }
        Ok(())
    }

    #[inline(never)]
    fn run_program(
        &mut self,
        words: &[Bytes],
        command: u64,
        scope: usize,
        later: &[Redirect],
        tail: bool,
    ) -> Flow {
        // The next `exit` asks about jobs again.
        self.jobs.warned = 0;
        if self.restricted && words[0].contains(&b'/') {
            let reason = "restricted: cannot specify `/' in command names";
            self.error_about(&words[0], reason);
            self.status = 1;
            return Ok(());
        }
        let found = self.look_up(&words[0]);
        if self.toggles.is(Toggle::AutoCd) && self.is_typed() {
            let absent = match &found {
                Found::Path(path) => is_directory(path),
                _ => is_directory(&words[0]),
            };
            if absent {
                return self.go_there(words, later);
            }
        }
        let outer = self.trace_scope.replace(scope);
        let result = self.external(words, command, later, found, tail);
        self.trace_scope = outer;
        result
    }

    /// Go to a directory whose name stands where a command should be.
    fn go_there(&mut self, words: &[Bytes], redirects: &[Redirect]) -> Flow {
        let mut all = vec![b"cd".to_vec(), b"--".to_vec()];
        all.extend_from_slice(words);
        let shown: Vec<_> = all.iter().map(|word| quote::word(word)).collect();
        self.error_text(&[&shown.join(&b' ')[..], b"\n"].concat());
        if !self.redirect(redirects)? {
            self.status = 1;
            return Ok(());
        }
        if let Some(own) = self.functions.get(&b"cd"[..]).cloned() {
            return self.call(&own, all);
        }
        self.status = directory::cd(self, &all)?;
        Ok(())
    }

    #[inline(never)]
    fn trace_assignment(&mut self, text: Bytes) -> Flow {
        if !self.dash {
            return self.trace(&text);
        }
        // It shows them in the line of the command.
        self.own.assignments.extend(text);
        self.own.assignments.push(b' ');
        Ok(())
    }

    /// The status of a redirection that fails.
    fn failure(&self) -> i32 {
        if self.dash { TROUBLE } else { FAILURE }.into()
    }

    /// Do what a built-in does.
    fn act(&mut self, builtin: &'static Builtin, words: &[Bytes]) -> Flow<i32> {
        if self.dash {
            return crate::dash::builtins::call(self, builtin, words);
        }
        (builtin.run)(self, words)
    }

    #[inline(never)]
    fn trace_command(&mut self, words: &[Bytes]) -> Flow {
        if self.option(Opt::XTrace) {
            self.trace_words(words)?;
        }
        Ok(())
    }

    /// `$LINENO` for a line of what the shell reads.
    fn line_of(&self, line: usize) -> usize {
        match self.lines_before {
            0 => line,
            before => line.saturating_sub(before).max(1),
        }
    }

    pub fn call(&mut self, function: &Function, mut words: Vec<Bytes>) -> Flow {
        if self.dash && self.frames.len() >= crate::dash::MOST_CALLS {
            self.error(crate::dash::TOO_DEEP);
            return Err(self.abort());
        }
        if self.is_too_deep() {
            self.error_about(&words[0], "functions are nested too deeply");
            return Err(self.abort());
        }
        let name = words.remove(0);
        let line = self.line;
        // Messages name the file of the function.
        let mut source = None;
        if self.bash {
            self.check_nesting(&name)?;
            source = Some(std::mem::replace(&mut self.source, function.file.to_vec()));
            self.calls.push(Call {
                name,
                file: function.file.clone(),
                line: self.failed_line.unwrap_or(line),
            });
        }
        let failed_line = self.failed_line;
        let counted = self.count_arguments(&words);
        let before = self.lines_before;
        self.lines_before = if self.bash && self.session && self.scripts.is_empty() {
            function.body.line.saturating_sub(1)
        } else {
            0
        };
        let traps = self
            .traps
            .pseudo
            .then(|| self.set_aside_pseudo(function.trace));
        let parameters = std::mem::replace(&mut self.parameters, words.into());
        let getopts = std::mem::replace(&mut self.own.getopts, crate::dash::START);
        let replaced = self.replaced;
        let loops = self.loops;
        if !self.acts_as(43) {
            self.loops = 0;
        }
        self.returns += 1;
        self.frames.push(Frame::default());
        let (mut result, mut refused) = (Ok(()), false);
        if self.traps.pseudo {
            // The function itself is a command to DEBUG.
            self.line = self.line_of(function.body.line);
            match self.debug_answer() {
                Ok(0) => {}
                Ok(answer) => {
                    self.status = answer;
                    refused = true;
                }
                Err(unwind) => result = Err(unwind),
            }
        }
        if result.is_ok() && !refused {
            result = self.command(&function.body, false);
            result = result.and_then(|()| self.check_end());
        }
        if self.bash && self.traps.pseudo {
            // The action for RETURN has the line of the function, unless
            // `return` ended it.
            let returned = self.returned.take();
            let returned = returned.filter(|_| matches!(result, Err(Unwind::Return)));
            let own = || self.line_of(function.body.line);
            self.line = returned.unwrap_or_else(own);
        }
        result = self.run_return(result);
        if let Some(traps) = traps {
            self.bring_back_pseudo(traps);
        }
        self.failed_line = failed_line;
        self.lines_before = before;
        if let Some(source) = source {
            self.source = source;
            self.calls.pop();
            self.line = line;
        }
        if counted {
            self.arguments.pop();
        }
        self.end_outside();
        // In dash the action for EXIT still has the variables.
        if !self.ends_shell(&result) {
            self.leave_frame();
        }
        self.returns -= 1;
        self.loops = loops;
        self.parameters = parameters;
        self.own.getopts = getopts;
        self.replaced = replaced;
        match result {
            Err(Unwind::Return) => Ok(()),
            result => result,
        }
    }

    /// Count one more function, for `FUNCNEST`.
    #[inline(never)]
    fn check_nesting(&mut self, name: &[u8]) -> Flow {
        let most = self.value(b"FUNCNEST").and_then(|text| number(&text));
        let most = most.and_then(|most| usize::try_from(most).ok());
        let Some(most) = most.filter(|&most| most > 0 && self.frames.len() >= most) else {
            return Ok(());
        };
        let reason = format!("maximum function nesting level exceeded ({most})");
        self.error_about(name, &reason);
        self.status = FAILURE.into();
        Err(Unwind::Discard)
    }

    /// Whether dash ends with this result of a command, except that `command`
    /// can make a mere status of it.
    fn ends_shell(&self, result: &Flow) -> bool {
        let error = matches!(result, Err(Unwind::Abort)) && !self.interactive;
        self.dash && (error || matches!(result, Err(Unwind::Exit)))
    }

    /// Leave the functions and commands that an error ended.
    pub fn leave_to(&mut self, frames: usize, layers: usize) {
        while self.frames.len() > frames {
            self.leave_frame();
        }
        self.drop_layers(layers);
    }

    /// Put back what a function had of its own.
    #[inline(never)]
    fn leave_frame(&mut self) {
        let frame = self.frames.pop().unwrap_or_default();
        self.end_layers();
        if let Some(getopts) = frame.getopts {
            self.getopts = getopts;
        }
        if let Some(options) = frame.options {
            options::restore(self, options);
        }
    }

    /// Run a program. The child makes the redirections, which do not see the
    /// assignments before `command`.
    pub fn external(
        &mut self,
        words: &[Bytes],
        command: u64,
        redirects: &[Redirect],
        found: Found,
        tail: bool,
    ) -> Flow {
        let stays = !tail || self.stays();
        let outside = std::mem::take(&mut self.outside);
        let scope = self.saved.len();
        let mut redirects = redirects;
        if let (true, Found::Path(path)) = (stays, &found) {
            let direct = self.starts_directly(command, redirects)?;
            if let Some(defaults) = direct.then(|| self.traps.defaults(false)).flatten() {
                let opened = self.redirect(redirects);
                if !matches!(opened, Ok(true)) {
                    self.restore_apart(scope);
                    self.status = self.failure();
                    return opened.map(|_| ());
                }
                match self.start(words, path, defaults) {
                    Ok(pid) => {
                        self.restore_apart(scope);
                        let mut job = self.new_job(self.text.clone());
                        job.join(pid);
                        return self.finish_foreground(job).map(|_| ());
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        self.restore_apart(scope);
                        return Err(self.cannot_fork(&error));
                    }
                    // A copy of the shell says why, or runs the commands of the file.
                    // It has the files that are open now, because opening one again
                    // can fail, wait, or lose what is in it.
                    Err(_) => redirects = &[],
                }
            }
        }
        if stays && self.dash && redirects.is_empty() && !matches!(found, Found::Path(_)) {
            // There is nothing to start a process for.
            return self.execute(words, found);
        }
        if stays {
            let mut job = self.new_job(self.text.clone());
            let result = self.spawn(Some((&mut job, true)));
            if !matches!(result, Ok(Fork::Child)) {
                self.hand_over(&job);
                self.restore_apart(scope);
            }
            if result.is_err() {
                self.take_terminal(&mut job);
            }
            if let Fork::Parent(pid) = result? {
                job.join(pid);
                return self.finish_foreground(job).map(|_| ());
            }
        }
        // This shell itself becomes the command.
        let whole = tail && self.bash && self.from_string && self.subshells == 0;
        if whole && !self.stays() && redirects.is_empty() {
            self.step_down();
        }
        self.finish_child(|shell| {
            if !redirects.is_empty() {
                let given = shell.take_given(command);
                // The process of a program is no subshell.
                shell.subshells -= usize::from(stays) + usize::from(outside);
                let ends = shell.ends.len();
                let opened = shell.redirect_for_good(redirects);
                // The redirections have opened the names of theirs.
                shell.ends.truncate(ends);
                if !opened? {
                    shell.status = shell.failure();
                    return Ok(());
                }
                shell.give_back(given);
            }
            let handler = shell.functions.get(&b"command_not_found_handle"[..]);
            let handler = handler.filter(|_| shell.bash && matches!(found, Found::Nothing));
            if let Some(handler) = handler.cloned() {
                let words = [&[b"command_not_found_handle".to_vec()], words].concat();
                // It runs in the place of the program.
                shell.traps.enter(Session::default());
                return shell.call(&handler, words);
            }
            shell.execute(words, found)
        })
    }

    /// Whether a program needs nothing of its process before it starts but the
    /// redirections, which cannot change the shell or reach its own descriptors.
    fn starts_directly(&mut self, command: u64, redirects: &[Redirect]) -> Flow<bool> {
        if self.interactive
            || self.control
            || self.traps.passes
            || self.is_stack_wide()
            || !self.ends.is_empty()
        {
            return Ok(false);
        }
        if redirects.is_empty() {
            return Ok(true);
        }
        if command != 0 || self.traps.handles_any() || self.toggles.is(Toggle::FailGlob) {
            return Ok(false);
        }
        for redirect in redirects {
            if redirect.variable.is_some() || !self.opens_apart(&redirect.target)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Start a program in a process of its own, with the signals that `defaults` of
    /// the traps gives. An error is `WouldBlock` if there can be no more processes,
    /// and else about the program.
    fn start(&mut self, words: &[Bytes], path: &Bytes, defaults: SignalSet) -> io::Result<i32> {
        let strings: Result<Vec<_>, _> = words.iter().cloned().map(CString::new).collect();
        let (arguments, own_path) = (strings?, CString::new(path.clone())?);
        let environment = if self.bash {
            let old = self.variables.insert(b"_".to_vec(), named_program(path));
            let environment = self.environment();
            match old {
                Some(old) => self.variables.insert(b"_".to_vec(), old),
                None => self.variables.remove(&b"_"[..]),
            };
            environment
        } else {
            self.environment()
        };
        self.poll_before_start();
        let endings = self.traps.endings();
        let pid = sys::start(&own_path, &arguments, &environment, defaults, endings)?;
        self.jobs.started(pid);
        Ok(pid)
    }

    /// Find a command and, with `set -h`, remember where it was.
    pub fn look_up(&mut self, name: &[u8]) -> Found {
        if name.contains(&b'/') {
            return Found::Path(name.to_vec());
        }
        if !self.option(Opt::HashAll) {
            return self.search_path(name, &self.value(b"PATH").unwrap_or_default());
        }
        if let Some((path, remembered)) = self.known_path(name) {
            if let Some((_, uses, _)) = self.hashed.get_mut(name).filter(|_| remembered) {
                *uses += 1;
            }
            return Found::Path(path);
        }
        self.hashed.remove(name);
        let found = self.search_path(name, &self.value(b"PATH").unwrap_or_default());
        if let Found::Path(path) = &found {
            // In psh, `cd` would change the meaning of a relative one.
            let empty = || self.value(b"PATH").is_none_or(|path| path.is_empty());
            if self.dash || self.bash && !empty() || path.starts_with(b"/") {
                self.hashed.insert(name.to_vec(), (path.clone(), 1, false));
            }
        }
        found
    }

    /// Where a command is as far as the shell remembers that, if it still holds, and whether
    /// that is the remembered path. In dash, no path holds after a change of the working
    /// directory. In the other shells, a file there comes before a path that is remembered from
    /// a later part of `PATH`, but not before one that was given by hand.
    fn known_path(&self, name: &[u8]) -> Option<(Bytes, bool)> {
        let (path, uses, given) = self.hashed.get(name)?;
        if !is_executable(path) || self.dash && *uses == crate::dash::STALE {
            return None;
        }
        if !self.dash && !given {
            let folders = self.value(b"PATH").unwrap_or_default();
            if folders
                .split(|&b| b == b':')
                .any(|part| matches!(part, b"" | b"."))
            {
                let before = candidates(name, &folders).take_while(|own| own != path);
                let here = [b"./", name].concat();
                if before.into_iter().any(|own| own == here) && is_executable(&here) {
                    return Some((here, false));
                }
            }
        }
        Some((path.clone(), true))
    }

    /// The path that is remembered for a command, as the built-ins show it.
    pub fn remembered(&self, name: &[u8]) -> Option<Bytes> {
        let (path, ..) = self.hashed.get(name)?;
        let here = !path.starts_with(b"/") && !path.starts_with(b"./") && is_executable(path);
        Some([if here { &b"./"[..] } else { b"" }, path].concat())
    }

    /// The files that a command could be, without those that `EXECIGNORE`
    /// names.
    pub fn commands_in(&self, name: &[u8], path: &[u8]) -> Vec<Bytes> {
        let ignored = self.value(b"EXECIGNORE").unwrap_or_default();
        let ignored = ignored.split(|&b| b == b':');
        let ignored: Vec<_> = ignored
            .map(|text| Pattern::plain(text, self.charset()))
            .collect();
        candidates(name, path)
            .filter(|path| is_executable(path))
            .filter(|path| !ignored.iter().any(|pattern| pattern.matches(path)))
            .collect()
    }

    /// The file of a command.
    pub fn search_path(&self, name: &[u8], path: &[u8]) -> Found {
        let ignores = self.bash
            && self
                .value(b"EXECIGNORE")
                .is_some_and(|text| !text.is_empty());
        if !ignores || name.is_empty() || name.contains(&b'/') {
            let found = search(name, path);
            // One that is no file is found too, and then does not start.
            let missing = self.dash && matches!(found, Found::Nothing) && !name.is_empty();
            let mut all = candidates(name, path).filter(|_| missing);
            let folder = all.find(|path| Path::new(OsStr::from_bytes(path)).is_dir());
            return folder.map_or(found, Found::Denied);
        }
        let mut files = self.commands_in(name, path).into_iter();
        files.next().map_or(Found::Nothing, Found::Path)
    }

    /// Replace the process with a command, or set the status that says why
    /// not.
    pub fn execute(&mut self, words: &[Bytes], found: Found) -> Flow {
        if let (Found::Path(path), true) = (&found, self.bash) {
            self.variables.insert(b"_".to_vec(), named_program(path));
        }
        let environment = self.environment();
        self.execute_with(words, found, &environment)
    }

    /// A name for a message of bash, in `$'...'` if it has control characters.
    pub fn readable<'a>(&self, name: &'a [u8]) -> Cow<'a, [u8]> {
        let charset = self.charset();
        if self.bash && quote::has_controls(name, charset) {
            quote::ansi(name, charset).into()
        } else {
            name.into()
        }
    }

    pub fn execute_with(&mut self, words: &[Bytes], found: Found, environment: &[CString]) -> Flow {
        let path = match found {
            // Without a name there is nothing to look for.
            _ if self.dash && words[0].is_empty() => {
                self.error_about(b"", "Permission denied");
                self.status = NOT_FOUND.into();
                return Ok(());
            }
            Found::Path(path) => path,
            // It was looked for in `PATH`, where none could run.
            Found::Denied(_) if self.dash => {
                self.error_about(&words[0], "Permission denied");
                self.status = NOT_FOUND.into();
                return Ok(());
            }
            Found::Denied(path) => {
                self.error_about(&path, "Permission denied");
                self.status = CANNOT_EXECUTE.into();
                return Ok(());
            }
            Found::Nothing => {
                let path = self.value(b"PATH").unwrap_or_default();
                let reason = match self.bash {
                    true if path.is_empty() => "No such file or directory",
                    true => "command not found",
                    false => MISSING,
                };
                self.error_about(&self.readable(&words[0]), reason);
                self.status = NOT_FOUND.into();
                return Ok(());
            }
        };
        // An argument has no NUL, because the input drops them.
        let strings: Result<Vec<_>, _> = words.iter().cloned().map(CString::new).collect();
        let (Ok(arguments), Ok(own_path)) = (strings, CString::new(path.clone())) else {
            self.error_about(&path, "Invalid argument");
            self.status = CANNOT_EXECUTE.into();
            return Ok(());
        };
        let held = self.hand_over_names()?;
        let session = self.traps.enter(Session::default());
        if self.traps.passes {
            self.traps.unmute();
        }
        if let Some(number) = self.traps.leave(true) {
            self.traps.leave(false);
            self.die(number);
        }
        self.restore_stack();
        let error = sys::execute(&own_path, &arguments, environment);
        self.traps.leave(false);
        // execve(2) ENOEXEC, which is 8 on these targets.
        const ENOEXEC: i32 = 8;
        let file = Path::new(OsStr::from_bytes(&path));
        if error.raw_os_error() == Some(ENOEXEC) {
            return self.run_script(words, &path);
        }
        if let Some(mut held) = held {
            let _ = held.write_all(b"-");
        }
        // A failed `exec` leaves the session running, as deep as it is.
        self.traps.enter(session);
        let _ = self.is_too_deep();
        let reason = if self.dash {
            match error.kind() {
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
                    MISSING.to_owned()
                }
                _ => file_error(&error),
            }
        } else if file.is_dir() {
            "Is a directory".to_owned()
        } else if error.kind() == std::io::ErrorKind::NotFound && file.exists() {
            // The interpreter that the file names is missing.
            "cannot execute: required file not found".to_owned()
        } else if error.kind() == std::io::ErrorKind::NotFound && !self.bash {
            MISSING.to_owned()
        } else {
            file_error(&error)
        };
        let astray = self.dash
            && matches!(
                error.kind(),
                std::io::ErrorKind::NotADirectory | std::io::ErrorKind::InvalidFilename
            );
        self.status = if error.kind() == std::io::ErrorKind::NotFound || astray {
            NOT_FOUND.into()
        } else {
            CANNOT_EXECUTE.into()
        };
        self.error_about(if self.dash { &words[0] } else { &path }, &reason);
        Ok(())
    }

    /// Run a file without an interpreter line in a fresh shell.
    fn run_script(&mut self, words: &[Bytes], path: &[u8]) -> Flow {
        let opened = Script::open(path).and_then(|mut script| Ok((script.is_binary()?, script)));
        let (binary, script) = match opened {
            Ok(opened) => opened,
            Err(error) => {
                self.error_about(path, &file_error(&error));
                self.status = CANNOT_EXECUTE.into();
                return Ok(());
            }
        };
        if binary {
            let reason = if self.dash {
                "Exec format error"
            } else {
                "cannot execute binary file: Exec format error"
            };
            self.error_about(path, reason);
            self.status = CANNOT_EXECUTE.into();
            return Ok(());
        }
        if self.is_too_deep() {
            self.error_about(path, "scripts are nested too deeply");
            self.status = CANNOT_EXECUTE.into();
            return Ok(());
        }
        self.traps.enter_child(false, false, &[]);
        let mut shell = Shell::new(self.program, path.to_vec(), words[1..].to_vec());
        // It has what is left of the same stack.
        shell.share_stack(self);
        // A new shell does not keep a privilege that `-p` kept here.
        shell.guarded_start = crate::edit::raised();
        if let Err(error) = crate::drop_privilege() {
            self.error_about(path, &file_error(&error));
            self.status = CANNOT_EXECUTE.into();
            return Err(Unwind::Exit);
        }
        shell.set_option(Opt::Posix as usize, self.option(Opt::Posix));
        for (name, variable) in std::mem::take(&mut self.variables) {
            if variable.export {
                let readonly = false;
                shell.variables.insert(
                    name,
                    Variable {
                        readonly,
                        ..variable
                    },
                );
            }
        }
        shell.foreign = std::mem::take(&mut self.foreign);
        shell.set_startup_variables();
        shell.traps.enter(Session {
            own: self.bash,
            ..Session::default()
        });
        self.close_own();
        shell.scripts.push(script);
        // Like any command, the file took the place of the process.
        shell.finish_child(|shell| shell.run(&mut Input::script(), ""))
    }
}

/// What psh says of a command that does not exist, as dash does. People and
/// scripts search logs of sh for it.
const MISSING: &str = "not found";

/// The parts with the text of each brace expansion in its place. The other
/// expansions inside it stay.
fn without_braces(parts: Vec<Part>) -> Vec<Part> {
    let mut plain = Vec::new();
    for part in parts {
        let list = match part {
            Part::Brace(brace) => match *brace {
                Brace::List(list) => list,
                Brace::Numbers { source, .. } | Brace::Letters { source, .. } => {
                    plain.push(Part::Lit(source));
                    continue;
                }
            },
            part => {
                plain.push(part);
                continue;
            }
        };
        for (i, parts) in list.into_iter().enumerate() {
            plain.push(Part::Lit(if i == 0 { b"{" } else { b"," }.to_vec()));
            plain.extend(without_braces(parts));
        }
        plain.push(Part::Lit(b"}".to_vec()));
    }
    plain
}

/// Give a background command an empty standard input, because without job
/// control it must not take what the user types.
fn read_nothing() {
    if let Ok(null) = fs::File::open("/dev/null") {
        // It opens as 0 when the shell has no standard input.
        let null = null.into_raw_fd();
        let _ = sys::replace(null, 0);
        if null != 0 {
            sys::close(null);
        }
    }
}

/// Read the lines of `select` back as columns, down and then across.
impl Shell {
    fn numbered(&self, words: &[Bytes]) -> Bytes {
        let charset = self.charset();
        let mut digits = words.len().to_string().len();
        let width = |word: &Bytes| charset.units(word).count();
        let longest = words.iter().map(width).max().unwrap_or(0) + digits + 2;
        let columns = self.value(b"COLUMNS");
        let columns = columns.and_then(|c| std::str::from_utf8(&c).ok()?.parse().ok());
        let columns: usize = columns.filter(|&c| c > 0).unwrap_or(80);
        let across = (columns / (longest + 2)).max(1);
        let mut rows = words.len().div_ceil(across);
        // A list that fits in one row is still a column.
        if rows == 1 {
            rows = words.len();
        }
        let mut text = Vec::new();
        let widest = std::mem::replace(&mut digits, rows.to_string().len());
        for row in 0..rows {
            let mut place = 0;
            let mut end = 0;
            // The first column is only as wide as its own numbers.
            let mut digits = digits;
            for (i, word) in words.iter().enumerate().skip(row).step_by(rows) {
                while end > 0 && end < place {
                    // As far as the next column, in tabs where they fit.
                    let next = (end / 8 + 1) * 8;
                    if next <= place {
                        text.push(b'\t');
                        end = next;
                    } else {
                        text.push(b' ');
                        end += 1;
                    }
                }
                text.extend(format!("{:digits$}) ", i + 1).bytes());
                text.extend(word);
                end = place + digits + 2 + width(word);
                place += longest + 2;
                digits = widest;
            }
            text.push(b'\n');
        }
        text
    }
}

/// Write the standard input to the standard output.
fn copy_input() -> std::io::Result<()> {
    let mut block = vec![0; 1 << 16];
    loop {
        match sys::read(0, &mut block) {
            Ok(0) => return Ok(()),
            Ok(count) => write_all(1, &block[..count])?,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// Whether text is a program, or has a NUL before its first newline.
pub fn is_binary(text: &[u8]) -> bool {
    if text.starts_with(b"\x7fELF") {
        return true;
    }
    let first = text.iter().position(|&b| b == b'\n' || b == 0);
    first.is_some_and(|i| text[i] == 0)
}

/// The variable `_` that a program of bash gets, with its own path.
fn named_program(path: &Bytes) -> Variable {
    Variable {
        export: true,
        ..Variable::new(path.clone())
    }
}
