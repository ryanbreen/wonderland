//! Byte-oriented line editing for ed, ex and the visual editor.
//! Commands and addresses follow POSIX.1-2024 ed/ex. GNU ed(1) and the
//! Linux captures in the command suites specify the extra switches.
#![forbid(unsafe_code)]
mod address;
mod buffer;
pub mod classes;
mod columns;
pub mod command_line;
mod commands;
pub mod display;
mod extended;
mod file;
mod files;
mod interrupt;
mod maps;
mod messages;
mod more;
pub mod pattern;
mod recovery;
mod replace;
mod settings;
mod startup;
mod substitute;
#[cfg(test)]
mod tests;

use bu_bytes::{ByteSlice, Charset, Unit};
use bu_screen::{InputMode, Terminal};
use bu_sys::signal::{SIGHUP, SIGINT, SIGTERM};
pub use buffer::{Buffer, RegisterShape};
pub use columns::Columns;
pub use commands::is_substitution;
pub use interrupt::{begin_work, end_work, interrupted};
pub use maps::{Mapping, Typist, SPECIAL};
pub use pattern::Pattern;
pub use settings::ListChars;
use std::{
    borrow::Cow,
    collections::VecDeque,
    io::{self, BufRead, BufReader, IsTerminal, Write},
    rc::Rc,
};

type Result<T> = std::result::Result<T, &'static str>;
pub const ADDRESS: &str = "Invalid address";
const MODIFIED: &str = "Warning: buffer modified";
pub const FILTER_FAILED: &str = "Filter failed";
const WRITE: &str = "Write error";
const UNOPENED: &str = "Cannot open input file";
const UNREADABLE: &str = "Cannot read input file";
const FOLDER: &str = "Is a directory";
const UNKNOWN: &str = "Unknown command";
const NO_MATCH: &str = "No match";

/// Vim shows U+0080 to U+009F, and a byte that is no character, as <9b>. A terminal could
/// take them for the start of a control sequence.
pub fn coded(unit: Unit) -> Option<String> {
    let code = match unit {
        Unit::Invalid(b) => u32::from(b),
        Unit::Scalar(c @ '\u{80}'..='\u{9f}') => u32::from(c),
        Unit::Scalar(_) => return None,
    };
    Some(format!("<{code:02x}>"))
}

/// Text or a name as ex writes it: on a terminal without control characters.
fn seen(text: &[u8]) -> Cow<'_, [u8]> {
    if !io::stdout().is_terminal() {
        return text.into();
    }
    without_controls(text).into()
}
fn without_controls(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for (i, unit) in text.unit_indices() {
        match (coded(unit), text[i]) {
            (Some(code), _) => out.extend(code.bytes()),
            (_, b) if b.is_ascii_control() && b != b'\t' && b != b'\n' => {
                out.extend([b'^', b ^ 0x40]);
            }
            _ => out.extend_from_slice(&text[i..i + unit.width()]),
        }
    }
    out
}

#[derive(Default)]
pub struct Options {
    /// The startup file to use, or NONE.
    pub startup: Option<std::ffi::OsString>,
    /// The command's release, for the ex version command.
    pub version: &'static str,
    pub ex: bool,
    /// GNU ed toggles the last change and shares one cut/yank buffer.
    /// The engine normally retains multiple changes and a separate yank.
    pub ed_compat: bool,
    pub extended: bool,
    pub traditional: bool,
    pub quiet: bool,
    pub loose: bool,
    pub script: bool,
    pub restricted: bool,
    pub strip_cr: bool,
    pub unsafe_names: bool,
    pub verbose: bool,
    pub readonly: bool,
    pub prompt: Option<Vec<u8>>,
    pub window: Option<usize>,
    pub initial_address: Option<Vec<u8>>,
    /// The characters of patterns and replacements.
    pub charset: Charset,
}

