//! Where messages go, and which of them -q and -nv leave.
use super::*;
use bu_sys::{
    handlers::caught,
    shell::{foreground_group, own_group},
    signal::{sigaction, Sigaction, SIG_IGN},
    Signal, SignalSet,
};
use std::{
    cell::{Cell, OnceCell, RefCell},

    io::IsTerminal,
    os::fd::AsFd,
};

/// How many lines of the terminal the next reader of the messages gets too.
const RECENT: usize = 24;

/// The file of -o or -a, or standard error.
#[derive(Default)]
pub(super) struct Log {
    file: Option<File>,
    chosen: Option<OsString>,
    /// Nothing is said, for requests that the original does not make.
    muted: Cell<bool>,
    /// What the messages say, for an archive.
    pub copy: Option<File>,
    /// The mask outside a message, and the signals that wait for one.
    held: Option<(SignalSet, SignalSet)>,
    /// Whether `wget-log` has the messages, and whether that stays so.
    away: Cell<bool>,
    gone: Cell<bool>,
    /// That file, or nothing if there cannot be one.
    refuge: OnceCell<Option<(File, String)>>,
    /// The last lines, for the other place, if standard error began as a
    /// terminal, which can be gone by then.
    recent: RefCell<Vec<u8>>,
    terminal: bool,
}
impl Log {
    pub fn mute(&self, on: bool) {
        self.muted.set(on);
    }
    /// From here on a terminal that goes away does not end the run. The signals
    /// wait for the next message, so that they interrupt no transfer.
    pub fn outlive_the_terminal(&mut self) -> io::Result<()> {
        let mut held = SignalSet::default();
        for signal in [Signal::HUP, Signal::USR1] {
            let mut old = Sigaction::default();
            sigaction(signal.number(), None, Some(&mut old))?;
            // nohup(1) asks for this too.
            if old.handler != SIG_IGN {
                sigaction(signal.number(), Some(&Sigaction::counted()), None)?;
                held.insert(signal);
            }
        }
        self.terminal = io::stderr().is_terminal();
        self.held = Some((held.block()?, held));
        Ok(())
    }
    /// The signal that says to leave the terminal, if one came.
    fn dismissed(&self) -> Option<&'static str> {
        let (usual, held) = self.held?;
        // One that waits comes in between the two.
        let _ = usual.restore().and_then(|()| held.block());
        let came = |signal: &Signal| caught(signal.number()) > 0;
        let signal = [Signal::HUP, Signal::USR1].into_iter().find(came)?;
        Some(signal.name())
    }
    /// Move the messages between standard error and `wget-log`. A job in the
    /// background does not write to the terminal it was started from.
    fn settle(&self) {
        if self.file.is_some() || self.gone.get() {
            return;
        }
        let signal = self.dismissed();
        let group = foreground_group(0);
        let away = signal.is_some() || group > 0 && group != own_group();
        self.gone.set(signal.is_some());
        if self.away.replace(away) == away {
            return;
        }
        // Nobody may be there to read this.
        let say = |text: Message| io::stderr().lock().write_all(&text);
        if away {
            let reason = signal.map_or(Message::default(), |name| tr!("%s received.\n", name));
            let _ = say(text!("\n%s", reason));
        }
        let refuge = self.refuge.get_or_init(|| {
            let refused = |e| say(tr!("%s, so the log stays here.\n", e));
            numbered().map_err(refused).ok()
        });
        let Some((_, name)) = refuge else {
            return;
        };
        if away {
            let name = bu_quote::marked(OsStr::new(name));
            let _ = say(tr!("Redirecting output to %s.\n", name));
        }
        if self.terminal {
            let _ = self.put(&self.recent.borrow());
        }
    }
    fn put(&self, text: &[u8]) -> io::Result<()> {

        let refuge = || Some(&self.refuge.get()?.as_ref()?.0);
        let away = self.away.get().then(refuge).flatten();
        match self.file.as_ref().or(away) {
            Some(mut file) => file.write_all(text),
            None => io::stderr().lock().write_all(text),
        }
    }
    /// Keep the last lines, but not the rows that a bar draws again and again.
    fn remember(&self, text: &[u8]) {
        if !self.terminal || text.starts_with(b"\r") {
            return;
        }
        let mut recent = self.recent.borrow_mut();
        recent.extend_from_slice(text);
        let ends = (1..=recent.len()).rev().filter(|&at| recent[at - 1] == b'\n');
        if let Some(start) = ends.skip(1).nth(RECENT - 1) {
            recent.drain(..start);
        }
    }
    /// The columns of the terminal that the messages go to.
    pub fn columns(&self) -> Option<u16> {
        let columns = match &self.file {
            Some(file) => bu_sys::terminal_columns(file.as_fd()),
            None => bu_sys::terminal_columns(io::stderr().as_fd()),
        };
        columns.map(|n| if n == 0 { 80 } else { n })
    }
}
/// Create `wget-log`, or the first name with a number that is free.
fn numbered() -> io::Result<(File, String)> {
    let mut name = "wget-log".to_owned();
    for index in 1u32.. {
        // A link of that name does not get to say where the log goes.
        match OpenOptions::new().write(true).create_new(true).open(&name) {
            Ok(file) => return Ok((file, name)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                name = format!("wget-log.{index}");
            }
            Err(e) => {
                return Err(io::Error::new(e.kind(), text!("%s: %s", seen(name), e)));
            }
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}
/// Text of a server without anything that a terminal obeys.
pub(super) fn plain(text: &[u8]) -> String {
    String::from_utf8_lossy(&bu_quote::shown(text, true)).into_owned()
}
/// A part of a message that is no name in quotation marks: what a server, a file, or the user says,
/// and a time, a size, or a speed in the letters of `clock`, `human`, and `speed`.
pub(super) fn seen(text: impl AsRef<[u8]>) -> Message {
    // The original writes it as it is. `Options::always`, by which all that a server says comes
    // out, puts the control characters in octal.
    raw(&*String::from_utf8_lossy(text.as_ref()))
}
/// The same for a message, which has rows and columns of its own.
pub(super) fn harmless(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut left = text;
    while let Some(at) = left.find(|c: char| c.is_control() && !matches!(c, '\n' | '\t')) {
        let (before, rest) = left.split_at(at);
        out += before;
        let size = rest.chars().next().map_or(0, char::len_utf8);
        // The end of a row in what a server says.
        out += &match rest.starts_with("\r\n") {
            true => "\r".into(),
            false => plain(rest[..size].as_bytes()),
        };
        left = &rest[size..];
    }
    out + left
}

impl Options {
    /// Every message ends up here, and what a server has in it cannot move the
    /// cursor or rewrite the screen.
    pub fn always(&self, text: impl Say) {
        let plain = |text: &[u8], out: &mut Vec<u8>| {
            out.extend_from_slice(harmless(&String::from_utf8_lossy(text)).as_bytes());
        };
        self.draw(&text.said().with_plain(plain))
    }
    /// The same for a bar, which rewrites its own row. A reader of the log that
    /// goes away ends the program, and a full disk under the log does not.
    pub fn draw(&self, text: &[u8]) {
        if self.log.muted.get() {
            return;
        }
        if let Some(mut copy) = self.log.copy.as_ref() {
            let _ = copy.write_all(text);
        }
        if !self.quiet {
            self.log.settle();
            self.log.remember(text);
        }
        if self
            .log
            .put(text)
            .is_err_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
        {
            std::process::exit(1)
        }
    }
    /// What only a run without -q and -nv says.
    pub fn say(&self, text: impl Say) {
        if !self.quiet && !self.terse {
            self.always(text)
        }
    }
    /// What only -q hides.
    pub fn note(&self, text: impl Say) {
        if !self.quiet {
            self.always(text)
        }
    }
    /// What -d adds, also to -q.
    pub fn trace(&self, text: impl Say) {
        if self.debug {
            self.always(text)
        }
    }
    /// What -nv says in place of the rest.
    pub fn brief(&self, text: impl Say) {
        if !self.quiet && self.terse {
            self.always(text)
        }
    }
    pub fn columns(&self) -> Option<u16> {
        self.log.columns()
    }
    /// Say that HTTP has no patterns for a URL that looks like one.
    pub fn patterns(&self, url: &Url) {
        let pattern = url.path().iter().any(|b| b"*[]".contains(b));
        if pattern && !self.no_glob && !url.scheme.is_ftp() {
            self.say(tr!("Warning: wildcards not supported in HTTP.\n"));
        }
    }
    /// The first line about a request.
    pub fn head(&self, url: &Url, tries: u64) {
        let turn = match tries {
            0 | 1 => Message::default(),
            _ => tr!("(try:%2d)", tries) + "  ",
        };
        self.say(text!("--%s--  %s%s\n", seen(clock()), turn, seen(show(url))));
    }
    /// The file that -b takes for the log on its own.
    pub fn chosen(&self) -> Option<&OsStr> {
        self.log.chosen.as_deref()
    }
    /// Open the file that -o or -a names, or `wget-log` for -b.
    pub fn open_log(&mut self) -> Result<()> {
        if self.log_name.is_none() && self.background && !self.quiet {
            let (file, name) = numbered()?;
            self.log.file = Some(file);
            self.log.chosen = Some(name.into());
        }
        let Some((name, append)) = self.log_name.clone() else {
            return Ok(());
        };
        self.log.file = Some(if name == "-" {
            io::stdout().as_fd().try_clone_to_owned()?.into()
        } else {
            OpenOptions::new()
                .create(true)
                .write(true)
                .append(append)
                .truncate(!append)
                .open(&name)
                .map_err(|e| io::Error::new(e.kind(), text!("%s: %s", seen(name.as_bytes()), e)))?
        });
        Ok(())
    }
}
