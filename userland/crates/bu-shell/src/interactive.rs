//! Reading of a line at the terminal with the editor of bash, which bash(1)
//! describes under READLINE, and the built-in `bind`.
use crate::{
    ast::Bytes,
    complete::Words,
    input::Input,
    pattern::Charset,
    prompt::plain,
    shell::{Flow, Opt, Shell, Unwind},
    toggles::Toggle,
};
use bu_prompt::{
    commands::{self, Binds},
    editor::{Editor, Step},
    history::History,
    init::{self, Surroundings, Target},
    screen::Screen,
    settings::Switch,
    terminal::{after_signal, read_key, ready, told_window, window, Drawing, Key, Output, Raw},
};
use bu_sys::{
    screen::DISABLED,
    signal::SIGINT,
    terminal::{cc, lflag},
    terminal_attributes, Termios,
};
use std::{
    collections::VecDeque,
    ffi::OsStr,
    fs, io,
    os::{fd::AsFd, unix::ffi::OsStrExt},
    time::{Duration, Instant},
};

/// The init file of the system.
const INIT: &[u8] = b"/etc/inputrc";

const PROMPT_COMMAND: &str = "PROMPT_COMMAND";

/// What bash needs for its command lines.
#[derive(Default)]
pub struct Typing {
    pub editor: Editor,
    /// Whether the init file has been read.
    ready: bool,
    /// Text that the next line starts with.
    pub draft: Option<Bytes>,
    /// Lines that came with the last one.
    pub ahead: VecDeque<Bytes>,
    /// Whether the user has not seen these lines, which come from an editor of files.
    unseen: bool,
    /// Whether the user edits a line now.
    busy: bool,
    /// Whether the line goes on with a command that has other lines above.
    pub goes_on: bool,
    /// The rows and columns that `LINES` and `COLUMNS` have.
    size: (usize, usize),
}

/// What the caller asks the user for.
pub struct Asked {
    pub prompt: Bytes,
    pub start: Bytes,
    /// Whether this is a line of commands.
    pub command: bool,
    /// Whether nothing of the line shows.
    pub hidden: bool,
    pub deadline: Option<Instant>,
    /// How many characters are enough.
    pub most: Option<usize>,
    /// The key that ends the line, if there is one.
    pub delimiter: Option<u8>,
}

/// Why the editor stopped.
pub enum Typed {
    Line(Bytes),
    End,
    Time,
    /// The user interrupted it, or a trap ended the line.
    Signal,
}

impl Output for Shell {
    fn show(&self, text: &[u8]) {
        self.error_text(text);
    }
    fn terminal(&self) -> Option<Bytes> {
        self.value(b"TERM")
    }
}

impl Shell {
    /// Whether bash edits its command lines.
    pub fn edits_keys(&self) -> bool {
        self.bash && self.keeps_keys() && bu_sys::isatty_fd(0)
    }

    /// Whether one of the two modes of the editor is on.
    pub fn keeps_keys(&self) -> bool {
        self.option(Opt::Vi) || self.option(Opt::Emacs)
    }

    /// Read the init file, before the first key or binding.
    pub fn prepare_keys(&mut self) {
        if std::mem::replace(&mut self.typing.ready, true) {
            return;
        }
        self.typing.editor.prepare();
        let bytewise = self.charset() == Charset::Bytes;
        self.typing.editor.follow_locale(bytewise);
        let vi = self.bash && self.option(Opt::Vi);
        self.typing.editor.set_vi(vi);
        self.typing.editor.target = Target {
            mode: self.typing.editor.mode,
            start: b"",
        };
        self.read_init();
        if self.keeps_keys() {
            self.follow_mode();
        }
    }

    fn read_init(&mut self) {
        let named = self.value(b"INPUTRC").filter(|name| !name.is_empty());
        let own = named.or_else(|| {
            let home = self.home()?;
            let own = [&home[..], b"/.inputrc"].concat();
            fs::metadata(OsStr::from_bytes(&own)).is_ok().then_some(own)
        });
        // Without a file, the editor has its own bindings.
        let _ = self.read_bindings(&own.unwrap_or_else(|| INIT.to_vec()));
    }

