//! Programs in a terminal that a window shows: Vim's reference manual, terminal.txt.
//!
//! The screen of the program is an emulator's. What leaves it at the top becomes lines of the
//! buffer, and the screen itself becomes lines too as soon as someone moves around in it or the
//! program ends. Such a text belongs to the program: it can be read, but no command changes it.
mod calls;
mod command;
mod dump;
mod keys;
mod screen;
#[cfg(test)]
mod tests;

pub use screen::{Piece, Shown};

use super::{
    buffer::{Buffer, Text},
    buffers::Deletion,
    jobs::Job,
    value::Value,
    Editor, Result, Shape,
};
use bu_mux::{
    cell::{Colour, Look},
    history,
};
use libvt::{Cell, Notice, Rows, TermEmu};
use std::{collections::VecDeque, io::Write, rc::Rc, time::Duration};

pub(crate) const RUNS: &str = "E948: Job still running (add ! to end the job)";
pub(crate) const NOT_MODIFIABLE: &str =
    "E946: Cannot make a terminal with running job modifiable: modifiable";
pub(crate) const NO_FILE: &str = "E676: No matching autocommands for buftype=terminal buffer";
/// What can come after ++ in :terminal.
pub(crate) const OPTIONS: [&str; 13] = [
    "close",
    "noclose",
    "open",
    "curwin",
    "hidden",
    "norestore",
    "shell",
    "kill=",
    "rows=",
    "cols=",
    "eof=",
    "type=",
    "api=",
];
/// What a program sends to have the editor do something: terminal.txt, terminal-api.
const MESSAGE: &[u8] = b"\x1b]51;";
/// Local bound for such a message.
const LONGEST: usize = 1 << 20;
/// The same for what a program does not read.
const MOST_WAITING: usize = 1 << 22;
/// Local bounds for the size of a screen: what 'termwinsize' and term_setsize() take.
const MOST: usize = 1000;
/// How long it is waited for a program that was told to end.
const PATIENCE: Duration = Duration::from_secs(1);

/// What a terminal does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The keys go to its program.
    Runs,
    /// The program runs, and the keys move around in the text.
    Rests,
    Over,
}

/// A part of a line that looks the same.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Run {
    /// The byte after it.
    end: usize,
    look: Look,
}
/// The parts of a line, or nothing where all of it is plain.
type Runs = Option<Box<[Run]>>;
struct Row {
    text: Text,
    runs: Runs,
}

/// What happens when the program ends: term_finish and term_opencmd.
#[derive(Clone, Debug, Default, PartialEq)]
enum Finish {
    #[default]
    Stay,
    Close,
    Open(Option<Vec<u8>>),
}

pub(crate) struct Terminal {
    vt: TermEmu,
    spare: Rows,
    /// The program, if this is no picture of a screen.
    pub job: Option<Rc<Job>>,
    phase: Phase,
    /// Whether the keys moved around in the text when the program ended.
    rested: bool,
    /// The looks of the lines in the buffer.
    looks: VecDeque<Runs>,
    /// So many lines of the buffer have left the screen, and so many after them are those of
    /// the screen. Without any the buffer has one empty line.
    above: usize,
    laid: usize,
    /// What left the screen while someone reads the text.
    kept: Vec<Row>,
    title: Vec<u8>,
    /// What the program named the color of the cursor.
    cursor_color: Vec<u8>,
    /// A size that does not follow the window as long as that has this one of its own.
    fixed: Option<((usize, usize), Option<(usize, usize)>)>,
    /// The start of a message whose end did not come yet.
    held: Vec<u8>,
    /// How often the text had changed when the program ended.
    ticks: u64,
    finish: Finish,
    /// The signal that ends the program when the editor ends.
    kill: Vec<u8>,
    /// The command for a session, if one is to have it.
    restore: Option<Vec<u8>>,
    /// The start of the names of the functions that the program can call.
    api: Vec<u8>,
    group: Vec<u8>,
    colors: Option<[u32; 16]>,
    dump: Option<dump::Dump>,
}

