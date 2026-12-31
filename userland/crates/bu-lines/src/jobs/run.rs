//! Starting a program, and what it reads from and writes to buffers and files: Vim's reference
//! manual, job-start, in_io, and out_io.
use super::{
    channel::{Channel, Feed, State, Which},
    options::{Screen, Wanted},
    Job,
};
use crate::{
    builtin::{of_line, path_of},
    files::expanded,
    locks::Changes::{Files, Names},
    texts::about,
    value::Value,
    Editor, Result, Shape,
};
use bu_sys::signal;
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::OpenOptionsExt, process::CommandExt},
    },
    process::{Command, Stdio},
    rc::Rc,
};
use Value::{Number, Text};

const NO_NAME: &str = "E920: _io file requires _name to be set";
const NO_INPUT: &str = "E915: in_io buffer requires in_buf or in_name to be set";
const NO_BUFFER: &str = "E94: No matching buffer for %s";
const NO_NUMBER: &str = "E86: Buffer %s does not exist";
const NOT_LOADED: &str = "E918: Buffer must be loaded: %s";
const NO_FILE: &str = "E484: Can't open file %s";
const TOO_MANY: &str = "Too many jobs";
const NO_TERMINAL: &str = "Cannot open a terminal";
/// Local bound for the programs that run at once.
const MOST: usize = 1000;

/// The signal that a way to stop a program is, by its name or its number.
pub(crate) fn signal_of(way: &[u8]) -> Option<i32> {
    Some(match way {
        b"" | b"term" => signal::SIGTERM,
        b"hup" => signal::SIGHUP,
        b"quit" => signal::SIGQUIT,
        b"int" => signal::SIGINT,
        b"kill" => signal::SIGKILL,
        way => {
            let number = std::str::from_utf8(way).ok()?.parse().ok()?;
            Some(number).filter(|number| (0..=64).contains(number))?
        }
    })
}
/// The name of the signal that ended a program.
pub(super) fn name_of_signal(number: i32) -> Vec<u8> {
    match number {
        0 => Vec::new(),
        number => signal::Signal::from_number(number)
            .map(|signal| signal.name().trim_start_matches("SIG").to_ascii_lowercase())
            .unwrap_or_else(|| number.to_string())
            .into_bytes(),
    }
}

/// The name of a terminal.
fn name_of(terminal: &File) -> Vec<u8> {
    let name = bu_sys::identity::session::terminal_name(terminal.as_raw_fd());
    name.map_or(Vec::new(), |name| {
        [&b"/dev/"[..], AsRef::<OsStr>::as_ref(&name).as_bytes()].concat()
    })
}

/// The words of a command. Measured: blanks are between them, double quotes keep blanks in one,
/// and a backslash takes the next character as it is.
pub(crate) fn words_of(command: &[u8]) -> Vec<Vec<u8>> {
    let (mut words, mut word, mut quoted) = (Vec::new(), None::<Vec<u8>>, false);
    let mut rest = command.iter();
    while let Some(&b) = rest.next() {
        match b {
            b' ' | b'\t' if !quoted => words.extend(word.take()),
            b'"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            b'\\' => word
                .get_or_insert_default()
                .push(*rest.next().unwrap_or(&b)),
            b => word.get_or_insert_default().push(b),
        }
    }
    words.extend(word);
    words
}

fn again(file: &File) -> Result<OwnedFd> {
    file.try_clone().map(Into::into).map_err(|_| NO_TERMINAL)
}

/// The two ends of a pipe: the one of the program, and ours.
struct Ends {
    theirs: Option<OwnedFd>,
    reads: Option<OwnedFd>,
    writes: Option<OwnedFd>,
}
impl Ends {
    fn none(theirs: Option<OwnedFd>) -> Self {
        Self {
            theirs,
            reads: None,
            writes: None,
        }
    }
    fn terminal(ours: &File, theirs: &File, input: bool) -> Result<Self> {
        let theirs = Some(again(theirs)?);
        let (reads, writes) = match input {
            true => (None, Some(again(ours)?)),
            false => (Some(again(ours)?), None),
        };
        Ok(Self {
            theirs,
            reads,
            writes,
        })
    }
    fn pipe(input: bool) -> Result<Self> {
        let (reader, writer) = io::pipe().map_err(|_| "Cannot open a pipe")?;
        Ok(match input {
            true => Self {
                theirs: Some(reader.into()),
                reads: None,
                writes: Some(writer.into()),
            },
            false => Self {
                theirs: Some(writer.into()),
                reads: Some(reader.into()),
                writes: None,
            },
        })
    }
}

