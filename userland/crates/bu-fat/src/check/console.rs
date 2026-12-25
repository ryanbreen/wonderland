//! What the check says, and the questions that it asks.
use crate::volume::fail;
use bu_screen::{Event, InputMode, Terminal};
use std::{
    io::{self, BufRead, Result, Write},
    os::fd::AsFd,
    time::Duration,
};

pub struct Console {
    out: Box<dyn Write>,
    input: Box<dyn BufRead>,
    /// The answers come from a terminal, where one key is an answer.
    is_terminal: bool,
    /// Ask, rather than do what is safe.
    pub is_interactive: bool,
    /// Each repair is written at once, so that quitting does not take it back.
    pub is_immediate: bool,
}

/// The end of a check whose answer was to quit. It is no failure.
#[derive(Debug)]
pub struct Quit;
impl std::fmt::Display for Quit {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
}
impl std::error::Error for Quit {}

const QUIT: [&str; 2] = ["Quit now", "Continue"];

impl Console {
    pub fn new(is_interactive: bool, is_immediate: bool) -> Self {
        Self {
            out: Box::new(io::stdout().lock()),
            input: Box::new(io::stdin().lock()),
            is_terminal: bu_sys::isatty(io::stdin().as_fd()),
            is_interactive,
            is_immediate,
        }
    }
    /// The same, but the text goes elsewhere, and the answers are there already.
    #[cfg(test)]
    pub fn to(out: Box<dyn Write>, answers: &str) -> Self {
        Self {
            out,
            input: Box::new(io::Cursor::new(answers.to_string())),
            is_terminal: false,
            is_interactive: !answers.is_empty(),
            is_immediate: false,
        }
    }
    pub fn say(&mut self, text: &str) -> Result<()> {
        writeln!(self.out, "{text}")
    }
    pub fn out(&mut self) -> &mut Box<dyn Write> {
        &mut self.out
    }

    /// The answer to a question, counted from 1: from the user, or else the
    /// one that `auto` announces.
    pub fn ask(&mut self, auto: (&str, usize), choices: &[&str]) -> Result<usize> {
        if self.is_interactive {
            return self.menu(choices);
        }
        self.say(auto.0)?;
        Ok(auto.1)
    }

    /// Ask, even if the check decides everything else by itself.
    pub fn menu(&mut self, choices: &[&str]) -> Result<usize> {
        self.list(choices)?;
        loop {
            match self.key(choices.len(), "?q")? {
                b'?' => {
                    self.list(choices)?;
                    self.say("?) List all choices\nq) Quit fsck")?;
                }
                b'q' => self.quit()?,
                n => return Ok(usize::from(n - b'0')),
            }
        }
    }
    fn list(&mut self, choices: &[&str]) -> Result<()> {
        for (i, choice) in choices.iter().enumerate() {
            writeln!(self.out, "{}) {choice}", i + 1)?;
        }
        Ok(())
    }
    /// Prompt until one of the numbers or of the other keys comes.
    fn key(&mut self, choices: usize, others: &str) -> Result<u8> {
        let numbers: String = ('1'..='9').take(choices).collect();
        loop {
            write!(self.out, "[{numbers}{others}]? ")?;
            self.out.flush()?;
            // The end of the line of the last answer.
            let mut key = self.byte()?;
            while key == b'\n' {
                key = self.byte()?;
            }
            writeln!(self.out, "{}", char::from(key).escape_default())?;
            if numbers.bytes().chain(others.bytes()).any(|b| b == key) {
                return Ok(key);
            }
        }
    }
    fn quit(&mut self) -> Result<()> {
        self.say(if self.is_immediate {
            "fsck is running in immediate write mode. All changes so far have\n\
             already been written and can not be undone now. If you choose to\n\
             quit now, these changes will stay in place."
        } else {
            "No changes have been written to the filesystem yet. If you choose\n\
             to quit, it will be left in the same state it was in before you\n\
             started this program."
        })?;
        self.list(&QUIT)?;
        loop {
            match self.key(QUIT.len(), "?")? {
                b'?' => self.list(&QUIT)?,
                b'1' => return Err(io::Error::other(Quit)),
                _ => return Ok(()),
            }
        }
    }
    fn byte(&mut self) -> Result<u8> {
        if self.is_terminal {
            return press()?.ok_or_else(ended);
        }
        let byte = self.input.fill_buf()?.first().copied().ok_or_else(ended)?;
        self.input.consume(1);
        Ok(byte)
    }
    /// A line of text, without its end.
    pub fn line(&mut self, prompt: &str) -> Result<Vec<u8>> {
        write!(self.out, "{prompt}")?;
        self.out.flush()?;
        let mut line = Vec::new();
        if self.input.read_until(b'\n', &mut line)? == 0 {
            return Err(ended());
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        Ok(line)
    }
}

/// The input ended before the answer: nothing more is changed.
fn ended() -> io::Error {
    fail(1, "")
}

/// The next key of the terminal, which has its settings back before it is used.
fn press() -> Result<Option<u8>> {
    let mut terminal = Terminal::open_input(InputMode::Prompt)?;
    loop {
        match terminal.wait(Duration::MAX)? {
            Event::Key(key) => return Ok(Some(key)),
            Event::Eof => return Ok(None),
            Event::Suspend => terminal.suspend()?,
            Event::Resize | Event::Timeout => {}
            Event::Signal(signal) => {
                drop(terminal);
                bu_sys::process::kill(std::process::id() as i32, signal)?;
                return Ok(None);
            }
        }
    }
}
