//! A session at a terminal: the prompt, the line that the user edits, and the history.
use crate::{
    complete::Words,
    library,
    lines::Line,
    rules::Ruler,
    session::{path, Shell},
    text::{from_js, shown, to_js, Bytes},
};
use bu_diag::file_error;
use bu_js::{JsStr, Value, Vm};
use bu_prompt::{
    editor::{Editor, Step},
    expansion::{self, Memory, Rules},
    file,
    history::{Entry, History},
    init::{self, Surroundings, Target},
    screen::Screen,
    settings::Switch,
    terminal::{after_signal, change_modes, read_key, ready, wait_key, window, Drawing, Key, Output, Raw},
};
use bu_sys::{
    handlers::caught,
    screen::DISABLED,
    signal::SIGINT,
    terminal::{cc, lflag},
    terminal_attributes,
};
use std::{collections::VecDeque, fs, io, os::fd::AsFd, path::Path, time::Duration};

/// The most commands that the history keeps.
const MOST: usize = 1000;
/// The init file of the system for the editor.
const INIT: &[u8] = b"/etc/inputrc";
const MORE: &[u8] = b"... ";

/// Why the editor stopped.
enum Typed {
    Line(Bytes),
    End,
    Signal,
}

impl Output for Shell {
    fn show(&self, text: &[u8]) {
        self.error_text(text);
    }
    fn terminal(&self) -> Option<Bytes> {
        self.variable(b"TERM")
    }
}

/// The lines of the user.
struct Typing {
    /// Whether the editor can have the terminal.
    edits: bool,
    /// Lines that came with the last one.
    ahead: VecDeque<Bytes>,
    /// What `!` remembers from one line to the next.
    memory: Memory,
}

/// Read commands from the user until the end.
pub fn run(shell: &Shell, vm: &mut Vm) {
    shell.load_history();
    let mut typing = Typing {
        edits: bu_sys::isatty_fd(0),
        ahead: VecDeque::new(),
        memory: Memory::default(),
    };
    shell.prepare_keys();
    loop {
        shell.forget_interrupt();
        shell.interrupted.set(false);
        if shell.last_signal().is_some() {
            return;
        }
        if let Err(error) = shell.run_traps(vm) {
            shell.conclude(vm, Err(error));
        }
        shell.tell_news();
        let line = match typing.command(shell, vm) {
            Ok(Some(line)) => line,
            // At the end of the input, and after an error, there is nothing more to read.
            Ok(None) | Err(_) if shell.leaving.get().is_some() => return,
            Ok(None) if shell.interrupted.get() => {
                shell.status.set(130);
                continue;
            }
            Ok(None) => {
                if shell.warns_of_jobs() {
                    continue;
                }
                return;
            }
            Err(error) => {
                shell.complain(&format!("standard input: {}", file_error(&error)));
                shell.status.set(1);
                return;
            }
        };
        if line.trim_ascii().is_empty() {
            continue;
        }
        shell.forget_warning();
        shell.record(&line);
        shell.run_typed(vm, &line);
        shell.remember(&line);
        if shell.leaving.get().is_some() {
            if !shell.warns_of_jobs() {
                return;
            }
            shell.leaving.set(None);
        }
    }
}

impl Shell {
    /// Run a line that somebody typed, and show its value.
    pub fn run_typed(&self, vm: &mut Vm, line: &[u8]) {
        let before = self.runs.borrow().clone();
        self.typed.set(true);
        self.dropped.set(None);
        let mut result = self.run_line(vm, "prompt", line);
        if let (Ok(value), Some(promise)) = (&mut result, self.dropped.take()) {
            // The user waits for what a line leaves alone, and sees what comes of it.
            let own = match value {
                Some(value) => vm.is_promise(*value) == Some(promise),
                None => false,
            };
            match self.finish_promise(vm, promise) {
                Ok(v) if own => *value = Some(v),
                Ok(_) => {}
                Err(error) => result = Err(error),
            }
        }
        self.typed.set(false);
        let mut value = self.conclude(vm, result);
        if self.leaving.get().is_none() && !self.interrupted.get() {
            // What a promise that settled asks for runs before the next line.
            let held = value.map(|v| vm.keep(v));
            let turned = self.turn(vm);
            held.into_iter().for_each(|v| vm.release(v));
            if let Err(error) = turned {
                self.conclude(vm, Err(error));
                value = None;
            }
        }
        if let Some(v) = value.filter(|v| v.is_object()) {
            let done = library::finished(self, vm, v);
            value = self.conclude(vm, done.map(Some));
        }
        if self.interrupted.get() {
            self.interrupt_all(&before);
            self.forget_interrupt();
            // The line that the key left is over.
            if self.is_in_front() {
                self.error_text(b"\n");
            }
        }
        if let Some(v) = value.filter(|v| !v.is_undefined()) {
            let mut text = from_js(&JsStr::from(&*vm.show(v)));
            text.push(b'\n');
            self.write(&text);
        }
        self.flush();
    }