    fn read_bindings(&mut self, name: &[u8]) -> io::Result<()> {
        let home = self.home().unwrap_or_default();
        let path = |name: &[u8]| match name.strip_prefix(b"~/") {
            Some(rest) => [&home[..], b"/", rest].concat(),
            None => name.to_vec(),
        };
        let read = |name: &[u8]| fs::read(OsStr::from_bytes(&path(name))).ok();
        let text = fs::read(OsStr::from_bytes(&path(name)))?;
        let terminal = self.value(b"TERM").unwrap_or_default();
        let around = Surroundings {
            application: if self.bash { "Bash" } else { "psh" },
            terminal: &terminal,
            read: &read,
        };
        let list = &mut self.past.list;
        let messages = init::read(&mut self.typing.editor, list, name, &text, &around);
        self.error_text(&messages);
        Ok(())
    }

    /// Let the options name the mode that the editor has.
    fn follow_mode(&mut self) {
        let vi = self.typing.editor.is_vi();
        self.set_option(Opt::Vi as usize, vi);
        self.set_option(Opt::Emacs as usize, !vi);
        if !self.bash {
            // psh has an editor of its own for vi mode.
            self.typing.editor.set_vi(false);
        }
    }

    /// Follow `set -o vi` or `set -o emacs`.
    pub fn choose_mode(&mut self, vi: bool, on: bool) {
        if !on {
            return;
        }
        self.set_option(Opt::Vi as usize, vi);
        self.set_option(Opt::Emacs as usize, !vi);
        self.typing.editor.set_vi(vi && self.bash);
        self.typing.editor.target = Target {
            mode: self.typing.editor.mode,
            start: b"",
        };
    }

    /// Give `LINES` and `COLUMNS` the size of the screen. Without `always`,
    /// only a new size counts.
    pub fn follow_size(&mut self, always: bool) {
        if !self.bash {
            return;
        }
        let size = window();
        let told = told_window();
        if always && (told.ws_row == 0 || told.ws_col == 0) {
            return;
        }
        if !always && size == self.typing.size {
            return;
        }
        self.typing.size = size;
        for (name, count) in [(&b"LINES"[..], size.0), (b"COLUMNS", size.1)] {
            // One that cannot change keeps its value.
            if self.variables.get(name).is_none_or(|v| !v.readonly) {
                let status = self.status;
                let _ = self.assign(name, count.to_string().into());
                self.status = status;
            }
        }
    }

    /// Read a line of commands. The history expansion of a line can leave
    /// nothing of it.
    pub fn read_command(&mut self, first: bool, starts: bool) -> io::Result<Option<Bytes>> {
        loop {
            let line = match self.typing.ahead.pop_front() {
                Some(line) => line,
                None => {
                    self.typing.unseen = false;
                    let Some(text) = self.read_typed(first)? else {
                        return Ok(None);
                    };
                    let mut lines = text.split_inclusive(|&b| b == b'\n').map(<[u8]>::to_vec);
                    let line = lines.next().unwrap_or_default();
                    self.typing.ahead.extend(lines);
                    line
                }
            };
            if self.typing.unseen {
                self.error_text(&line);
            }
            match self.expand_events(starts, line) {
                Ok(line) => {
                    self.record_line(starts, &line);
                    return Ok(Some(line));
                }
                Err(text) if self.toggles.is(Toggle::HistReedit) && self.edits_keys() => {
                    self.typing.draft.get_or_insert(text);
                }
                Err(_) => {}
            }
        }
    }

    fn read_typed(&mut self, first: bool) -> io::Result<Option<Bytes>> {
        if !self.interactive {
            return self.read_plain(first);
        }
        if first {
            self.run_prompt_commands();
            if self.unwind.is_some() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            // The editor tells of a stopped job that `kill` ended below, once.
            let waits = self.jobs.list.iter().any(|job| job.again.is_some());
            if !waits || !self.edits_keys() {
                self.notify();
            }
            self.check_mail();
        }
        if !self.edits_keys() {
            let mut line = self.read_plain(first)?;
            if self.bash && self.keeps_keys() && !bu_sys::isatty_fd(0) {
                if let Some(line) = &mut line {
                    // The end of the input ends its last line too.
                    if !line.ends_with(b"\n") {
                        line.push(b'\n');
                    }
                    self.error_text(line);
                }
            }
            return Ok(line);
        }
        let limit = self
            .value(b"TMOUT")
            .and_then(|limit| bu_jobs::input::seconds(&limit));
        let limit = limit.filter(|limit| first && !limit.is_zero());
        let prompt = self.prompt(first);
        if first {
            // A command in the prompt can outlive a job.
            self.notify();
        }
        self.type_command(first, prompt, limit)
    }