#[derive(Default)]
pub struct Editor {
    pub buffer: Buffer,
    terminal: Option<Rc<Terminal>>,
    options: Options,
    name: Vec<u8>,
    alternate: Vec<u8>,
    arguments: Vec<Vec<u8>>,
    index: usize,
    settings: settings::Settings,
    recovery: recovery::Recovery,
    maps: maps::Maps,
    /// What types the keys of :normal.
    pub typist: Option<Box<dyn Typist>>,
    /// Whether the last command left the cursor where it goes, whether it went to a line,
    /// where an undo by number went, and whether the text is another file's.
    pub typed: bool,
    pub moved: bool,
    pub loaded: bool,
    pub went: Option<(usize, Option<usize>)>,
    /// How many startup files are being read inside each other, while there are any.
    starting: Option<usize>,
    /// What :messages shows.
    pub messages: Vec<Vec<u8>>,
    last_macro: Option<u8>,
    recovering: bool,
    open_mode: bool,
    renamed: bool,
    /// What the text of a file that cannot be written was, until it changes.
    read_only: Option<u64>,
    /// The file of that name when it was read or written last.
    disk: files::Disk,
    last_pattern: Vec<u8>,
    /// The last pattern in the form that searches, with what it was made from.
    compiled: Option<(Made, Rc<Pattern>)>,
    /// A screen editor's column, and the text that it has selected.
    pub cursor: usize,
    pub area: Option<pattern::Area>,
    last_sub: Option<substitute::Substitution>,
    /// Whether the screen asks before each change of a substitution that wants it, and the
    /// one that waits for an answer.
    pub ask: bool,
    asking: Option<replace::Asking>,
    /// What comes after a substitution that asks, and runs when it has its answers.
    later: VecDeque<commands::Later>,
    /// How many matches a command has substituted, and on how many lines.
    substituted: (usize, usize),
    last_shell: Vec<u8>,
    last_command: Vec<u8>,
    /// What a screen editor inserted last, for the list of the registers.
    pub last_insertion: Vec<u8>,
    /// What the last error was about.
    detail: Vec<u8>,
    /// What the last command did, when it did it to more lines than the option report says.
    note: String,
    /// Whether the last command does not say how many lines came or went.
    quiet: bool,
    /// Whether the last command printed a line.
    shown: bool,
    last_error: Option<&'static str>,
    prompt: bool,
    numbered: bool,
    ignore_case: bool,
    in_global: bool,
    toggle: bool,
    warned: bool,
    depth: usize,
    quit: bool,
    visual: bool,
    failed: bool,
    /// Vim's script output: the input bytes as the session consumes them.
    record: Option<std::fs::File>,
    /// The input lines ed has read from a script, when standard input is a
    /// regular file.
    script_lines: Option<Rc<LineCount>>,
}

/// A pattern's text, whether case counts, and the options that change what it means.
type Made = (Vec<u8>, Option<bool>, [bool; 3]);

/// Lines consumed from a reader: the newlines, and one more for a last line
/// without one.
#[derive(Default)]
struct LineCount {
    newlines: std::cell::Cell<usize>,
    partial: std::cell::Cell<bool>,
}
impl LineCount {
    fn lines(&self) -> usize {
        self.newlines.get() + usize::from(self.partial.get())
    }
}

/// Count the lines the session consumes.
struct Counter<'a, R> {
    inner: R,
    count: &'a LineCount,
}
impl<R: BufRead> io::Read for Counter<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let n = available.len().min(buf.len());
        buf[..n].copy_from_slice(&available[..n]);
        self.consume(n);
        Ok(n)
    }
}
impl<R: BufRead> BufRead for Counter<'_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }
    fn consume(&mut self, amt: usize) {
        if let Ok(bytes) = self.inner.fill_buf() {
            let bytes = &bytes[..amt.min(bytes.len())];
            let newlines = bytes.iter().filter(|&&b| b == b'\n').count();
            self.count
                .newlines
                .set(self.count.newlines.get() + newlines);
            if let Some(&last) = bytes.last() {
                self.count.partial.set(last != b'\n');
            }
        }
        self.inner.consume(amt)
    }
}

/// Whether standard input is a regular file, which GNU ed reads as a script:
/// measured, it names the script line in explained errors.
fn stdin_is_regular() -> bool {
    use std::os::fd::AsFd;
    io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map(std::fs::File::from)
        .and_then(|f| f.metadata())
        .is_ok_and(|m| m.is_file())
}