    // The history.

    fn load_history(&self) {
        self.history.borrow_mut().set_limit(Some(MOST));
        let Some(home) = self.own_home() else {
            return;
        };
        let name = path(&home).join(".bsh_history");
        if !keeps_history(&name) {
            return;
        }
        let text = fs::read(&name).unwrap_or_default();
        let mut past = self.history.borrow_mut();
        for line in file::lines(&text).into_iter().filter(|l| !l.is_empty()) {
            past.push(Entry::new(&from_file(line), None));
        }
        *self.history_file.borrow_mut() = Some(name);
    }
    /// Add a line to the file before it runs, so that no end of the session loses it.
    fn record(&self, line: &[u8]) {
        let name = self.history_file.borrow().clone();
        let Some(name) = name.filter(|name| keeps_history(name)) else {
            return;
        };
        let written = file::append(&name, &for_file(line)).and_then(|()| {
            match self.history.borrow().len() + 1 >= MOST {
                true => file::shorten(&name, MOST).map(drop),
                false => Ok(()),
            }
        });
        if let Err(error) = written {
            self.complain(&format!("{}: {}", name.display(), file_error(&error)));
            // Once is enough.
            *self.history_file.borrow_mut() = None;
        }
    }
    /// Let the lines after this one see it.
    fn remember(&self, line: &[u8]) {
        if !self.cleared.take() {
            self.history.borrow_mut().push(Entry::new(line, None));
        }
    }
    pub fn clear_history(&self) -> Result<(), String> {
        self.history.borrow_mut().clear();
        self.cleared.set(true);
        let name = self.history_file.borrow().clone();
        let Some(name) = name.filter(|name| name.is_file()) else {
            return Ok(());
        };
        file::replace(&name, b"")
            .map_err(|error| format!("{}: {}", name.display(), file_error(&error)))
    }

    /// The prompt, which a function of that name can make.
    fn prompt(&self, vm: &mut Vm) -> Bytes {
        if let Some(own) = vm.variable("prompt") {
            let made = if vm.is_callable(own) {
                vm.call(own, Value::Undefined, &[])
            } else {
                Ok(own)
            };
            match made {
                Ok(Value::Undefined) => {}
                Ok(v) => {
                    if let Ok(text) = vm.to_str(v) {
                        return from_js(&text);
                    }
                }
                Err(Value::Empty) => {}
                Err(error) => self.report(vm, error),
            }
        }
        // The last name of the directory is enough for a line, and `pwd` has the others.
        let own = self.directory.borrow();
        let name = own
            .rsplit(|b| *b == b'/')
            .next()
            .filter(|name| !name.is_empty());
        format!("bsh {}> ", shown(name.unwrap_or(b"/"))).into()
    }
}

/// Whether the history can be under that name: in a regular file, or in one that is not there yet.
/// A pipe or a device keeps none, and to open a pipe can wait forever.
fn keeps_history(name: &Path) -> bool {
    fs::metadata(name).map_or(true, |about| about.is_file())
}