    /// Edit a line of commands, for so long.
    pub fn type_command(
        &mut self,
        first: bool,
        prompt: Bytes,
        limit: Option<Duration>,
    ) -> io::Result<Option<Bytes>> {
        self.typing.goes_on = !first;
        let asked = Asked {
            prompt,
            start: self.typing.draft.take().unwrap_or_default(),
            command: true,
            hidden: false,
            deadline: limit.and_then(|limit| Instant::now().checked_add(limit)),
            most: None,
            delimiter: Some(b'\n'),
        };
        match self.type_line(&asked)? {
            Typed::Line(line) => self.entered([&line[..], b"\n"].concat()).map(Some),
            Typed::End => Ok(None),
            Typed::Time => {
                self.error_text(b"\x07timed out waiting for input: auto-logout\n");
                self.log_out(None);
                self.unwind = Some(Unwind::Exit);
                Err(io::ErrorKind::Interrupted.into())
            }
            Typed::Signal => {
                if self.unwind.is_none() {
                    self.unwind = Some(Unwind::Interrupt);
                }
                Err(io::ErrorKind::Interrupted.into())
            }
        }
    }

    /// Set the options and the variables of a shell at a prompt, which its
    /// startup files can change.
    pub fn start_history(&mut self, edits: bool, off: &[usize]) {
        if edits && !self.option(Opt::Vi) && !off.contains(&(Opt::Emacs as usize)) {
            self.set_option(Opt::Emacs as usize, true);
        }
        if !self.bash {
            return;
        }
        for option in [Opt::HistExpand, Opt::History] {
            if !off.contains(&(option as usize)) {
                self.set_option(option as usize, true);
            }
        }
    }

    /// Give `HISTFILE` its own value if it has none.
    pub fn name_history(&mut self) {
        if self.value(b"HISTFILE").is_none() {
            let home = self.home().unwrap_or_default();
            let name: &[u8] = match self.option(Opt::Posix) {
                true => b"/.sh_history",
                false => b"/.bash_history",
            };
            self.set_default("HISTFILE", &[&home[..], name].concat());
        }
    }

    /// Show `PS0` before the commands of a line run.
    pub fn show_start_prompt(&mut self) {
        let Some(prompt) = self.value(b"PS0").filter(|prompt| !prompt.is_empty()) else {
            return;
        };
        let text = self.expand_shown_prompt(prompt).unwrap_or_default();
        self.error_text(&plain(&text));
    }

    /// Run the commands of `PROMPT_COMMAND`. Each has the status of the last
    /// command that the user typed.
    fn run_prompt_commands(&mut self) {
        let commands = self.element_values(PROMPT_COMMAND.as_bytes());
        let status = self.status;
        let statuses = self.statuses.clone();
        let levels = self.levels;
        for command in commands.into_iter().filter(|command| !command.is_empty()) {
            let line = self.line;
            self.prompts = true;
            self.levels = levels + 1;
            let result = self.run(&mut Input::text(command, line.max(1)), PROMPT_COMMAND);
            self.levels = levels;
            self.prompts = false;
            self.line = line;
            if let Err(unwind @ Unwind::Exit) = result {
                self.unwind = Some(unwind);
                return;
            }
            self.status = status;
            self.statuses.clone_from(&statuses);
        }
    }