/// The line that a row of cells is, up to the last one that was written.
fn row_of(vt: &TermEmu, cells: &[Cell]) -> Row {
    let used = libvt::used(cells);
    if used
        .iter()
        .all(|cell| cell.ch.is_ascii() & cell.is_plain() & cell.is_written())
    {
        let text: Vec<u8> = used.iter().map(|cell| cell.ch as u8).collect();
        return Row {
            text: text.into(),
            runs: None,
        };
    }
    let (mut text, mut runs) = (String::new(), Vec::<Run>::new());
    for glyph in history::text_of(vt, cells) {
        glyph.push_to(&mut text);
        let end = text.len();
        match runs.last_mut() {
            Some(last) if last.look == glyph.look => last.end = end,
            _ => runs.push(Run {
                end,
                look: glyph.look,
            }),
        }
    }
    let plain = runs.iter().all(|run| run.look == Look::default());
    Row {
        text: text.into_bytes().into(),
        runs: (!plain).then(|| runs.into()),
    }
}

impl Terminal {
    fn new(job: Option<Rc<Job>>, (rows, cols): (usize, usize)) -> Self {
        Self {
            vt: TermEmu::new_pane(cols, rows),
            spare: Rows::default(),
            job,
            phase: Phase::Runs,
            rested: false,
            looks: VecDeque::new(),
            above: 0,
            laid: 0,
            kept: Vec::new(),
            title: Vec::new(),
            cursor_color: Vec::new(),
            fixed: None,
            held: Vec::new(),
            ticks: 0,
            finish: Finish::Stay,
            kill: Vec::new(),
            restore: None,
            api: b"Tapi_".to_vec(),
            group: Vec::new(),
            colors: None,
            dump: None,
        }
    }
    /// The rows and the columns.
    fn size(&self) -> (usize, usize) {
        let (cols, rows) = self.vt.size();
        (rows, cols)
    }
    /// How many lines left the screen.
    fn scrolled(&self) -> usize {
        self.above + self.kept.len()
    }
    /// The rows of the screen, up to the last one with something in it or the one above the
    /// cursor, but at least one.
    fn screen(&self) -> Vec<Row> {
        let rows = (0..self.size().0).map(|y| self.vt.row(y));
        let last = rows.clone().rposition(|row| !libvt::used(row).is_empty());
        let count = last.map_or(1, |last| last + 1).max(self.vt.cursor().1);
        rows.take(count).map(|row| row_of(&self.vt, row)).collect()
    }
    /// What has left the screen since the last time.
    fn left(&mut self) -> Vec<Row> {
        let mut rows = self.vt.left_rows(std::mem::take(&mut self.spare));
        let all = rows.iter().map(|row| row_of(&self.vt, row)).collect();
        rows.clear();
        self.spare = rows;
        all
    }
    /// Show what the program wrote. Returns the messages that are for the editor.
    fn feed(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        let all = [&std::mem::take(&mut self.held)[..], data].concat();
        let (mut rest, mut messages) = (&all[..], Vec::new());
        while let Some(at) = rest.windows(MESSAGE.len()).position(|part| part == MESSAGE) {
            self.show(&rest[..at]);
            let text = &rest[at + MESSAGE.len()..];
            // It ends with a bell, or as all such strings do.
            let end = text.iter().position(|&b| b == 7 || b == 27);
            // After an escape there is one more byte of the end.
            let end = end.filter(|&end| text[end..] != [27]);
            let Some(end) = end else {
                match text.len() <= LONGEST {
                    true => self.held = rest[at..].to_vec(),
                    // Nothing that is so long is a message.
                    false => self.show(&text[..0]),
                }
                return messages;
            };
            messages.push(text[..end].to_vec());
            let after = &text[end..];
            rest = match after {
                [7, after @ ..] | [27, b'\\', after @ ..] => after,
                _ => &after[1..],
            };
        }
        // The start of one can be the last thing that came.
        let start = (1..MESSAGE.len())
            .rev()
            .find(|&count| rest.ends_with(&MESSAGE[..count]));
        let (now, later) = rest.split_at(rest.len() - start.unwrap_or(0));
        self.held = later.to_vec();
        self.show(now);
        messages
    }
    fn show(&mut self, data: &[u8]) {
        match data.contains(&0) {
            // Measured: a NUL goes to the next line.
            true => {
                let data: Vec<u8> = data
                    .iter()
                    .map(|&b| if b == 0 { b'\n' } else { b })
                    .collect();
                self.vt.feed(&data);
            }
            false => self.vt.feed(data),
        }
        for notice in self.vt.notices() {
            match notice {
                Notice::Title(title) => self.title = title,
                Notice::ColorName(12, name) => self.cursor_color = name,
                _ => {}
            }
        }
    }
    /// Give the screen another size. What does not fit any more leaves it.
    fn resize(&mut self, (rows, cols): (usize, usize)) -> Vec<Row> {
        let mut gone = history::History {
            limit: usize::MAX,
            ..Default::default()
        };
        let before = self.left();
        history::resize(&mut self.vt, &mut gone, cols, rows);
        let lines = gone
            .lines
            .iter()
            .map(|line| screen::row_of_glyphs(&line.glyphs()));
        before.into_iter().chain(lines).collect()
    }
    fn is_over(&self) -> bool {
        self.phase == Phase::Over
    }
}

