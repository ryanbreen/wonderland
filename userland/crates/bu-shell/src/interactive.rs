//! Reading of a line at the terminal with the editor of bash, which bash(1)
//! describes under READLINE, and the built-in `bind`.
use crate::{
    ast::Bytes,
    builtins::usage,
    complete::Words,
    input::Input,
    jobs::change_modes,
    pattern::Charset,
    prompt::plain,
    shell::{Flow, Opt, Shell, Unwind},
    toggles::Toggle,
    traps::Traps,
};
use bu_diag::{file_error, FAILURE};
use bu_prompt::{
    editor::{Editor, Step},
    functions::{Function, FUNCTIONS},
    history::History,
    init::{self, Surroundings, Target},
    keymap::Binding,
    keys::{self, PASTE, PASTE_END},
    screen::{Screen, Shape},
    settings::{Bell, Switch},
};
use bu_sys::{
    screen::{poll_input, DISABLED, VDISCARD},
    shell as sys,
    signal::SIGINT,
    terminal::{cc, iflag, lflag, window_size},
    terminal_attributes, Termios,
};
use bu_terminfo::Entry;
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

/// How long input after the signal of a key can take to come, if it was
/// pasted with it: the first byte, one after others, and one in a paste.
const REST: [Duration; 3] = [
    Duration::from_millis(20),
    Duration::from_millis(50),
    Duration::from_secs(2),
];

/// How long the screen shows a visible bell.
const FLASH: Duration = Duration::from_millis(100);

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
    /// Whether the user edits a line now.
    busy: bool,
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

/// The terminal while the editor has it. The old modes come back with the
/// end of this value.
struct Raw {
    normal: Termios,
    modes: Termios,
}

impl Raw {
    fn new(normal: Termios, hidden: bool, bash: bool) -> io::Result<Self> {
        let mut modes = normal;
        if hidden {
            modes.c_lflag &= !lflag::ECHOK;
        }
        modes.c_lflag &= !(lflag::ICANON | lflag::ECHO);
        if bash {
            modes.c_iflag &= !(iflag::ICRNL | iflag::INLCR);
        }
        (modes.c_cc[cc::VMIN], modes.c_cc[cc::VTIME]) = (1, 0);
        // The editor has keys of its own for these.
        modes.c_cc[cc::VLNEXT] = DISABLED;
        modes.c_cc[VDISCARD] = DISABLED;
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        {
            modes.c_cc[cc::VDSUSP] = DISABLED;
        }
        let raw = Self { normal, modes };
        raw.set()?;
        Ok(raw)
    }

    fn set(&self) -> io::Result<()> {
        change_modes(io::stdin().as_fd(), &self.modes)
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        // If the terminal is gone, the next read says so.
        let _ = change_modes(io::stdin().as_fd(), &self.normal);
    }
}

fn told_window() -> bu_sys::terminal::Winsize {
    let size = window_size(io::stdin().as_fd());
    let size = size.or_else(|_| window_size(io::stderr().as_fd()));
    size.unwrap_or_default()
}

/// The rows and the columns of the screen. A terminal such as a serial line
/// does not tell them, and counts as one of the usual size.
fn window() -> (usize, usize) {
    let size = told_window();
    let or = |count: u16, usual| match count {
        0 => usual,
        count => count.into(),
    };
    (or(size.ws_row, 24), or(size.ws_col, 80))
}