    /// Edit one line at the terminal.
    pub fn type_line(&mut self, asked: &Asked) -> io::Result<Typed> {
        self.prepare_keys();
        self.follow_size(false);
        self.traps.watch_window();
        // A command that runs while the user edits a line can ask for another
        // one, which must not take its place.
        let outer = std::mem::replace(&mut self.typing.busy, true);
        let outer = outer.then(|| self.typing.editor.put_aside());
        let mut editor = Editor::default();
        let mut list = History::default();
        self.lend(&mut editor, &mut list);
        if outer.is_none() {
            list.forget();
        }
        // A signal that ends a script waits until the terminal has its modes
        // back.
        self.traps.hold();
        // A command that a key runs can use `read -e`.
        let watched = self.traps.watches_keys();
        self.traps.watch_keys(true);
        let result = self.type_with(&mut editor, &mut list, asked, outer.is_some());
        self.traps.watch_keys(watched);
        self.lend(&mut editor, &mut list);
        if !self.bash && self.typing.editor.is_vi() {
            self.follow_mode();
        }
        self.typing.busy = outer.is_some();
        if let Some(line) = outer {
            self.typing.editor.go_back(line);
            // The other one is below it now.
            self.specs.complained = true;
        }
        if let Some(number) = self.traps.let_go() {
            self.die(number);
        }
        result
    }

    /// Take the editor and the history out of the shell, or put them back.
    fn lend(&mut self, editor: &mut Editor, list: &mut History) {
        std::mem::swap(&mut self.typing.editor, editor);
        std::mem::swap(&mut self.past.list, list);
    }