impl Editor {
    /// The text of a file, if it is here.
    pub(crate) fn buffer_of(&mut self, file: usize) -> Option<&mut Buffer> {
        match file == self.number {
            true => Some(&mut self.buffer),
            false => self.text_there(file),
        }
    }
    /// What the terminal of a file does, if it has one.
    pub fn phase_of(&self, file: usize) -> Option<Phase> {
        self.terminals.get(&file).map(|terminal| terminal.phase)
    }
    /// The same for the file that is edited.
    pub fn phase(&self) -> Option<Phase> {
        self.phase_of(self.number)
    }
    /// Whether a program still runs in the terminal of a file.
    pub(crate) fn runs_in(&self, file: usize) -> bool {
        let phase = self.phase_of(file);
        phase.is_some_and(|phase| phase != Phase::Over)
    }
    /// Change the lines of a terminal: take some away at the end, put others there, and keep
    /// only so many of those that left the screen as termwinscroll says.
    fn lay_rows(&mut self, file: usize, gone: usize, rows: Vec<Row>, screen: bool) {
        let limit = self.terminal_number(file, "termwinscroll").max(1);
        let Some(mut terminal) = self.terminals.remove(&file) else {
            return;
        };
        if let Some(buffer) = self.buffer_of(file) {
            // A line lent to an empty text is none of those that the rows are counted by.
            buffer.end_loan();
            let count = rows.len();
            let known = terminal.above + terminal.laid;
            let gone = gone.min(known);
            terminal.looks.truncate(known - gone);
            let (texts, looks): (Vec<_>, Vec<_>) =
                rows.into_iter().map(|row| (row.text, row.runs)).unzip();
            terminal.looks.extend(looks);
            let left = known - gone;
            match (left, count) {
                // The text always has a line.
                (0, 0) => buffer.put_apart(0, buffer.rows(), vec![Vec::new().into()]),
                (0, _) => buffer.put_apart(0, buffer.rows(), texts),
                _ => buffer.put_apart(left, buffer.rows() - left, texts),
            }
            (terminal.above, terminal.laid) = match screen {
                true => (left, count),
                false => (left + count, 0),
            };
            if terminal.above > limit {
                // Vim's reference manual, termwinscroll: a tenth of them goes at once.
                let first = (terminal.above - limit).max(limit / 10).min(terminal.above);
                terminal.looks.drain(..first);
                terminal.above -= first;
                match terminal.above + terminal.laid {
                    0 => buffer.put_apart(0, first, vec![Vec::new().into()]),
                    _ => buffer.put_apart(0, first, Vec::new()),
                }
            }
        }
        self.terminals.insert(file, terminal);
    }
    fn terminal_number(&mut self, file: usize, option: &'static str) -> usize {
        match file == self.number {
            true => self.num(option),
            false => self
                .see_options_of(file, |editor| editor.num(option))
                .unwrap_or_else(|| self.num(option)),
        }
    }
    fn terminal_text(&mut self, file: usize, option: &'static str) -> Vec<u8> {
        match file == self.number {
            true => self.value(option).to_vec(),
            false => self
                .see_options_of(file, |editor| editor.value(option).to_vec())
                .unwrap_or_default(),
        }
    }
    /// Take the rows of the screen out of the text again, because the program goes on.
    fn unlay(&mut self, file: usize) {
        if let Some(terminal) = self.terminals.get_mut(&file) {
            let kept = std::mem::take(&mut terminal.kept);
            let laid = terminal.laid;
            if laid > 0 || !kept.is_empty() {
                self.lay_rows(file, laid, kept, false);
            }
        }
    }
    /// Put the rows of the screen into the text.
    fn lay_screen(&mut self, file: usize) {
        self.unlay(file);
        if let Some(rows) = self.terminals.get(&file).map(|terminal| terminal.screen()) {
            self.lay_rows(file, 0, rows, true);
        }
    }
    /// Let commands see the screen of the program too, until that writes more.
    pub fn copy_screen(&mut self) {
        if self.phase() == Some(Phase::Runs) {
            self.lay_screen(self.number);
        }
    }
    /// Show what a program wrote.
    pub(crate) fn feed_terminal(&mut self, file: usize, data: &[u8], out: &mut dyn Write) {
        let Some(terminal) = self.terminals.get_mut(&file) else {
            return;
        };
        let messages = terminal.feed(data);
        let rows = terminal.left();
        let answer: Vec<u8> = terminal.vt.replies.drain(..).collect();
        let phase = terminal.phase;
        match phase {
            Phase::Rests => {
                terminal.kept.extend(rows);
                let many = terminal.kept.len();
                let limit = self.terminal_number(file, "termwinscroll").max(1);
                if let Some(terminal) = self.terminals.get_mut(&file).filter(|_| many > 2 * limit) {
                    terminal.kept.drain(..many - limit);
                }
            }
            _ => {
                self.unlay(file);
                if !rows.is_empty() {
                    self.lay_rows(file, 0, rows, false);
                }
            }
        }
        if !answer.is_empty() {
            self.write_to(file, &answer);
        }
        for message in messages {
            self.obey_program(file, &message, out);
        }
    }
    /// Give bytes to the program of a terminal.
    pub(crate) fn write_to(&mut self, file: usize, data: &[u8]) {
        let Some(terminal) = self.terminals.get(&file).filter(|t| !t.is_over()) else {
            return;
        };
        let channel = terminal
            .job
            .as_ref()
            .and_then(|job| job.channel.borrow().clone());
        if let Some(channel) = channel {
            let mut state = channel.state.borrow_mut();
            let part = state.part(super::jobs::Which::In);
            // A program that reads nothing does not get any amount of it.
            if part.screen == Some(file) && part.waits() + data.len() <= MOST_WAITING {
                part.send(data);
            }
        }
    }