impl Editor {
    /// The command of job_start(): a text with words, or a list of them.
    pub(crate) fn command_of(&mut self, value: &Value) -> Result<Vec<Vec<u8>>> {
        const WRONG: &str = "E474: Invalid argument";
        let words = match value {
            Value::List(list) => {
                let words: Result<Vec<_>> = list.items.borrow().iter().map(Value::text).collect();
                words?
            }
            Text(text) => words_of(text),
            _ => return Err(WRONG),
        };
        match words.first() {
            Some(first) if !first.is_empty() => Ok(words),
            _ => Err(WRONG),
        }
    }
    /// The buffer that a program reads from or writes to.
    fn buffer_for(&mut self, wanted: &Wanted, which: Which) -> Result<usize> {
        let side = &wanted.sides[which as usize];
        if let Some(number) = side.buffer {
            let known = self.buffer_named(&Number(number))?;
            let known = known.filter(|_| number > 0);
            return known.ok_or_else(|| about(number.to_string(), NO_NUMBER));
        }
        let name = side.name.clone().unwrap_or_default();
        if which == Which::In {
            if name.is_empty() {
                return Err(NO_INPUT);
            }
            let known = self.buffer_named(&Text(name.clone()))?;
            return known.ok_or_else(|| about(name, NO_BUFFER));
        }
        let name = expanded(&name);
        if let Some(known) = self.number_of(&name) {
            return Ok(known);
        }
        self.may(Names)?;
        let number = self.new_text(&name);
        let message = side.message != Some(false);
        let what = if which == Which::Err {
            "error"
        } else {
            "output"
        };
        let text = format!("Reading from channel {what}...");
        self.there_do(number, |editor| -> Result<()> {
            editor.set_value(b"l:buftype", &Text(b"nofile".to_vec()))?;
            editor.set_value(b"l:bufhidden", &Text(b"hide".to_vec()))?;
            if message {
                editor.change(0, editor.buffer.len(), vec![text.into_bytes().into()])?;
            }
            editor.buffer.saved();
            Ok(())
        })
        .unwrap_or(Ok(()))?;
        Ok(number)
    }
    /// What a part of a program is connected with.
    fn ends_for(
        &mut self,
        wanted: &Wanted,
        which: Which,
        state: &mut State,
        out: &mut dyn Write,
    ) -> Result<Ends> {
        let side = &wanted.sides[which as usize];
        let input = which == Which::In;
        let io = side.io.unwrap_or("pipe");
        state.part(which).io = io;
        match io {
            "null" => Ok(Ends::none(None)),
            "file" => {
                let name = side
                    .name
                    .as_deref()
                    .filter(|name| !name.is_empty())
                    .ok_or(NO_NAME)?;
                let path = expanded(name);
                if !input {
                    self.may(Files)?;
                }
                let file = match input {
                    true => File::open(path_of(&path)),
                    false => File::options()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(path_of(&path)),
                };
                let file = file.map_err(|_| about(name, NO_FILE))?;
                state.part(which).used = true;
                Ok(Ends::none(Some(file.into())))
            }
            "buffer" => {
                let buffer = self.buffer_for(wanted, which)?;
                if !self.loaded().contains(&buffer) {
                    if input {
                        let name = self.name_of(buffer).unwrap_or_default().to_vec();
                        return Err(about(name, NOT_LOADED));
                    }
                    self.load_apart(buffer, out)?;
                }
                if !input {
                    self.may(crate::locks::Changes::Text)?;
                }
                let part = state.part(which);
                part.buffer = Some(buffer).filter(|_| !input);
                if input {
                    let ends = Ends::pipe(true)?;
                    let (top, bottom) = (wanted.top, wanted.bottom);
                    if top == Some(0) && bottom.is_none() {
                        let next = self.there_do(buffer, |editor| editor.buffer.len().max(1));
                        part.feed = Some(Feed {
                            buffer,
                            next: next.unwrap_or(1),
                        });
                    }
                    return Ok(ends);
                }
                part.fixed = side.modifiable == Some(false);
                let fixed = part.fixed;
                let locked = self.there_do(buffer, |editor| {
                    if fixed {
                        let _ = editor.set_value(b"l:modifiable", &Number(0));
                    }
                    !fixed && !editor.flag("modifiable")
                });
                if locked == Some(true) {
                    return Err("E21: Cannot make changes, 'modifiable' is off");
                }
                Ends::pipe(false)
            }
            _ => Ends::pipe(input),
        }
    }
    /// Start a program.
    /// Without a command there is only a terminal, for others to use.
    pub(crate) fn start_job(
        &mut self,
        command: Vec<Vec<u8>>,
        wanted: &Wanted,
        out: &mut dyn Write,
    ) -> Result<Rc<Job>> {
        self.unrestricted()?;
        if self
            .jobs
            .list
            .iter()
            .filter(|job| job.ended.get().is_none())
            .count()
            >= MOST
        {
            return Err(TOO_MANY);
        }
        self.jobs.last += 1;
        let channel = Channel::new(self.jobs.last);
        let mut guard = channel.state.borrow_mut();
        let state = &mut *guard;
        wanted.apply(state);
        let first = command.first().map_or(&b""[..], Vec::as_slice);
        let mut program = Command::new(OsStr::from_bytes(first));
        program.args(command.iter().skip(1).map(|word| OsStr::from_bytes(word)));
        self.equip(&mut program, wanted);
        let mut tty = Vec::new();
        let mut kept = None;
        if let Some(screen) = &wanted.screen {
            let (name, slave) = self.connect_terminal(&mut program, screen, wanted, state, out)?;
            (tty, kept) = (name, Some(slave));
        } else {
            let mut lines = None;
            let pair = match wanted.pty {
                true => Some(bu_sys::process::terminal_pair().map_err(|_| NO_TERMINAL)?),
                false => None,
            };
            let mut on = [false; 4];
            for which in [Which::In, Which::Out, Which::Err] {
                let same = which == Which::Err && wanted.sides[which as usize].io == Some("out");
                if same {
                    state.part(which).io = "out";
                    state.part(which).used = true;
                    state.part(which).buffer = None;
                    continue;
                }
                // Measured: a terminal takes the place of the pipes, but not of that for errors.
                let io = wanted.sides[which as usize].io;
                let pair = pair
                    .as_ref()
                    .filter(|_| which != Which::Err && matches!(io, None | Some("pipe")));
                let ends = match pair {
                    Some((ours, theirs)) => {
                        on[which as usize] = true;
                        Ends::terminal(ours, theirs, which == Which::In)?
                    }
                    None => self.ends_for(wanted, which, state, out)?,
                };
                let stdio = match ends.theirs {
                    Some(fd) => {
                        if which == Which::Out
                            && wanted.sides[Which::Err as usize].io == Some("out")
                        {
                            program.stderr(fd.try_clone().map_err(|_| "Cannot open a pipe")?);
                        }
                        Stdio::from(fd)
                    }
                    None => {
                        if which == Which::Out
                            && wanted.sides[Which::Err as usize].io == Some("out")
                        {
                            program.stderr(Stdio::null());
                        }
                        Stdio::null()
                    }
                };
                match which {
                    Which::In => program.stdin(stdio),
                    Which::Out => program.stdout(stdio),
                    _ => program.stderr(stdio),
                };
                if ends.reads.is_some() || ends.writes.is_some() {
                    state.connect(which, ends.reads, ends.writes);
                }
                if which == Which::In
                    && state.part(which).io == "buffer"
                    && state.part(which).feed.is_none()
                {
                    lines = Some(self.lines_for(wanted)?);
                }
            }
            match &pair {
                Some((_, theirs)) => {
                    tty = name_of(theirs);
                    let of_output = on[Which::Out as usize];
                    let of_input = on[Which::In as usize] && !of_output;
                    bu_sys::launch::new_session(&mut program, of_input);
                    if of_output {
                        bu_sys::launch::controlling_stdout(&mut program);
                    }
                }
                None => drop(program.process_group(0)),
            }
            if let Some(lines) = lines {
                state.part(Which::In).send(&lines);
                state.part(Which::In).end();
            }
        }
        bu_sys::launch::usual_signals(&mut program);
        self.tell_pending();
        let child = match command.is_empty() {
            true => None,
            false => Some(program.spawn()),
        };
        // Without a program somebody has to keep the terminal open.
        let kept = kept.filter(|_| child.is_none());
        let used = state
            .parts
            .iter()
            .any(|part| part.used && part.io != "file");
        let mut job = Job {
            pid: 0,
            command,
            child: RefCell::new(None),
            ended: Cell::new(None),
            failed: false,
            channel: RefCell::new(None),
            exit: RefCell::new(wanted.exit.clone().flatten()),
            stop: RefCell::new(wanted.stop.clone().unwrap_or_else(|| b"term".to_vec())),
            tty,
            told: Cell::new(false),
            slave: RefCell::new(kept),
        };
        match child {
            None => {}
            Some(Ok(child)) => {
                job.pid = child.id().into();
                job.child = RefCell::new(Some(child));
            }
            Some(Err(error)) => {
                // Measured: that the program is not there comes from the job, and is no error.
                let text = format!("executing job failed: {}\n", bu_diag::file_error(&error));
                state.close();
                state.part(Which::Err).used = true;
                state.part(Which::Err).screen = wanted.screen.as_ref().map(|screen| screen.file);
                state.part(Which::Err).take(text.as_bytes());
                job.ended.set(Some((122, 0)));
            }
        }
        drop(guard);
        drop(program);
        let job = Rc::new(job);
        if used {
            channel.state.borrow_mut().job = Rc::downgrade(&job);
            *job.channel.borrow_mut() = Some(channel.clone());
            self.jobs.channels.push(channel);
        }
        self.jobs.list.push(job.clone());
        self.log_job(format!("job {} started", job.pid).as_bytes());
        Ok(job)
    }
    /// Connect the parts of a program with a terminal, but for those that go elsewhere. Returns
    /// its name and the end of the program.
    fn connect_terminal(
        &mut self,
        program: &mut Command,
        screen: &Screen,
        wanted: &Wanted,
        state: &mut State,
        out: &mut dyn Write,
    ) -> Result<(Vec<u8>, File)> {
        let (master, slave) = bu_sys::process::terminal_pair().map_err(|_| NO_TERMINAL)?;
        let (mut reads, mut on) = (Some(again(&master)?), [false; 4]);
        for which in [Which::Out, Which::Err, Which::In] {
            let io = wanted.sides[which as usize].io;
            if io.is_none_or(|io| io == "pipe") {
                let theirs = again(&slave)?;
                on[which as usize] = true;
                match which {
                    Which::In => {
                        program.stdin(theirs);
                        state.connect(which, None, Some(again(&master)?));
                    }
                    // One of them reads for both.
                    Which::Out => {
                        program.stdout(theirs);
                        state.connect(which, reads.take(), None);
                    }
                    _ => {
                        program.stderr(theirs);
                        match reads.take() {
                            Some(reads) => state.connect(which, Some(reads), None),
                            None => state.part(which).used = true,
                        }
                    }
                }
                state.part(which).screen = Some(screen.file);
                continue;
            }
            if io == Some("out") {
                let part = state.part(which);
                (part.io, part.used) = ("out", true);
                // The output is on the terminal, or this follows it below.
                if on[Which::Out as usize] {
                    program.stderr(again(&slave)?);
                }
                continue;
            }
            let ends = self.ends_for(wanted, which, state, out)?;
            let both = which == Which::Out && wanted.sides[Which::Err as usize].io == Some("out");
            let stdio = || match &ends.theirs {
                Some(fd) => fd
                    .try_clone()
                    .map(Stdio::from)
                    .map_err(|_| "Cannot open a pipe"),
                None => Ok(Stdio::null()),
            };
            if both {
                program.stderr(stdio()?);
            }
            match which {
                Which::In => program.stdin(stdio()?),
                Which::Out => program.stdout(stdio()?),
                _ => program.stderr(stdio()?),
            };
            let connected = ends.reads.is_some() || ends.writes.is_some();
            if connected {
                state.connect(which, ends.reads, ends.writes);
            }
            let part = state.part(which);
            if which == Which::In && part.io == "buffer" && part.feed.is_none() {
                let mut lines = self.lines_for(wanted)?;
                if !screen.eof.is_empty() {
                    lines.extend([&screen.eof[..], b"\r"].concat());
                }
                state.part(which).send(&lines);
                state.part(which).end();
            }
        }
        state.resize(screen.rows, screen.cols);
        let of_output = on[Which::Out as usize];
        bu_sys::launch::new_session(program, !of_output && on[Which::In as usize]);
        if of_output {
            bu_sys::launch::controlling_stdout(program);
        }
        Ok((name_of(&slave), slave))
    }
    /// What each program finds in its environment. Measured with env(1).
    pub(super) fn equip(&mut self, program: &mut Command, wanted: &Wanted) {
        let (rows, cols) = (self.window_limit() + 1, self.screen_columns());
        let numbers = [("ROWS", rows), ("LINES", rows), ("COLUMNS", cols)];
        program.env("TERM", "dumb");
        for (name, number) in numbers {
            program.env(name, number.to_string());
        }
        let colors = self.value("t_Co").to_vec();
        program.env(
            "COLORS",
            OsStr::from_bytes(if colors.is_empty() { b"8" } else { &colors }),
        );
        if let Some(screen) = &wanted.screen {
            let known = self.value("term").to_vec();
            let known = if known.starts_with(b"xterm") {
                &known[..]
            } else {
                b"xterm"
            };
            program.env("TERM", OsStr::from_bytes(known));
            let numbers = [
                ("ROWS", screen.rows),
                ("LINES", screen.rows),
                ("COLUMNS", screen.cols),
            ];
            for (name, number) in numbers {
                program.env(name, number.to_string());
            }
            program.env("VIM_SERVERNAME", "");
            program.env("VIM_TERMINAL", crate::script::VERSION.to_string());
        }
        for (name, value) in &wanted.env {
            let fits = !name.is_empty()
                && !name.contains(&b'=')
                && !name.contains(&0)
                && !value.contains(&0);
            if fits {
                program.env(OsStr::from_bytes(name), OsStr::from_bytes(value));
            }
        }
        if let Some(folder) = &wanted.folder {
            program.current_dir(path_of(folder));
        }
    }
    /// The lines of a buffer that a program reads.
    fn lines_for(&mut self, wanted: &Wanted) -> Result<Vec<u8>> {
        let buffer = self.buffer_for(wanted, Which::In)?;
        let top = wanted.top.unwrap_or(1).max(1) as usize;
        let lines = self.there_do(buffer, |editor| {
            let last = editor.buffer.len();
            let bottom = wanted
                .bottom
                .map_or(last, |row| (row.max(0) as usize).min(last));
            let mut data = Vec::new();
            for row in top..=bottom {
                data.extend_from_slice(editor.buffer.line(row).unwrap_or_default());
                data.push(b'\n');
            }
            data
        });
        lines.ok_or(NO_INPUT)
    }
    /// Send the lines that came to the end of a buffer whose last line is still written.
    pub(super) fn feed_jobs(&mut self) {
        for channel in self.jobs.channels.clone() {
            let feed = channel.state.borrow().parts[Which::In as usize].feed;
            let Some(mut feed) = feed else { continue };
            let lines = self.there_do(feed.buffer, |editor| {
                let last = editor.buffer.len();
                let mut data = Vec::new();
                for row in feed.next..last {
                    data.extend_from_slice(editor.buffer.line(row).unwrap_or_default());
                    data.push(b'\n');
                }
                (data, last.max(1))
            });
            let mut state = channel.state.borrow_mut();
            let part = state.part(Which::In);
            match lines {
                Some((data, last)) => {
                    feed.next = last;
                    part.feed = Some(feed);
                    if !data.is_empty() {
                        part.send(&data);
                    }
                }
                None => part.end(),
            }
        }
    }
    /// Put lines that came below the last line of a buffer, or above the one that is typed.
    pub(super) fn lay(
        &mut self,
        channel: &Rc<Channel>,
        which: Which,
        buffer: usize,
        lines: Vec<Vec<u8>>,
        raw: bool,
        out: &mut dyn Write,
    ) {
        let (fixed, feed, fresh) = {
            let mut state = channel.state.borrow_mut();
            let feed = state
                .part(Which::In)
                .feed
                .is_some_and(|feed| feed.buffer == buffer);
            let part = state.part(which);
            (part.fixed, feed, std::mem::replace(&mut part.laid, true))
        };
        let lines: Vec<Vec<u8>> = match raw {
            // Text that comes as it is has its own line breaks.
            true => {
                let mut all: Vec<_> = lines
                    .concat()
                    .split(|&b| b == b'\n')
                    .map(<[u8]>::to_vec)
                    .collect();
                all.pop_if(|last| last.is_empty());
                all
            }
            false => lines,
        };
        let count = lines.len();
        let shown = self.windows_now(out).unwrap_or_default();
        let done = self.there_do(buffer, |editor| -> Result<usize> {
            let locked = !editor.flag("modifiable");
            if locked && !fixed {
                return Err("E21: Cannot make changes, 'modifiable' is off");
            }
            editor.set_value(b"l:modifiable", &Number(1))?;
            let last = editor.buffer.len();
            let empty = last <= 1 && editor.buffer.line(1).unwrap_or_default().is_empty();
            // Measured: the first line that comes takes the place of an empty text.
            let (at, gone) = match () {
                () if feed => (last.max(1) - 1, 0),
                () if empty && !fresh => (0, last),
                () => (last, 0),
            };
            let was = (editor.buffer.dot, editor.buffer.modified());
            let result = editor.change(at, gone, lines.into_iter().map(Into::into).collect());
            if !was.1 && !editor.value("buftype").is_empty() {
                editor.buffer.saved();
            }
            if locked {
                editor.set_value(b"l:modifiable", &Number(0))?;
            }
            // Whoever is at the end sees what comes.
            if was.0 >= last && editor.cursor == 0 && !feed {
                editor.stand_at(editor.buffer.len(), 0);
            }
            result.map(|()| last)
        });
        match done {
            Some(Ok(last)) => {
                // Whoever is at the end of it in another window sees what comes too.
                let ends = |shape: &&Shape| {
                    shape.file == buffer && shape.place.0 >= last && shape.place.1 == 0
                };
                let own = |shape: &&Shape| !shape.current || buffer != self.number;
                let all: Vec<_> = shown
                    .iter()
                    .filter(ends)
                    .filter(own)
                    .filter(|_| !feed)
                    .cloned()
                    .collect();
                for shape in all {
                    let _ = self.in_window_do(&shape, out, |editor, _| {
                        editor.stand_at(last + count, 0);
                        Ok(())
                    });
                }
            }
            Some(Err(error)) => {
                channel.state.borrow_mut().part(which).buffer = None;
                self.unlocked_do(|editor| {
                    editor.apart_from_all(|editor| {
                        let _ = editor.report(error, out);
                    })
                });
            }
            // The buffer is gone, and so is what comes for it.
            None => channel.state.borrow_mut().part(which).buffer = None,
        }
    }
    /// What job_info() has.
    pub(super) fn info_of_job(&self, job: &Rc<Job>) -> Value {
        let status = job.status();
        let words: Vec<_> = job.command.iter().map(|word| Text(of_line(word))).collect();
        let (exit, signal) = job.ended.get().unwrap_or((0, 0));
        let channel = Value::Channel(job.channel.borrow().clone());
        let callback = job.exit.borrow().clone();
        crate::editing::dictionary([
            ("status", Text(status.into())),
            ("channel", channel),
            ("cmd", words.into()),
            ("process", Number(job.pid)),
            ("tty_in", Text(job.tty.clone())),
            ("tty_out", Text(job.tty.clone())),
            ("exitval", Number(exit)),
            ("exit_cb", callback.unwrap_or(Text(Vec::new()))),
            ("stoponexit", Text(job.stop.borrow().clone())),
            ("termsig", Text(name_of_signal(signal))),
        ])
    }
}