    fn type_with(
        &mut self,
        editor: &mut Editor,
        list: &mut History,
        asked: &Asked,
        inside: bool,
    ) -> io::Result<Typed> {
        let normal = terminal_attributes(io::stdin().as_fd())?;
        // Inside another editor, the terminal has the modes of that one.
        let usual = self.terminal.edited.map_or(normal, |(usual, _)| usual);
        let special = |index: usize| Some(usual.c_cc[index]).filter(|&b| b != DISABLED);
        editor.bind_specials([cc::VERASE, cc::VKILL, cc::VLNEXT, cc::VWERASE].map(special));
        editor.follow_locale(self.charset() == Charset::Bytes);
        editor.size = window();
        editor.prompt.clone_from(&asked.prompt);
        list.comment = self.event_rules().comment;
        editor.start(&asked.start, list);
        let terminal = self.value(b"TERM").unwrap_or_default();
        let plain = matches!(&terminal[..], b"" | b"dumb");
        let mut raw = Raw::new(normal, asked.hidden, self.bash)?;
        let mut drawing = Drawing {
            // Inside another editor, the terminal does this already.
            paste: !plain && !inside && editor.settings.is(Switch::EnableBracketedPaste),
            editor,
            screen: Screen::default(),
            out: Vec::new(),
            below: false,
            plain,
            // After `stty -echo` the keys do not show in the editor either.
            hidden: asked.hidden || usual.c_lflag & lflag::ECHO == 0,
        };
        drawing.mark_pastes(true);
        drawing.start();
        let notify = asked.command && self.notifies();
        let own_end = asked.delimiter != Some(b'\n');
        let mut typed = false;
        if self.interactive {
            self.traps.watch_children();
        }
        loop {
            let mut words = Words {
                shell: self,
                command: asked.command,
                bare: false,
            };
            let point = drawing.editor.point;
            let step = drawing.editor.step(list, &mut words);
            let done = match step {
                Step::More => None,
                Step::Accept => {
                    if drawing.plain {
                        // Without control sequences the line stays as it is.
                        drawing.editor.point = point;
                    }
                    Some(Typed::Line(drawing.editor.line.clone()))
                }
                Step::End => {
                    if self.bash && !drawing.paste {
                        // What the shell says next stands beside the prompt.
                        drawing.draw();
                    } else {
                        drawing.finish();
                    }
                    drawing.mark_pastes(false);
                    drawing.write(self);
                    return Ok(Typed::End);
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
                    self.lend(drawing.editor, list);
                    self.read_init();
                    self.lend(drawing.editor, list);
                    continue;
                }
                Step::Match { key, how } => {
                    let line = drawing.editor.line.clone();
                    let point = drawing.editor.point;
                    // A command can write after the line.
                    drawing.draw();
                    drawing.write(self);
                    self.specs.complained = false;
                    self.lend(drawing.editor, list);
                    // The terminal stays with the editor, so that keys that
                    // come in the meantime do not show.
                    let edited = self.terminal.edited.replace((normal, raw.modes));
                    let found = self.completed(&line, point, key, how);
                    self.terminal.edited = edited;
                    self.lend(drawing.editor, list);
                    raw.set()?;
                    if std::mem::take(&mut self.specs.complained) {
                        drawing.start();
                    }
                    match found {
                        Ok(found) => drawing.editor.give(found),
                        Err(unwind) => {
                            self.unwind = Some(unwind);
                            drawing.mark_pastes(false);
                            drawing.write(self);
                            return Ok(Typed::Signal);
                        }
                    }
                    continue;
                }
                Step::Run(command) => {
                    drawing.erase();
                    drawing.write(self);
                    drop(raw);
                    let result = self.run_bound(drawing.editor, list, command);
                    raw = Raw::new(normal, asked.hidden, self.bash)?;
                    result?;
                    continue;
                }
                Step::Edit { vi } => {
                    drawing.finish();
                    drawing.mark_pastes(false);
                    drawing.write(self);
                    drop(raw);
                    let text = drawing.editor.line.clone();
                    self.lend(drawing.editor, list);
                    let text = self.edit_command(vi, &text);
                    self.lend(drawing.editor, list);
                    if let Some(text) = text? {
                        return Ok(Typed::Line(text));
                    }
                    raw = Raw::new(normal, asked.hidden, self.bash)?;
                    drawing.mark_pastes(true);
                    drawing.start();
                    continue;
                }
            };
            let enough = || {
                let line = &drawing.editor.line;
                // Text that was there from the start is not enough alone.
                let most = asked
                    .most
                    .filter(|&most| most == 0 || typed && drawing.editor.is_at_rest())?;
                (self.charset().units(line).count() >= most).then(|| Typed::Line(line.clone()))
            };
            if let Some(typed) = done.or_else(enough) {
                drawing.editor.region = Default::default();
                drawing.finish();
                drawing.mark_pastes(false);
                drawing.write(self);
                return Ok(typed);
            }
            // Text that arrives at once is drawn at once, and a paste shows
            // when all of it is there.
            if !drawing.editor.is_pasting() && !ready(Duration::ZERO)? {
                drawing.draw();
                drawing.write(self);
            }
            let waited = self.wait_for_key(&mut drawing, &raw.modes, asked, notify)?;
            typed |= matches!(waited, Waited::Key(_) | Waited::Size(Some(_)));
            // A byte of a paste or of a sequence is not a key of its own.
            let own_end = own_end && drawing.editor.is_at_rest();
            match waited {
                Waited::Key(byte) if own_end && asked.delimiter == Some(byte) => {
                    let line = drawing.editor.line.clone();
                    drawing.finish();
                    drawing.mark_pastes(false);
                    drawing.write(self);
                    return Ok(Typed::Line(line));
                }
                // It does not end the line then.
                Waited::Key(byte @ (b'\r' | b'\n')) if own_end => drawing.editor.put_byte(byte),
                Waited::Key(byte) => drawing.editor.push(byte),
                Waited::Again => {}
                Waited::Size(key) => {
                    // What the action writes comes at the cursor, and the line
                    // stays as it was. So does the terminal, as for a match.
                    self.specs.complained = false;
                    self.lend(drawing.editor, list);
                    let edited = self.terminal.edited.replace((normal, raw.modes));
                    let result = self.run_traps();
                    self.terminal.edited = edited;
                    self.lend(drawing.editor, list);
                    if let Err(unwind) = result {
                        self.unwind = Some(unwind);
                        drawing.mark_pastes(false);
                        drawing.write(self);
                        return Ok(Typed::Signal);
                    }
                    raw.set()?;
                    if std::mem::take(&mut self.specs.complained) {
                        drawing.start();
                    }
                    if let Some(byte) = key {
                        drawing.editor.push(byte);
                    }
                }
                Waited::End => {
                    drawing.mark_pastes(false);
                    drawing.write(self);
                    return Ok(Typed::End);
                }
                Waited::Time => {
                    drawing.erase();
                    drawing.mark_pastes(false);
                    drawing.write(self);
                    return Ok(Typed::Time);
                }
                Waited::Signal => {
                    let trapped = self.traps.traps_interrupt();
                    let interrupt = self.traps.interrupting() == Some(SIGINT);
                    let mut shown = 0;
                    if interrupt && drawing.editor.forget_changes() {
                        drawing.draw();
                    }
                    if interrupt && drawing.editor.settings.is(Switch::EchoControlCharacters) {
                        // The key is that of the terminal's settings.
                        let key = raw.modes.c_cc[cc::VINTR];
                        if key < b' ' || key == 0x7f {
                            drawing.out.extend([b'^', key ^ 0x40]);
                            shown = 2;
                        } else {
                            drawing.out.push(key);
                            shown = 1;
                        }
                    }
                    // After the action, `read` goes on with the line.
                    let ends = interrupt && (asked.command || !trapped);
                    if !ends {
                        drawing.finish();
                    } else if !drawing.below {
                        drawing.screen.leave(shown, &mut drawing.out);
                    }
                    drawing.mark_pastes(false);
                    drawing.write(self);
                    drop(raw);
                    self.lend(drawing.editor, list);
                    let result = self.run_traps();
                    self.lend(drawing.editor, list);
                    if ends && trapped {
                        self.error_text(b"\r\n");
                        self.status = 128 + SIGINT;
                        self.statuses = vec![self.status];
                    }
                    if let Err(unwind) = result {
                        self.unwind = Some(unwind);
                    }
                    if ends || self.unwind.is_some() {
                        return Ok(Typed::Signal);
                    }
                    raw = Raw::new(normal, asked.hidden, self.bash)?;
                    drawing.mark_pastes(true);
                    drawing.start();
                }
            }
        }
    }