    /// Whether there are any terminals.
    pub fn has_terminals(&self) -> bool {
        !self.terminals.is_empty()
    }
    /// Whether the terminal of a file has or had a program, and is no picture of one.
    pub(crate) fn has_program_in(&self, file: usize) -> bool {
        self.terminals
            .get(&file)
            .is_some_and(|terminal| terminal.job.is_some())
    }
    /// Give bytes to the program whose terminal is edited.
    pub fn write_to_program(&mut self, data: &[u8]) {
        self.write_to(self.number, data);
    }
    /// End that program.
    pub fn end_program(&mut self) {
        let terminal = self.terminals.get(&self.number);
        if let Some(job) = terminal.and_then(|terminal| terminal.job.as_ref()) {
            job.signal(bu_sys::signal::SIGKILL);
        }
    }
    /// The line of its text that is the first row of its screen.
    pub fn terminal_top(&self) -> usize {
        self.terminals
            .get(&self.number)
            .map_or(1, |terminal| terminal.above + 1)
    }
    /// Tell that program what the mouse did in a cell, if it wants to know: `event` is xterm's
    /// number of it.
    pub fn point_in_program(&mut self, event: u8, released: bool, (y, x): (usize, usize)) {
        let file = self.number;
        let Some(terminal) = self.terminals.get_mut(&file) else {
            return;
        };
        match event & 64 != 0 {
            true => {
                let up = if event & 1 == 0 { 1 } else { -1 };
                let across = event & 2 != 0;
                let (up, right) = if across { (0, -up) } else { (up, 0) };
                terminal.vt.wheel(up, right, event & 28, x, y);
            }
            false => terminal.vt.mouse(event, released, x, y),
        }
        let told: Vec<u8> = terminal.vt.replies.drain(..).collect();
        self.write_to(file, &told);
    }