/// A command as one line of the history file: a line break in it is `\n`, a carriage return
/// `\r`, and a backslash `\\`.
fn for_file(command: &[u8]) -> Bytes {
    let mut line = Bytes::with_capacity(command.len() + 1);
    for byte in command {
        match byte {
            b'\\' => line.extend(b"\\\\"),
            b'\n' => line.extend(b"\\n"),
            b'\r' => line.extend(b"\\r"),
            _ => line.push(*byte),
        }
    }
    line.push(b'\n');
    line
}

/// The command in a line of the history file. A backslash before anything else is itself.
fn from_file(line: &[u8]) -> Bytes {
    let mut command = Bytes::with_capacity(line.len());
    let mut rest = line;
    while let [byte, after @ ..] = rest {
        let (byte, after) = match rest {
            [b'\\', b'\\', after @ ..] => (b'\\', after),
            [b'\\', b'n', after @ ..] => (b'\n', after),
            [b'\\', b'r', after @ ..] => (b'\r', after),
            _ => (*byte, after),
        };
        command.push(byte);
        rest = after;
    }
    command
}

/// What came while the editor waited.
enum Waited {
    Key(u8),
    Again,
    End,
    Signal,
}

impl Shell {
    /// Read the init file of the editor, before the first key or binding.
    pub fn prepare_keys(&self) {
        if self.has_keys.replace(true) {
            return;
        }
        {
            let mut editor = self.editor.borrow_mut();
            editor.prepare();
            editor.follow_locale(false);
            editor.set_vi(false);
            editor.target = Target {
                mode: editor.mode,
                start: b"",
            };
        }
        self.read_init();
    }
    fn read_init(&self) {
        let named = self.variable(b"INPUTRC").filter(|name| !name.is_empty());
        let own = [&self.home(b"").unwrap_or_default()[..], b"/.inputrc"].concat();
        let own = named.or_else(|| path(&own).exists().then_some(own));
        // Without a file, the editor has its own bindings.
        let _ = self.read_keys(&own.unwrap_or_else(|| INIT.to_vec()));
    }
    /// Read a file of bindings.
    pub fn read_keys(&self, name: &[u8]) -> io::Result<()> {
        let home = self.home(b"").unwrap_or_default();
        let read = |name: &[u8]| {
            let name = match name.strip_prefix(b"~/") {
                Some(rest) => [&home[..], b"/", rest].concat(),
                None => name.to_vec(),
            };
            fs::read(path(&name))
        };
        let text = read(name)?;
        let terminal = self.variable(b"TERM").unwrap_or_default();
        let around = Surroundings {
            application: "bsh",
            terminal: &terminal,
            read: &|name| read(name).ok(),
        };
        let messages = {
            let list = &mut *self.history.borrow_mut();
            init::read(&mut self.editor.borrow_mut(), list, name, &text, &around)
        };
        self.error_text(&messages);
        Ok(())
    }
}

impl Typing {
    /// Read a command, with the lines that it goes on in. Nothing comes at the end, and after
    /// Ctrl-C.
    fn command(&mut self, shell: &Shell, vm: &mut Vm) -> io::Result<Option<Bytes>> {
        let mut whole = Bytes::new();
        loop {
            // As in the shells of sh, no `!` counts in a paste of several lines.
            let pasted = !self.ahead.is_empty();
            let line = match self.ahead.pop_front() {
                Some(line) => line,
                None => {
                    let prompt = match whole.is_empty() {
                        true => shell.prompt(vm),
                        false => MORE.to_vec(),
                    };
                    match self.read(shell, vm, prompt)? {
                        Typed::Line(line) => line,
                        Typed::Signal => {
                            self.ahead.clear();
                            shell.interrupted.set(true);
                            return Ok(None);
                        }
                        // What there is runs, and says what is missing.
                        Typed::End if !whole.is_empty() => return Ok(Some(whole)),
                        Typed::End => return Ok(None),
                    }
                }
            };
            shell.typed.set(true);
            // A command ends with its line, also if JavaScript could read the lines as its own.
            let several = line.contains(&b'\n')
                && whole.is_empty()
                && (vm.check_line(to_js(&line)).is_err() || shell.is_command(vm, &line));
            shell.typed.set(false);
            if several {
                // Several commands were pasted.
                let lines = line.split(|b| *b == b'\n').map(<[u8]>::to_vec);
                let lines: Vec<_> = lines.collect();
                for line in lines.into_iter().rev() {
                    self.ahead.push_front(line);
                }
                continue;
            }
            if !whole.is_empty() {
                whole.push(b'\n');
                whole.extend(line);
            } else if pasted {
                whole = line;
            } else if let Some(line) = self.recall(shell, vm, line) {
                whole = line;
            }
            shell.typed.set(true);
            let kind = shell.read_line(vm, &whole);
            shell.typed.set(false);
            if !matches!(kind, Line::Unfinished | Line::Open) {
                if kind == Line::Script && !self.ahead.is_empty() {
                    if vm.check_line(to_js(&whole)).is_err() {
                        // The next lines could belong to this one, and not be commands.
                        self.ahead.clear();
                        shell.complain("the rest of the paste does not run, after this error:");
                    }
                }
                return Ok(Some(whole));
            }
        }
    }