/// Drop the rest of a paste after a key in it sent a signal, because the
/// terminal dropped its start. Other input comes back.
fn after_signal(first: Option<u8>, mut pastes: bool, traps: &mut Traps) -> io::Result<Bytes> {
    let mut text: Bytes = first.into_iter().collect();
    loop {
        if text.ends_with(PASTE_END) {
            let starts = text.windows(PASTE.len()).rposition(|part| part == PASTE);
            if pastes || starts.is_none() {
                text.clear();
                pastes = false;
            }
        }
        let time = match (pastes, text.is_empty()) {
            (true, _) => REST[2],
            (_, false) => REST[1],
            _ => REST[0],
        };
        let mut byte = [0];
        if !ready(time)? {
            // The next one in the same paste ends the wait as well.
            if traps.key_signaled() {
                continue;
            }
            return Ok(if pastes { Bytes::new() } else { text });
        }
        match sys::read(0, &mut byte) {
            Ok(0) => return Ok(text),
            Ok(_) => text.push(byte[0]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

fn ready(timeout: Duration) -> io::Result<bool> {
    match poll_input(Some(io::stdin().as_fd()), timeout) {
        // The caller looks for signals before it reads.
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(false),
        result => result,
    }
}

/// The line on the screen while it is edited.
struct Drawing<'a> {
    editor: &'a mut Editor,
    screen: Screen,
    out: Bytes,
    /// Whether text of the editor is below the line, which waits for keys.
    below: bool,
    plain: bool,
    paste: bool,
    hidden: bool,
}

impl Drawing<'_> {
    fn shape(&self) -> Shape {
        Shape {
            rows: self.editor.size.0,
            columns: self.editor.size.1,
            bytewise: self.editor.bytewise,
            octal: !self.editor.settings.is(Switch::OutputMeta),
            plain: self.plain,
            scrolls: self.editor.settings.is(Switch::HorizontalScrollMode)
                || self.editor.size.0 == 1,
        }
    }

    fn start(&mut self) {
        let prompt = self.editor.full_prompt();
        self.screen.start(&prompt, self.shape(), &mut self.out);
        self.below = false;
    }

    fn draw(&mut self) {
        if !self.below {
            let (prompt, mut line, mut point, region) = self.editor.view();
            if self.hidden {
                (line, point) = (Vec::new(), 0);
            }
            let settings = &self.editor.settings;
            self.screen.colors.clone_from(&settings.colors);
            let shows = settings.colors[0]
                .as_ref()
                .map_or(true, |own| !own.is_empty());
            let region = if shows && settings.is(Switch::EnableActiveRegion) {
                region
            } else {
                0..0
            };
            self.screen
                .draw(&prompt, &line, point, region, &mut self.out);
        }
    }

    /// Draw the line, and go to the row after it.
    fn finish(&mut self) {
        if !self.below {
            self.draw();
            self.screen.finish(&mut self.out);
        }
    }

    /// Remove the line, for a new start in its place.
    fn erase(&mut self) {
        if !self.below {
            self.screen.erase(&mut self.out);
            self.screen.begin(self.shape());
        }
        self.below = false;
    }

    /// Let the terminal tell a paste from typing, or no longer.
    fn mark_pastes(&mut self, on: bool) {
        if self.paste {
            self.out.extend(if on {
                &b"\x1b[?2004h"[..]
            } else {
                b"\x1b[?2004l\r"
            });
        }
    }

    fn write(&mut self, shell: &Shell) {
        let bells = self.editor.take_bells();
        let flash = (bells > 0 && self.editor.settings.bell == Bell::Visible)
            .then(|| shell.value(b"TERM"))
            .flatten()
            .and_then(|name| Entry::load(OsStr::from_bytes(&name)).ok())
            .and_then(|entry| entry.text("flash").map(<[u8]>::to_vec));
        if let Some(flash) = flash {
            // The two parts are the start and the end of the flash.
            let at = flash.windows(2).position(|part| part == b"$<");
            let (start, end) = flash.split_at(at.unwrap_or(flash.len()));
            shell.error_text(&[&std::mem::take(&mut self.out)[..], start].concat());
            if !end.is_empty() {
                std::thread::sleep(FLASH);
                self.out.extend(bu_terminfo::unpadded(end));
            }
        } else {
            self.out.extend(std::iter::repeat_n(7, bells));
        }
        if !self.out.is_empty() {
            shell.error_text(&std::mem::take(&mut self.out));
        }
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
                    let Some(text) = self.read_typed(first)? else {
                        return Ok(None);
                    };
                    let mut lines = text.split_inclusive(|&b| b == b'\n').map(<[u8]>::to_vec);
                    let line = lines.next().unwrap_or_default();
                    self.typing.ahead.extend(lines);
                    line
                }
            };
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
            self.notify();
            self.check_mail();
        }
        if !self.edits_keys() {
            let line = self.read_plain(first)?;
            if let Some(line) = line.as_ref().filter(|_| self.keeps_keys()) {
                if !bu_sys::isatty_fd(0) {
                    self.error_text(line);
                }
            }
            return Ok(line);
        }
        let limit = self
            .value(b"TMOUT")
            .and_then(|limit| crate::builtins::seconds(&limit));
        let limit = limit.filter(|limit| first && !limit.is_zero());
        let prompt = self.prompt(first);
        if first {
            // A command in the prompt can outlive a job.
            self.notify();
        }
        self.type_command(prompt, limit)
    }

    /// Edit a line of commands, for so long.
    pub fn type_command(
        &mut self,
        prompt: Bytes,
        limit: Option<Duration>,
    ) -> io::Result<Option<Bytes>> {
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
            Typed::Line(line) => {
                if let Err(unwind) = self.run_traps() {
                    self.unwind = Some(unwind);
                    return Err(io::ErrorKind::Interrupted.into());
                }
                Ok(Some([&line[..], b"\n"].concat()))
            }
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
        if self.value(b"HISTFILE").is_none() {
            let home = self.home().unwrap_or_default();
            self.set_default("HISTFILE", &[&home[..], b"/.bash_history"].concat());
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
        if notify {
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
                    drawing.finish();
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
                    let found = self.programmed(&line, point, key, how);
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
            let waited = self.wait_for_key(&mut drawing, asked, notify)?;
            typed |= matches!(waited, Waited::Key(_));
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
                Waited::Size => {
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
                    if interrupt && drawing.editor.settings.is(Switch::EchoControlCharacters) {
                        // The key is that of the terminal's settings.
                        let key = raw.modes.c_cc[cc::VINTR];
                        if key < b' ' || key == 0x7f {
                            drawing.out.extend([b'^', key ^ 0x40]);
                        } else {
                            drawing.out.push(key);
                        }
                    }
                    // After the action, `read` goes on with the line.
                    let ends = interrupt && (asked.command || !trapped);
                    if !ends {
                        drawing.finish();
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
        if self.traps.key_signaled() {
            self.follow_signal(drawing.editor, None)?;
        }
        if interrupted(self) {
            return Ok(Waited::Signal);
        }
        let pastes = drawing.editor.is_pasting();
        if !pastes && window() != drawing.editor.size {
            drawing.editor.size = window();
            self.follow_size(false);
            if asked.command && self.traps.follows_window() {
                return Ok(Waited::Size);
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
        let mut byte = [0];
        match sys::read(0, &mut byte) {
            Ok(0) => Ok(Waited::End),
            Ok(_) if self.traps.key_signaled() => {
                self.follow_signal(drawing.editor, Some(byte[0]))?;
                Ok(if interrupted(self) {
                    Waited::Signal
                } else {
                    Waited::Again
                })
            }
            // In psh a carriage return still becomes a newline, because a line
            // that is typed ahead can be for a command. Both are Enter.
            Ok(_) if byte[0] == b'\n' && !self.bash && !pastes => Ok(Waited::Key(b'\r')),
            Ok(_) => Ok(Waited::Key(byte[0])),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                let news = if notify { self.news() } else { Bytes::new() };
                if !news.is_empty() {
                    drawing.finish();
                    drawing.out.extend(news);
                    drawing.start();
                }
                Ok(Waited::Again)
            }
            Err(error) => Err(error),
        }
    }

    /// Go on after a key sent a signal. What was typed after it waits in the
    /// editor, and what was pasted with it is gone.
    fn follow_signal(&mut self, editor: &mut Editor, first: Option<u8>) -> io::Result<()> {
        let rest = after_signal(first, editor.is_pasting(), &mut self.traps)?;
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
        let bytewise = editor.bytewise;
        let count = |text: &[u8]| {
            if bytewise {
                text.len()
            } else {
                Charset::Utf8.units(text).count()
            }
        };
        let place = |line: &[u8], value: Option<Bytes>| {
            let value = value.and_then(|text| std::str::from_utf8(&text).ok()?.parse().ok());
            let value: usize = value.unwrap_or(0);
            if bytewise {
                return value.min(line.len());
            }
            let units = Charset::Utf8.units(line).take(value);
            units.map(|unit| unit.width()).sum()
        };
        let point = count(&editor.line[..editor.point]);
        let mark = count(&editor.line[..editor.mark.min(editor.line.len())]);
        let mut own = vec![
            ("READLINE_LINE", editor.line.clone()),
            ("READLINE_POINT", point.to_string().into()),
            ("READLINE_MARK", mark.to_string().into()),
        ];
        let argument = editor.count.map(|count| count.to_string().into());
        own.extend(argument.map(|count| ("READLINE_ARGUMENT", count)));
        for (name, value) in own {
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
        let line = self.value(b"READLINE_LINE").unwrap_or_default();
        let point = place(&line, self.value(b"READLINE_POINT"));
        let mark = place(&line, self.value(b"READLINE_MARK"));
        for name in ["LINE", "POINT", "MARK", "ARGUMENT"] {
            self.variables.remove(format!("READLINE_{name}").as_bytes());
        }
        editor.take_back(line, point, mark);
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
                if !text.is_empty() {
                    self.error_text(&[&text[..], b"\n"].concat());
                }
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
    /// The window has a new size, for which there is an action.
    Size,
}

// The built-in.

const SYNOPSIS: &str = "[-lpsvPSVX] [-m keymap] [-f filename] [-q name] [-u name] [-r keyseq] \
                        [-x keyseq:shell-command] [keyseq:readline-function or readline-command]";

pub fn bind(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let mut shown = Vec::new();
    let mut named: Vec<(u8, Bytes)> = Vec::new();
    let mut rest = &args[1..];
    if !shell.keeps_keys() {
        shell.error(b"bind: warning: line editing not enabled");
    }
    while let Some(mut group) = rest.first().and_then(|word| word.strip_prefix(b"-")) {
        if group.is_empty() {
            break;
        }
        rest = &rest[1..];
        if group == b"-" {
            break;
        }
        while let Some((&letter, after)) = group.split_first() {
            group = after;
            if b"lpsvPSVX".contains(&letter) {
                shown.push(letter);
                continue;
            }
            if !b"mfqurx".contains(&letter) {
                shell.error(&[b"bind: -", &[letter][..], b": invalid option"].concat());
                return Ok(usage(shell, "bind", SYNOPSIS));
            }
            let value = if !group.is_empty() {
                std::mem::take(&mut group).to_vec()
            } else if let Some((value, after)) = rest.split_first() {
                rest = after;
                value.clone()
            } else {
                let reason = b": option requires an argument";
                shell.error(&[b"bind: -", &[letter][..], reason].concat());
                return Ok(usage(shell, "bind", SYNOPSIS));
            };
            named.push((letter, value));
        }
    }
    shell.prepare_keys();
    let before = shell.typing.editor.target;
    let result = bind_with(shell, &shown, &named, rest);
    if named.iter().any(|(letter, _)| *letter == b'm') {
        shell.typing.editor.target = before;
    }
    if shell.keeps_keys() {
        shell.follow_mode();
    }
    result
}

fn bind_with(shell: &mut Shell, shown: &[u8], named: &[(u8, Bytes)], rest: &[Bytes]) -> Flow<i32> {
    let value = |wanted| named.iter().rev().find(|(letter, _)| *letter == wanted);
    let value = |wanted| value(wanted).map(|(_, value)| value);
    let refuse = |shell: &Shell, start: &[u8], what: &[u8], reason: &str| {
        shell.error(&[b"bind: ", start, what, reason.as_bytes()].concat());
        Ok(i32::from(FAILURE))
    };
    if let Some(name) = value(b'm') {
        match Target::named(name) {
            Some(target) => shell.typing.editor.target = target,
            None => return refuse(shell, b"`", name, "': invalid keymap name"),
        }
    }
    let target = shell.typing.editor.target;
    let convert = shell.typing.editor.settings.is(Switch::ConvertMeta);
    let mut out = Vec::new();
    for letter in *b"lpPsSvVX" {
        if !shown.contains(&letter) {
            continue;
        }
        let editor = &shell.typing.editor;
        let limit = shell.past.list.limit().map_or(-1, |limit| limit as i64);
        out.extend(match letter {
            b'l' => {
                let names = FUNCTIONS.iter().map(|(name, _)| format!("{name}\n"));
                names.collect::<String>().into()
            }
            b'p' | b'P' => init::functions(editor, target, letter == b'p'),
            b's' | b'S' => init::macros(editor, target, letter == b's'),
            b'v' | b'V' => init::variables(editor, limit, letter == b'v'),
            _ => init::commands(editor, target),
        });
    }
    let mut status = crate::builtins::write_out(shell, b"bind", &out)?;
    if let Some(name) = value(b'f') {
        if let Err(error) = shell.read_bindings(name) {
            let reason = format!(": cannot read: {}", file_error(&error));
            return refuse(shell, b"", name, &reason);
        }
    }
    if let Some(name) = value(b'q') {
        let Some(function) = Function::named(name) else {
            return refuse(shell, b"`", name, "': unknown function name");
        };
        let keys = shell.typing.editor.sequences(target, function);
        let name = String::from_utf8_lossy(name);
        let text = if keys.is_empty() {
            status = 1;
            format!("{name} is not bound to any keys.\n")
        } else {
            let more = if keys.len() > 5 { ", ..." } else { "." };
            let keys: Vec<_> = keys
                .iter()
                .take(5)
                .map(|keys| format!("\"{keys}\""))
                .collect();
            format!("{name} can be invoked via {}{more}\n", keys.join(", "))
        };
        status = status.max(crate::builtins::write_out(shell, b"bind", text.as_bytes())?);
    }
    if let Some(name) = value(b'u') {
        let Some(function) = Function::named(name) else {
            return refuse(shell, b"`", name, "': unknown function name");
        };
        let map = shell.typing.editor.map_mut(target.mode);
        map.unbind_all(target.start, function);
    }
    if let Some(keys) = value(b'r') {
        let keys = [target.start, &keys::parse(keys, convert)].concat();
        shell.typing.editor.map_mut(target.mode).unbind(&keys);
    }
    for (_, text) in named.iter().filter(|(letter, _)| *letter == b'x') {
        let text = text.trim_ascii_start();
        let Some(quoted) = text.strip_prefix(b"\"") else {
            return refuse(
                shell,
                b"",
                text,
                ": first non-whitespace character is not `\"'",
            );
        };
        // Where a quote ends, past the characters after a backslash.
        let closing = |text: &[u8], quote: u8| {
            let mut end = 0;
            while end < text.len() && text[end] != quote {
                end += if text[end] == b'\\' { 2 } else { 1 };
            }
            Some(end).filter(|&end| end < text.len())
        };
        let Some(end) = closing(quoted, b'"') else {
            return refuse(shell, b"no closing `\"' in ", text, "");
        };
        let (keys, after) = (&quoted[..end], quoted[end + 1..].trim_ascii_start());
        let Some(command) = after.strip_prefix(b":") else {
            return refuse(shell, b"", text, ": missing colon separator");
        };
        // The command can be in quotes, and what is inside stays as it is.
        let mut command = command.trim_ascii_start();
        if let Some((&quote @ (b'"' | b'\''), inside)) = command.split_first() {
            let Some(end) = closing(inside, quote) else {
                let reason = format!("no closing `{}' in ", char::from(quote));
                return refuse(shell, reason.as_bytes(), text, "");
            };
            command = &inside[..end];
        }
        let command = command.to_vec();
        let keys = [target.start, &keys::parse(keys, convert)].concat();
        let map = shell.typing.editor.map_mut(target.mode);
        map.bind(&keys, Binding::Command(command));
    }
    for word in rest {
        let list = &mut shell.past.list;
        let result = init::apply(&mut shell.typing.editor, list, word);
        if let Err(message) = result {
            shell.error_text(&[b"readline: ", &message[..], b"\n"].concat());
        }
    }
    Ok(status)
}
