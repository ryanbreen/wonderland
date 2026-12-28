//! What the user types: lines of commands, answers, and passwords.
use crate::typing::Typing;
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGINT, SIGQUIT},
    terminal::{lflag, TCSANOW},
};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, IsTerminal, Read, Write},
    os::fd::AsFd,
};

/// The error for the key that interrupts.
pub fn broken() -> io::Error {
    io::ErrorKind::Interrupted.into()
}

/// Tells whether the user has interrupted the program since it was made.
#[derive(Clone, Copy)]
pub struct Watch(u32);
impl Watch {
    pub fn new() -> Self {
        Self(caught(SIGINT))
    }
    pub fn check(self) -> io::Result<()> {
        if caught(SIGINT) == self.0 {
            Ok(())
        } else {
            Err(broken())
        }
    }
}

/// Read a line without its end. Nothing means the end of the input.
fn line(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let watch = Watch::new();
    let mut line = Vec::new();
    loop {
        watch.check()?;
        let bytes = match input.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if bytes.is_empty() {
            return Ok((!line.is_empty()).then_some(line));
        }
        let end = bytes.iter().position(|b| *b == b'\n');
        line.extend(&bytes[..end.unwrap_or(bytes.len())]);
        let used = end.map_or(bytes.len(), |at| at + 1);
        input.consume(used);
        if end.is_some() {
            return Ok(Some(line));
        }
    }
}

pub struct Input {
    file: BufReader<File>,
    pub terminal: bool,
    /// No more lines come, also when a terminal has more after its key for the
    /// end.
    ended: bool,
    /// The editor of the commands, if both sides are a terminal.
    editor: Option<Typing>,
}
impl Input {
    pub fn new() -> io::Result<Self> {
        let stdin = io::stdin();
        Ok(Self {
            terminal: stdin.is_terminal(),
            ended: false,
            editor: None,
            file: BufReader::new(File::from(stdin.as_fd().try_clone_to_owned()?)),
        })
    }
    pub fn line(&mut self) -> io::Result<Option<Vec<u8>>> {
        let next = if self.ended {
            None
        } else {
            line(&mut self.file)?
        };
        self.ended = next.is_none();
        Ok(next)
    }
    /// Let the user edit the commands, if the terminal can move its cursor.
    pub fn edit(&mut self) -> io::Result<()> {
        let plain = std::env::var_os("TERM").is_none_or(|name| name == "dumb");
        if self.terminal && !plain && io::stdout().is_terminal() {
            self.editor = Some(Typing::new()?);
        }
        Ok(())
    }
    /// Whether the user edits the commands. Then the editor ends the last line too.
    pub fn edits(&self) -> bool {
        self.editor.is_some()
    }
    /// Ask for a command.
    pub fn command(&mut self, prompt: &[u8]) -> io::Result<Option<Vec<u8>>> {
        match &mut self.editor {
            Some(editor) if !self.ended => {
                bu_sys::stdout().flush()?;
                let next = editor.line(prompt)?;
                self.ended = next.is_none();
                Ok(next)
            }
            _ => self.ask(prompt),
        }
    }
    /// Ask for a line on standard output. After an interruption, the next text
    /// goes to a new line.
    pub fn ask(&mut self, prompt: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let mut out = bu_sys::stdout();
        out.write_all(prompt)?;
        out.flush()?;
        let answer = self.line();
        if matches!(&answer, Err(e) if e.kind() == io::ErrorKind::Interrupted) {
            writeln!(out)?;
        }
        answer
    }
    /// Ask for a line that does not show, at the terminal if there is one.
    pub fn password(&mut self, prompt: &str) -> io::Result<Vec<u8>> {
        let Ok(mut tty) = File::options().read(true).write(true).open("/dev/tty") else {
            bu_sys::messages().write_all(prompt.as_bytes())?;
            return Ok(self.line()?.unwrap_or_default());
        };
        // This key would end the program and leave the terminal quiet.
        let mut key = Sigaction::default();
        sigaction(SIGQUIT, Some(&Sigaction::ignore()), Some(&mut key))?;
        let answer = hidden(&mut tty, prompt);
        sigaction(SIGQUIT, Some(&key), None)?;
        Ok(answer?.unwrap_or_default())
    }
}
fn hidden(tty: &mut File, prompt: &str) -> io::Result<Option<Vec<u8>>> {
    let old = bu_sys::terminal_attributes(tty.as_fd())?;
    let mut quiet = old;
    quiet.c_lflag &= !lflag::ECHO;
    bu_sys::set_terminal_attributes(tty.as_fd(), TCSANOW, &quiet)?;
    let answer = tty
        .write_all(prompt.as_bytes())
        .and_then(|()| line(&mut BufReader::new(&*tty)));
    bu_sys::set_terminal_attributes(tty.as_fd(), TCSANOW, &old)?;
    tty.write_all(b"\n")?;
    answer
}
/// For a transfer from standard input.
impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}