    /// A line with what `!` brings back from the history. Nothing comes if it is not to run.
    fn recall(&mut self, shell: &Shell, vm: &mut Vm, line: Bytes) -> Option<Bytes> {
        shell.typed.set(true);
        let recalls = !line.contains(&b'\n') && shell.recalls(vm, &line);
        shell.typed.set(false);
        if !recalls {
            return Some(line);
        }
        let found = {
            let past = shell.history.borrow();
            let place = past.len();
            expansion::expand(&line, &past, place, &mut self.memory, Rules::default())
        };
        let found = match found {
            Ok(found) => found,
            Err(message) => {
                shell.complain(&shown(&message));
                return None;
            }
        };
        if found.changed {
            shell.error_text(&[&found.text[..], b"\n"].concat());
        }
        if found.only_shown {
            shell.record(&found.text);
            shell.remember(&found.text);
            return None;
        }
        Some(found.text)
    }

    fn read(&mut self, shell: &Shell, vm: &mut Vm, prompt: Bytes) -> io::Result<Typed> {
        shell.flush();
        if !self.edits {
            shell.error_text(&prompt);
            return Ok(match shell.read_plain_line()? {
                Some(line) => Typed::Line(line),
                None if shell.is_interrupted() => Typed::Signal,
                None => {
                    shell.error_text(b"\n");
                    Typed::End
                }
            });
        }
        let mut list = shell.history.take();
        let mut editor = shell.editor.take();
        list.forget();
        let result = edit(shell, vm, &mut editor, &mut list, prompt);
        lend(shell, &mut editor, &mut list);
        result
    }
}