    fn wait_for_key(
        &mut self,
        drawing: &mut Drawing,
        modes: &Termios,
        asked: &Asked,
        notify: bool,
    ) -> io::Result<Waited> {
        let interrupted = |shell: &Self| {
            let traps = &shell.traps;
            // The action for a signal that no key sent waits until the user
            // has entered the line.
            if asked.command {
                traps.interrupting_line().is_some()
            } else {
                traps.interrupting().is_some()
            }
        };
        let seen = self.traps.arrivals();
        if self.traps.key_signaled() {
            self.follow_signal(drawing.editor, modes)?;
        }
        let news = self.collect(notify);
        if !news.is_empty() {
            drawing.finish();
            drawing.out.extend(news);
            drawing.start();
            return Ok(Waited::Again);
        }
        if interrupted(self) {
            return Ok(Waited::Signal);
        }
        let pastes = drawing.editor.is_pasting();
        if !pastes && window() != drawing.editor.size {
            drawing.editor.size = window();
            self.follow_size(false);
            if asked.command && self.traps.follows_window() {
                return Ok(Waited::Size(None));
            }
            drawing.erase();
            return Ok(Waited::Again);
        }
        let left = asked
            .deadline
            .map(|end| end.saturating_duration_since(Instant::now()));
        let rest = drawing.editor.waits();
        let rest = rest.map(|time| Duration::from_millis(u64::try_from(time).unwrap_or(0)));
        let sequence = match (left, rest) {
            (Some(left), Some(rest)) => rest <= left,
            _ => rest.is_some(),
        };
        if let Some(time) = if sequence { rest } else { left } {
            if !ready(time)? {
                if interrupted(self) || window() != drawing.editor.size {
                    return Ok(Waited::Again);
                }
                if sequence {
                    drawing.editor.expire();
                    return Ok(Waited::Again);
                }
                let over = asked.deadline.is_some_and(|end| Instant::now() >= end);
                return Ok(if over { Waited::Time } else { Waited::Again });
            }
        }
        let key = self.traps.wait_input(seen);
        // Ctrl-Z does not end the line. A key before it stays, and can be the Enter for the job
        // that it is to stop.
        let mut ends = || self.traps.key_signals() && interrupted(self);
        match key.and_then(|()| read_key(modes, &mut ends)) {
            Ok(Key::End) => Ok(Waited::End),
            // The next look at the signals finds it.
            Ok(Key::Signal) => Ok(Waited::Again),
            Ok(Key::Byte(byte)) => {
                // In psh a carriage return still becomes a newline, because a line
                // that is typed ahead can be for a command. Both are Enter.
                let enter = byte == b'\n' && !self.bash && !pastes;
                let byte = if enter { b'\r' } else { byte };
                // The window can change while the key comes, and then its rows are not where
                // the line was drawn.
                if !pastes && window() != drawing.editor.size {
                    drawing.editor.size = window();
                    self.follow_size(false);
                    if asked.command && self.traps.follows_window() {
                        return Ok(Waited::Size(Some(byte)));
                    }
                    drawing.erase();
                }
                Ok(Waited::Key(byte))
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(Waited::Again),
            Err(error) => Err(error),
        }
    }

    /// Go on after a key sent a signal. What was typed after it waits in the
    /// editor, and what was pasted with it is gone.
    fn follow_signal(&mut self, editor: &mut Editor, modes: &Termios) -> io::Result<()> {
        let rest = after_signal(modes, editor.is_pasting(), || self.traps.key_signaled())?;
        editor.drop_paste();
        editor.queue_all(&rest);
        Ok(())
    }

    /// Run a command that `bind -x` gave to some keys. It can change the
    /// line.
    fn run_bound(
        &mut self,
        editor: &mut Editor,
        list: &mut History,
        command: Bytes,
    ) -> io::Result<()> {
        for (name, value) in editor.variables_of_line() {
            self.set_default(name, &value);
            self.variable(name.as_bytes()).export = true;
        }
        self.lend(editor, list);
        let (status, line) = (self.status, self.line);
        self.levels += 1;
        let result = self.run(&mut Input::text(command, line + 1), "");
        self.levels -= 1;
        self.line = line;
        self.lend(editor, list);
        editor.take_back(|name| self.value(name.as_bytes()));
        for name in ["LINE", "POINT", "MARK", "ARGUMENT"] {
            self.variables.remove(format!("READLINE_{name}").as_bytes());
        }
        if let Err(unwind @ (Unwind::Exit | Unwind::Interrupt)) = result {
            self.unwind = Some(unwind);
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.status = status;
        Ok(())
    }

    /// Edit the line with an editor of files. Without a result, that failed.
    fn edit_command(&mut self, vi: bool, text: &[u8]) -> io::Result<Option<Bytes>> {
        let editor = [&b"VISUAL"[..], b"EDITOR"]
            .iter()
            .find_map(|name| self.value(name).filter(|value| !value.is_empty()));
        let other: &[u8] = if vi { b"vi" } else { b"emacs" };
        let editor = editor.unwrap_or_else(|| self.usual_editor(other));
        if self.bash && !text.is_empty() {
            self.record_line(true, text);
        }
        let status = self.status;
        let edited = self.edit_text(&editor, b"fc", text);
        self.status = status;
        match edited {
            Ok(Some(text)) => {
                let text = text.strip_suffix(b"\n").unwrap_or(&text).to_vec();
                // Each line shows when the shell reads it, between what the commands write.
                self.typing.unseen = !text.is_empty();
                Ok(Some(text))
            }
            Ok(None) => Ok(None),
            Err(unwind) => {
                self.unwind = Some(unwind);
                Err(io::ErrorKind::Interrupted.into())
            }
        }
    }

    /// The prompt for a terminal that edits the lines itself.
    pub fn plain_prompt(&mut self, first: bool) -> Bytes {
        plain(&self.prompt(first))
    }
}

/// What came while the editor waited.
enum Waited {
    Key(u8),
    /// Look at everything again.
    Again,
    End,
    Time,
    Signal,
    /// The window has a new size, for which there is an action, and a key can have come too.
    Size(Option<u8>),
}

// The built-in.

impl Binds for Shell {
    fn with_editor<T>(&mut self, use_them: impl FnOnce(&mut Editor, &mut History) -> T) -> T {
        use_them(&mut self.typing.editor, &mut self.past.list)
    }

    fn read_keys(&mut self, name: &[u8]) -> io::Result<()> {
        self.read_bindings(name)
    }
}

pub fn bind(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if !shell.keeps_keys() {
        shell.error(b"bind: warning: line editing not enabled");
    }
    shell.prepare_keys();
    let result = commands::bind(shell, &args[1..]);
    if shell.keeps_keys() {
        shell.follow_mode();
    }
    result
}