    /// Type keys for the program of a terminal, in the form that registers have.
    pub fn type_to(&mut self, file: usize, keys: &[u8]) {
        let Some(terminal) = self.terminals.get(&file) else {
            return;
        };
        let bytes = keys::sent(keys, &terminal.vt);
        self.write_to(file, &bytes);
    }
    /// The keys go on to move around in the text of the terminal, which has the screen now.
    pub fn rest_terminal(&mut self) {
        let file = self.number;
        if self.phase() != Some(Phase::Runs) {
            return;
        }
        self.settle_screen();
        if let Some(terminal) = self.terminals.get_mut(&file) {
            terminal.phase = Phase::Rests;
        }
    }
    /// Put the screen of the terminal into its text, with the cursor where the program has it.
    pub fn settle_screen(&mut self) {
        let file = self.number;
        if self.phase() != Some(Phase::Runs) {
            return;
        }
        self.lay_screen(file);
        let Some(terminal) = self.terminals.get(&file) else {
            return;
        };
        let (x, y) = terminal.vt.cursor();
        let row = (terminal.above + y + 1).min(self.buffer.rows());
        let col = match y < terminal.laid {
            true => {
                let cells = terminal.vt.row(y);
                let before = &cells[..x.min(cells.len())];
                let mut text = String::new();
                let glyphs = history::glyphs(&terminal.vt, before);
                glyphs.iter().for_each(|glyph| glyph.push_to(&mut text));
                text.len()
            }
            false => 0,
        };
        self.stand_at(row, col);
    }
    /// The keys go to the program again.
    pub fn resume_terminal(&mut self) -> bool {
        let file = self.number;
        match self.phase() {
            Some(Phase::Rests) => {
                if let Some(terminal) = self.terminals.get_mut(&file) {
                    terminal.phase = Phase::Runs;
                }
                // Measured: the text stays until the program writes more.
                self.lay_screen(file);
                self.stand_at(1, 0);
                true
            }
            Some(Phase::Runs) => true,
            _ => false,
        }
    }