/// Edit one line at the terminal.
fn edit(
    shell: &Shell,
    vm: &mut Vm,
    editor: &mut Editor,
    list: &mut History,
    prompt: Bytes,
) -> io::Result<Typed> {
    let normal = terminal_attributes(io::stdin().as_fd())?;
    let special = |index: usize| Some(normal.c_cc[index]).filter(|&b| b != DISABLED);
    let specials = [cc::VERASE, cc::VKILL, cc::VLNEXT, cc::VWERASE].map(special);
    editor.bind_specials(specials);
    editor.size = window();
    editor.prompt = prompt;
    editor.start(b"", list);
    let terminal = shell.variable(b"TERM").unwrap_or_default();
    let plain = matches!(&terminal[..], b"" | b"dumb");
    let mut raw = Raw::new(normal, false, false)?;
    let mut drawing = Drawing {
        paste: !plain && editor.settings.is(Switch::EnableBracketedPaste),
        editor,
        screen: Screen::default(),
        out: Vec::new(),
        below: false,
        plain,
        hidden: normal.c_lflag & lflag::ECHO == 0,
    };
    drawing.mark_pastes(true);
    drawing.start();
    let result = loop {
        let point = drawing.editor.point;
        let mut words = Words {
            shell,
            vm,
            script: false,
        };
        match drawing.editor.step(list, &mut words) {
            Step::More | Step::Edit { .. } => {}
            Step::Match { key, how } => {
                let line = drawing.editor.line.clone();
                let point = drawing.editor.point;
                // A function can write after the line.
                drawing.draw();
                drawing.write(shell);
                shell.below.set(true);
                lend(shell, drawing.editor, list);
                // The terminal stays with the editor, so that keys that come in the meantime do
                // not show.
                let modes = Some((normal, raw.modes));
                let edited = std::mem::replace(&mut shell.terminal.borrow_mut().edited, modes);
                let found = Ruler::new(shell, vm).completed(&line, point, key, how);
                shell.flush();
                shell.terminal.borrow_mut().edited = edited;
                lend(shell, drawing.editor, list);
                raw.set()?;
                if !shell.below.replace(false) {
                    drawing.start();
                }
                match found {
                    Ok(found) => drawing.editor.give(found),
                    Err(_) => {
                        shell.broken.take();
                        drawing.finish();
                        break Typed::Signal;
                    }
                }
                continue;
            }
            Step::Run(command) => {
                drawing.erase();
                drawing.mark_pastes(false);
                drawing.write(shell);
                drop(raw);
                run_bound(shell, vm, drawing.editor, list, &command);
                raw = Raw::new(normal, false, false)?;
                if shell.leaving.get().is_some() {
                    break Typed::Signal;
                }
                drawing.mark_pastes(true);
                drawing.start();
                continue;
            }
            Step::Accept => {
                if drawing.plain {
                    // Without control sequences the line stays as it is.
                    drawing.editor.point = point;
                }
                let line = drawing.editor.line.clone();
                drawing.editor.region = Default::default();
                drawing.finish();
                break Typed::Line(line);
            }
            Step::End => {
                drawing.finish();
                break Typed::End;
            }
            Step::Show(text) => {
                drawing.finish();
                drawing.out.extend(text);
                drawing.start();
                continue;
            }
            Step::Print(text) => {
                drawing.finish();
                drawing.below = true;
                drawing.out.extend(text);
                continue;
            }
            Step::Clear(all) => {
                drawing.out.extend(b"\x1b[H\x1b[2J");
                if all {
                    drawing.out.extend(b"\x1b[3J");
                }
                drawing.start();
                continue;
            }
            Step::Redraw => {
                drawing.erase();
                continue;
            }
            Step::Init => {
                lend(shell, drawing.editor, list);
                shell.read_init();
                lend(shell, drawing.editor, list);
                continue;
            }
        }
        // Text that arrives at once is drawn at once, and a paste shows when all of it is
        // there.
        if !drawing.editor.is_pasting() && !ready(Duration::ZERO)? {
            drawing.draw();
            drawing.write(shell);
        }
        match wait_for_key(shell, vm, list, &mut drawing, &mut raw)? {
            Waited::Key(byte) => drawing.editor.push(byte),
            Waited::Again => {}
            Waited::End => break Typed::End,
            Waited::Signal => {
                if shell.leaving.get().is_none() && shell.last_signal().is_none() {
                    drawing.out.extend(b"^C\r\n");
                }
                break Typed::Signal;
            }
        }
    };
    drawing.mark_pastes(false);
    drawing.write(shell);
    drop(raw);
    Ok(result)
}

/// Give the editor and the history back to the shell, for what runs while somebody types, or take
/// them again.
fn lend(shell: &Shell, editor: &mut Editor, list: &mut History) {
    std::mem::swap(editor, &mut *shell.editor.borrow_mut());
    std::mem::swap(list, &mut *shell.history.borrow_mut());
}

/// Run the command that `bind -x` gave to some keys. It can change the line by its variables.
fn run_bound(shell: &Shell, vm: &mut Vm, editor: &mut Editor, list: &mut History, command: &[u8]) {
    for (name, value) in editor.variables_of_line() {
        let mut variables = shell.variables.borrow_mut();
        variables.set(name.as_bytes(), Some(&value));
    }
    let status = shell.status.get();
    lend(shell, editor, list);
    shell.run_typed(vm, command);
    lend(shell, editor, list);
    shell.status.set(status);
    shell.interrupted.set(false);
    editor.take_back(|name| shell.variable(name.as_bytes()));
    for name in ["LINE", "POINT", "MARK", "ARGUMENT"] {
        let name = format!("READLINE_{name}");
        shell.variables.borrow_mut().set(name.as_bytes(), None);
    }
}