/// Copy the bytes the session consumes to the script output. A failed write
/// to the script is dropped so that the edit goes on.
struct Recorder<'a, R> {
    inner: R,
    file: &'a std::fs::File,
}
impl<R: BufRead> io::Read for Recorder<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let n = available.len().min(buf.len());
        buf[..n].copy_from_slice(&available[..n]);
        self.consume(n);
        Ok(n)
    }
}
impl<R: BufRead> BufRead for Recorder<'_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }
    fn consume(&mut self, amt: usize) {
        if let Ok(bytes) = self.inner.fill_buf() {
            let _ = self.file.write_all(&bytes[..amt.min(bytes.len())]);
        }
        self.inner.consume(amt)
    }
}

fn read_line(input: &mut dyn BufRead) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    if input
        .read_until(b'\n', &mut line)
        .map_err(|_| "Read error")?
        == 0
    {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    Ok(Some(line))
}
fn command_line(input: &mut dyn BufRead) -> Result<Option<Vec<u8>>> {
    let Some(mut line) = read_line(input)? else {
        return Ok(None);
    };
    while line.iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 1 {
        line.pop();
        line.push(b'\n');
        line.extend(read_line(input)?.ok_or("Unexpected end of file")?);
    }
    Ok(Some(line))
}

impl Editor {
    pub fn new(options: Options) -> Self {
        Self {
            prompt: options.prompt.is_some(),
            options,
            ..Default::default()
        }
    }
    /// Append the bytes that line sessions read to `file` (vim's -w and -W).
    pub fn record_input(&mut self, file: std::fs::File) {
        self.record = Some(file);
    }
    fn diagnose(&mut self, error: &'static str, out: &mut dyn Write) -> Result<()> {
        self.failed = true;
        self.last_error = Some(error);
        if !self.options.ex {
            writeln!(out, "?").map_err(|_| WRITE)?;
            if self.options.verbose {
                if let Some(count) = &self.script_lines {
                    write!(out, "script, line {}: ", count.lines()).map_err(|_| WRITE)?
                }
                writeln!(out, "{error}").map_err(|_| WRITE)?
            }
        } else if !self.options.script {
            if self.flag("errorbells") {
                out.write_all(b"\x07").map_err(|_| WRITE)?;
            }
            let mut text = if self.flag("terse") {
                b"?".to_vec()
            } else {
                self.explain(error)
            };
            text.push(b'\n');
            out.write_all(&seen(&text)).map_err(|_| WRITE)?;
        }
        Ok(())
    }
    /// Execute one logical command, grouping the complete global list for undo.
    pub fn command(
        &mut self,
        line: &[u8],
        input: &mut dyn BufRead,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.grouped(|editor| editor.execute(line, input, out))
    }
    /// Run what is left of a command line whose substitution has its answers.
    pub fn go_on(&mut self, out: &mut dyn Write) -> Result<()> {
        let mut steps = std::mem::take(&mut self.later);
        self.grouped(|editor| {
            while let Some(step) = steps.pop_front() {
                editor.step(step, out)?;
                if editor.quit || editor.asking.is_some() {
                    break;
                }
            }
            if editor.asking.is_some() {
                editor.later.extend(steps);
            }
            Ok(())
        })
    }
    /// Whether a command line has more to run.
    pub fn has_more(&self) -> bool {
        !self.later.is_empty()
    }
    fn grouped(&mut self, run: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let before = self.buffer.len();
        self.note.clear();
        self.shown = false;
        let result = run(self);
        self.finish_line();
        let after = self.buffer.len();
        let changed = before.abs_diff(after);
        if self.options.ex && after == 0 && before > 0 && self.note.is_empty() {
            self.note = "--No lines in buffer--".to_owned();
        }
        let quiet = std::mem::take(&mut self.quiet);
        if self.note.is_empty() && !quiet && changed > self.num("report") {
            self.note = match (changed, after > before) {
                (1, true) => "1 more line".to_owned(),
                (1, false) => "1 line less".to_owned(),
                (n, true) => format!("{n} more lines"),
                (n, false) => format!("{n} fewer lines"),
            };
        }
        self.warned = matches!(result, Err(MODIFIED));
        result
    }
    /// Finish the change, unless more answers to a substitution can add to it. Measured:
    /// what the answers change in one line is a change of its own.
    fn finish_line(&mut self) {
        if self.asking.as_ref().is_some_and(|asking| asking.counted) {
            return;
        }
        if self.buffer.finish() {
            self.toggle = false
        }
        if self.asking.is_some() {
            self.buffer.place_there(true);
        }
    }
    /// Say what a command did to some lines, unless they are few.
    pub(crate) fn note(&mut self, lines: usize, what: &str) {
        if lines > self.num("report") {
            self.note = format!("{lines} line{} {what}", if lines == 1 { "" } else { "s" });
        }
    }
    /// What the last command did to many lines.
    pub fn take_note(&mut self) -> String {
        std::mem::take(&mut self.note)
    }
    pub fn numbered(&self) -> bool {
        self.numbered
    }
    pub fn readonly(&self) -> bool {
        self.options.readonly
    }
    /// Whether a command has failed.
    pub fn failed(&self) -> bool {
        self.failed
    }
    pub fn done(&self) -> bool {
        self.quit
    }
    pub fn take_visual(&mut self) -> bool {
        std::mem::take(&mut self.visual)
    }
    fn checkpoint(&self) -> Result<()> {
        if interrupted() {
            return Err("Interrupted");
        }
        Ok(())
    }
    pub fn run(&mut self, input: &mut dyn BufRead, out: &mut dyn Write) -> Result<()> {
        while !self.quit && !self.visual {
            self.checkpoint()?;
            if self.prompt {
                out.write_all(self.options.prompt.as_deref().unwrap_or(b"*"))
                    .map_err(|_| WRITE)?;
            }
            out.flush().map_err(|_| WRITE)?;
            let line = command_line(input)?;
            self.checkpoint()?;
            let Some(line) = line else {
                if !self.options.ex && self.buffer.modified() && !self.warned {
                    self.diagnose(MODIFIED, out)?;
                    return Err("Unexpected end of file");
                }
                if self.options.ex && self.buffer.modified() {
                    return Err("Unexpected end of file");
                }
                break;
            };
            let previous = self.buffer.revision();
            let result = self.command(&line, input, out);
            self.warn_read_only();
            if let Err(err) = result {
                self.checkpoint()?;
                self.diagnose(err, out)?;
                // A script in a file stops at its first error even under -l,
                // which then only keeps the exit status at 0. Commands from a
                // pipe go on (measured).
                if !self.options.ex && self.script_lines.is_some() {
                    return Err(err);
                }
            } else if self.options.ex && !self.options.script {
                let note = self.take_note();
                let filtered = note.ends_with("filtered");
                if previous != self.buffer.revision() && self.buffer.modified() {
                    // The edit goes on without a copy, and says so once.
                    if let Some(error) = self.keep_copy() {
                        let text = [error.as_bytes(), b"\n"].concat();
                        out.write_all(&text).map_err(|_| WRITE)?;
                    }
                    let row = self.buffer.current();
                    if self.flag("autoprint") && row != 0 && !filtered && !self.shown {
                        self.print(row, row, b'p', out)?;
                    }
                }
                // The line that a command leaves says more than how many it changed.
                if !self.shown && !note.is_empty() {
                    writeln!(out, "{note}").map_err(|_| WRITE)?;
                }
            }
        }
        Ok(())
    }
    /// Run a command-line editor. GNU ed(1) distinguishes command errors
    /// (1) from an unexpected end of input on a modified buffer (2).
    pub fn session(&mut self, file: Option<&[u8]>, initial: &[Vec<u8>]) -> u8 {
        let Ok(tty) = Terminal::open_input(InputMode::Line {
            catch_term: self.options.ex,
        }) else {
            return 1;
        };
        let tty = Rc::new(tty);
        self.terminal = Some(tty.clone());
        let mut reader = BufReader::new(tty.as_ref());
        let status = match self.record.take() {
            Some(record) => {
                let status = self.line_session(
                    file,
                    initial,
                    &mut Recorder {
                        inner: &mut reader,
                        file: &record,
                    },
                );
                self.record = Some(record);
                status
            }
            None if !self.options.ex && stdin_is_regular() => {
                let count = Rc::new(LineCount::default());
                self.script_lines = Some(count.clone());
                let mut input = Counter {
                    inner: &mut reader,
                    count: &count,
                };
                self.line_session(file, initial, &mut input)
            }
            None => self.line_session(file, initial, &mut reader),
        };
        // Release the signal actions before vi acquires the same terminal.
        self.terminal = None;
        status
    }
    fn line_session(
        &mut self,
        file: Option<&[u8]>,
        initial: &[Vec<u8>],
        input: &mut dyn BufRead,
    ) -> u8 {
        let mut out = io::stdout().lock();
        let mut refused = false;
        if let Some(name) = file {
            if let Err(err) = self.open(name, &mut out) {
                // Measured: GNU ed ends a script whose file it cannot open
                // with status 2, after the system error alone.
                if self.script_lines.is_some() {
                    return 2;
                }
                if self.options.ex {
                    return 1;
                }
                // Commands from a terminal or a pipe go on without the text, and a file
                // that cannot be opened does not count against the exit status.
                self.last_error = Some(err);
                if [UNOPENED, UNREADABLE].contains(&err) {
                    self.load(name, b"");
                }
                if err == UNREADABLE {
                    self.notice(name, false);
                }
                if err != UNOPENED {
                    refused = true;
                    if !self.options.quiet {
                        let _ = diagnostic(name, err);
                    }
                }
            }
        }
        if let Some(address) = self.options.initial_address.take() {
            let mut rest = address.as_slice();
            self.buffer.dot = if rest.starts_with(b"?") {
                1.min(self.buffer.len())
            } else {
                self.buffer.len()
            };
            match self.address(&mut rest) {
                Ok(Some(n)) if rest.is_empty() => self.buffer.dot = n,
                Ok(None) if address.is_empty() => {}
                _ => {
                    let _ = self.diagnose(ADDRESS, &mut out);
                    return 1;
                }
            }
        }
        for cmd in initial {
            if self.quit || interrupted() {
                break;
            }
            if let Err(err) = self.command(cmd, input, &mut out) {
                if interrupted() {
                    break;
                }
                if self.diagnose(err, &mut out).is_err() {
                    if self.options.ex && self.buffer.modified() {
                        let _ = self.preserve();
                    }
                    return 1;
                }
                if !self.options.ex && !self.options.loose {
                    return 1;
                }
            }
        }
        let result = loop {
            let result = self.run(input, &mut out);
            let Some(tty) = &self.terminal else {
                break result;
            };
            match tty.take_signal() {
                Some(SIGHUP | SIGTERM) => return self.hangup(&mut out),
                Some(SIGINT) => {
                    // POSIX ex exits for non-terminal input. In command mode
                    // discard the unfinished line, including any tty typeahead.
                    if self.options.ex && !io::stdin().is_terminal() {
                        return 1;
                    }
                    // A disconnect can race the interrupt. Preserve the
                    // buffer if the tty can no longer accept commands.
                    if tty.discard_input().is_err() {
                        return self.hangup(&mut out);
                    }
                    self.warned = false;
                    let message: &[u8] = if self.options.ex { b"\n" } else { b"\n?\n" };
                    if out.write_all(message).is_err() {
                        return self.hangup(&mut out);
                    }
                }
                _ => break result,
            }
        };
        if result.is_err() && self.options.ex && self.buffer.modified() {
            // The commands ended before the text was saved.
            let _ = self.preserve();
        }
        if out.flush().is_err() {
            return 1;
        }
        if self.script_lines.is_some() && self.options.loose {
            return 0;
        }
        if result == Err("Unexpected end of file") && !self.options.ex {
            return 2;
        }
        u8::from(refused || result.is_err() || self.failed && !self.options.loose)
    }
}

fn diagnostic(name: &[u8], error: &str) -> io::Result<()> {
    let mut err = io::stderr().lock();
    err.write_all(name)?;
    writeln!(err, ": {error}")
}