    /// See which programs in terminals ended. Returns whether one did.
    pub(crate) fn end_terminals(&mut self, out: &mut dyn Write) -> bool {
        if self.terminals.is_empty() {
            return false;
        }
        let over = |(file, terminal): (&usize, &Box<Terminal>)| {
            let job = terminal.job.as_ref()?;
            let channel = job.channel.borrow();
            let done = channel
                .as_ref()
                .is_none_or(|channel| channel.state.borrow().done);
            let ended = job.ended.get().is_some();
            (ended && done && !terminal.is_over()).then_some(*file)
        };
        let over: Vec<_> = self.terminals.iter().filter_map(over).collect();
        for &file in &over {
            self.end_terminal(file, out);
        }
        !over.is_empty()
    }
    fn end_terminal(&mut self, file: usize, out: &mut dyn Write) {
        let rests = self.phase_of(file) == Some(Phase::Rests);
        self.lay_screen(file);
        let (ticks, last) = self.settle_buffer(file);
        let Some(terminal) = self.terminals.get_mut(&file) else {
            return;
        };
        terminal.phase = Phase::Over;
        terminal.rested = rests;
        terminal.title.clear();
        terminal.ticks = ticks;
        let finish = terminal.finish.clone();
        if !rests {
            // Measured: the cursor goes to the start of the last line.
            let shown = self.windows_now(out).unwrap_or_default();
            if file == self.number {
                self.stand_at(last, 0);
            }
            let own = |shape: &&Shape| shape.file == file && !shape.current;
            for shape in shown.iter().filter(own) {
                let _ = self.in_window_do(shape, out, |editor, _| {
                    editor.stand_at(last, 0);
                    Ok(())
                });
            }
        }
        let result = self.unlocked_do(|editor| {
            editor.apart_from_all(|editor| editor.finish_terminal(file, finish, out))
        });
        if let Err(error) = result {
            let _ = self.report(error, out);
        }
    }
    /// Do what term_finish says.
    fn finish_terminal(&mut self, file: usize, finish: Finish, out: &mut dyn Write) -> Result<()> {
        match finish {
            Finish::Stay => Ok(()),
            Finish::Close => self.close_terminal(file, out),
            Finish::Open(command) => {
                let shown = self.windows_now(out)?;
                if shown.iter().any(|shape| shape.file == file) {
                    return Ok(());
                }
                let number = file.to_string();
                let command = command.unwrap_or_else(|| b"botright sbuf %d".to_vec());
                let at = command.windows(2).position(|part| part == b"%d");
                let command = match at {
                    Some(at) => [&command[..at], number.as_bytes(), &command[at + 2..]].concat(),
                    None => command,
                };
                self.run_line(&command, out)
            }
        }
    }
    /// Close the windows of a terminal whose program ended, and forget it.
    fn close_terminal(&mut self, file: usize, out: &mut dyn Write) -> Result<()> {
        let shown = self.windows_now(out)?;
        let there = |shape: &Shape| shape.file == file;
        if shown.iter().all(there) && !shown.is_empty() {
            // Measured: the editor ends with its last window.
            return self.run_line(b"quit", out);
        }
        self.delete_buffers(Deletion::Wipe, true, Some((file, file)), b"", out)?;
        self.note.clear();
        Ok(())
    }
    /// End the programs whose text went away, and let texts that were changed after the end of
    /// their program be like all others.
    pub fn settle_terminals(&mut self) {
        if self.terminals.is_empty() {
            return;
        }
        let files: Vec<_> = self.terminals.keys().copied().collect();
        for file in files {
            let Some(ticks) = self.buffer_of(file).map(|buffer| buffer.ticks()) else {
                self.drop_terminal(file);
                self.drop_file(file, Deletion::Wipe);
                continue;
            };
            let changed = |terminal: &Box<Terminal>| {
                terminal.is_over() && terminal.dump.is_none() && terminal.ticks != ticks
            };
            if self.terminals.get(&file).is_some_and(changed) {
                self.terminals.remove(&file);
                let plain = |editor: &mut Self| {
                    editor.set_text_here("buftype", Vec::new());
                    editor.buffer.unsaved();
                };
                match file == self.number {
                    true => plain(self),
                    false => drop(self.within(file, plain)),
                }
            }
        }
    }
    /// End the program of a terminal, and forget the terminal.
    pub(crate) fn drop_terminal(&mut self, file: usize) {
        if let Some(terminal) = self.terminals.remove(&file) {
            if !terminal.is_over() {
                if let Some(job) = &terminal.job {
                    job.signal(bu_sys::signal::SIGKILL);
                    let channel = job.channel.borrow().clone();
                    if let Some(channel) = channel {
                        channel.state.borrow_mut().close();
                    }
                }
            }
        }
    }
    /// See to it that no program loses its text: fail, or end it where that is wanted.
    pub(crate) fn part_from_program(&mut self, file: usize, force: bool) -> Result<()> {
        if self.runs_in(file) {
            if !force && !self.asks_to_end(file)? {
                return Err(RUNS);
            }
            if let Some(terminal) = self.terminals.get_mut(&file) {
                if let Some(job) = &terminal.job {
                    job.signal(bu_sys::signal::SIGKILL);
                }
                terminal.phase = Phase::Over;
            }
            self.settle_buffer(file);
        }
        Ok(())
    }
    /// The text of a terminal is one that nobody has to save any more.
    fn settle_buffer(&mut self, file: usize) -> (u64, usize) {
        let settled = self.buffer_of(file).map(|buffer| {
            buffer.busy = false;
            buffer.saved();
            (buffer.ticks(), buffer.rows())
        });
        settled.unwrap_or_default()
    }
    /// See to it that no program is lost before the editor ends: those that say how they can be
    /// ended are, and any other one keeps the editor here.
    pub(crate) fn end_running(&mut self, out: &mut dyn Write) -> Result<()> {
        let running = |(file, terminal): (&usize, &Box<Terminal>)| {
            let job = terminal.job.clone().filter(|_| !terminal.is_over())?;
            Some((*file, job, terminal.kill.clone()))
        };
        let all: Vec<_> = self.terminals.iter().filter_map(running).collect();
        for (file, job, kill) in all {
            if kill.is_empty() && !self.asks_to_end(file)? {
                return Err(RUNS);
            }
            let kill = if kill.is_empty() {
                b"kill".to_vec()
            } else {
                kill
            };
            let signal = super::jobs::signal_of(&kill).ok_or(RUNS)?;
            job.signal(signal);
            let start = std::time::Instant::now();
            while job.status() == "run" && start.elapsed() < PATIENCE && job.pid != 0 {
                self.rest_with_jobs(Duration::from_millis(10), out);
            }
            if job.status() == "run" && job.pid != 0 {
                return Err(RUNS);
            }
            self.settle_buffer(file);
        }
        Ok(())
    }
    /// Do what a program asks for: terminal.txt, terminal-api. Measured: what is wrong is not
    /// answered.
    fn obey_program(&mut self, file: usize, message: &[u8], out: &mut dyn Write) {
        let Ok(Value::List(list)) = super::json::decoded(message, false) else {
            return;
        };
        let items = list.items.borrow().clone();
        let text = |at: usize| match items.get(at) {
            Some(Value::Text(text)) => Some(text.clone()),
            _ => None,
        };
        let Some(name) = text(0) else { return };
        let result = self.unlocked_do(|editor| {
            editor.apart_from_all(|editor| match &name[..] {
                b"call" => {
                    let api = editor.terminals.get(&file).map(|t| t.api.clone());
                    let (Some(function), Some(given)) = (text(1), items.get(2)) else {
                        return Ok(());
                    };
                    let api = api.unwrap_or_default();
                    if api.is_empty() || !function.starts_with(&api) {
                        return Ok(());
                    }
                    let given = vec![Value::Number(file as i64), given.clone()];
                    let function = Value::Text(function);
                    editor.call_value(&function, given, out).map(drop)
                }
                b"drop" => {
                    let Some(wanted) = items.get(1).and_then(|name| name.text().ok()) else {
                        return Ok(());
                    };
                    let mut command = b"drop ".to_vec();
                    if let Some(Value::Dict(options)) = items.get(2) {
                        command.extend(options_for(&options.items.borrow()));
                    }
                    command.extend(Self::escaped(&wanted));
                    editor.run_line(&command, out)
                }
                _ => Ok(()),
            })
        });
        if let Err(error) = result {
            let _ = self.report(error, out);
        }
    }
    fn run_line(&mut self, line: &[u8], out: &mut dyn Write) -> Result<()> {
        let mut nothing = std::io::empty();
        self.execute_text(line, &mut super::Input::typed(&mut nothing), out)
    }
    /// What is drawn below the program's own looks: the group for terminals, or its own one.
    pub fn ground_of(&self, file: usize) -> Option<super::colors::Look> {
        let terminal = self.terminals.get(&file)?;
        Some(self.colors.named(match &terminal.group[..] {
            b"" => b"Terminal",
            group => group,
        }))
    }
}