/// Let what is due run while the user types, and show the line again after it.
fn interrupt(
    shell: &Shell,
    vm: &mut Vm,
    list: &mut History,
    drawing: &mut Drawing,
    raw: &mut Raw,
) -> io::Result<Waited> {
    drawing.erase();
    drawing.write(shell);
    // A program that starts here finds the terminal as one that a line starts does, and what the
    // shell takes for the usual modes are not those of the editor.
    let terminal = io::stdin();
    change_modes(terminal.as_fd(), &raw.normal)?;
    lend(shell, drawing.editor, list);
    // Errors are shown, and `exit` ends the session.
    let turned = shell.turn(vm);
    lend(shell, drawing.editor, list);
    if turned.is_err() && shell.broken.take().is_some() {
        // The line that the key left is over.
        shell.error_text(b"\n");
    }
    shell.flush();
    raw.normal = terminal_attributes(terminal.as_fd())?;
    raw.set()?;
    if shell.leaving.get().is_some() {
        return Ok(Waited::Signal);
    }
    drawing.start();
    Ok(Waited::Again)
}

fn wait_for_key(
    shell: &Shell,
    vm: &mut Vm,
    list: &mut History,
    drawing: &mut Drawing,
    raw: &mut Raw,
) -> io::Result<Waited> {
    let came = shell.arrivals();
    // What was typed after the key waits, and what was pasted with it is gone. Another Ctrl-C ends
    // what was typed after the first.
    let after_key = |drawing: &mut Drawing| {
        let mut seen = caught(SIGINT);
        let again = || {
            let now = caught(SIGINT);
            std::mem::replace(&mut seen, now) != now
        };
        let rest = after_signal(&raw.modes, drawing.editor.is_pasting(), again)?;
        drawing.editor.drop_paste();
        drawing.editor.queue_all(&rest);
        Ok(Waited::Signal)
    };
    if shell.is_interrupted() {
        return after_key(drawing);
    }
    let pastes = drawing.editor.is_pasting();
    if !pastes && window() != drawing.editor.size {
        drawing.editor.size = window();
        drawing.erase();
        return Ok(Waited::Again);
    }
    if shell.pending_trap().is_some() && !pastes {
        return interrupt(shell, vm, list, drawing, raw);
    }
    let rest = drawing.editor.waits();
    let rest = rest.map(|time| Duration::from_millis(u64::try_from(time).unwrap_or(0)));
    let busy = shell.is_busy() && !pastes;
    if busy {
        let limit = [rest, shell.next_timer()].into_iter().flatten().min();
        if !shell.serve(limit, Some(io::stdin().as_fd()))? {
            if rest.is_some() && limit == rest {
                drawing.editor.expire();
            }
            let runs = shell.runs.borrow().clone();
            let done = runs
                .iter()
                .any(|run| run.is_done() && run.promise.borrow().is_some());
            if done || shell.next_timer().is_some_and(|time| time.is_zero()) {
                return interrupt(shell, vm, list, drawing, raw);
            }
            return Ok(Waited::Again);
        }
    } else if let Some(time) = rest {
        if !ready(time)? {
            if !shell.is_interrupted() && window() == drawing.editor.size {
                drawing.editor.expire();
            }
            return Ok(Waited::Again);
        }
    }
    let key = match wait_key(shell.awaited(), || shell.arrivals() != came) {
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Err(error),
        // The read says what is wrong.
        _ => read_key(&raw.modes, &mut || shell.is_interrupted()),
    };
    match key {
        Ok(Key::End) => Ok(Waited::End),
        // The next look at the signals finds it.
        Ok(Key::Signal) => Ok(Waited::Again),
        // A line that is typed ahead can be for a command, so the terminal still makes a newline
        // of a carriage return. Both are Enter.
        Ok(Key::Byte(b'\n')) if !pastes => Ok(Waited::Key(b'\r')),
        Ok(Key::Byte(byte)) => Ok(Waited::Key(byte)),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(Waited::Again),
        Err(error) => Err(error),
    }
}