/// The arguments with ++ that a program gives with the name of a file.
fn options_for(options: &std::collections::BTreeMap<Vec<u8>, Value>) -> Vec<u8> {
    let mut all = Vec::new();
    for (key, value) in options {
        let Ok(value) = value.text() else { continue };
        let plain = value
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(b));
        if !plain {
            continue;
        }
        match &key[..] {
            b"ff" | b"fileformat" => all.extend([&b"++ff="[..], &value, b" "].concat()),
            b"enc" | b"encoding" => all.extend([&b"++enc="[..], &value, b" "].concat()),
            b"bad" => all.extend([&b"++bad="[..], &value, b" "].concat()),
            b"bin" | b"binary" => all.extend(b"++bin "),
            b"nobin" | b"nobinary" => all.extend(b"++nobin "),
            _ => {}
        }
    }
    all
}

/// Measured: the colors that a terminal has of its own.
const PALETTE: [u32; 16] = [
    0x000000, 0xe00000, 0x00e000, 0xe0e000, 0x0000e0, 0xe000e0, 0x00e0e0, 0xe0e0e0, 0x808080,
    0xff4040, 0x40ff40, 0xffff40, 0x4040ff, 0xff40ff, 0x40ffff, 0xffffff,
];
/// The value of a color, if it is not the one that the terminal has anyway.
pub(crate) fn value_of(color: Colour, own: &[u32; 16]) -> Option<u32> {
    match color {
        Colour::Basic(n) | Colour::Indexed(n @ 0..=15) => own.get(usize::from(n)).copied(),
        color => color.value(),
    }
}
