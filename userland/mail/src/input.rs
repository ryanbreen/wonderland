//! What the user types: lines, the ends of the input, and the keys that interrupt.
use crate::text::harmless;
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGTERM},
    terminal::{cc, lflag, TCSADRAIN},
    Termios,
};
use std::{
    io::{self, IsTerminal},
    os::fd::AsFd,
};

pub enum Typed {
    Line(Vec<u8>),
    End,
    Interrupt,
    /// The terminal is gone, or somebody ends the program.
    Hangup,
}
/// What signals did before.
pub type Signals = Vec<(i32, Sigaction)>;

pub struct Input {
    pub is_terminal: bool,
    /// Someone types, or `-I` says so: there are prompts, and escapes in a letter.
    pub is_interactive: bool,
    buffer: Vec<u8>,
    /// The interrupts that were answered.
    seen: u32,
}
impl Input {
    pub fn new(is_interactive: bool) -> io::Result<Self> {
        let is_terminal = io::stdin().is_terminal();
        let is_interactive = is_interactive || is_terminal;
        let mut input = Self { is_terminal, is_interactive, buffer: Vec::new(), seen: 0 };
        // When nobody types, signals end the program until it has a letter.
        if is_interactive {
            input.catch()?;
        }
        Ok(input)
    }
    /// From now on a signal ends a read, and not the program.
    pub fn catch(&mut self) -> io::Result<Signals> {
        let mut before = Signals::new();
        for number in [SIGINT, SIGHUP, SIGTERM] {
            let mut old = Sigaction::default();
            // Without SA_RESTART a read ends.
            sigaction(number, Some(&Sigaction::counted()), Some(&mut old))?;
            // nohup and a shell's background jobs come with these ignored, and stay so.
            if old.handler == bu_sys::signal::SIG_IGN {
                sigaction(number, Some(&old), None)?;
            }
            before.push((number, old));
        }
        Ok(before)
    }
    pub fn release(&mut self, before: Signals) {
        for (number, old) in before {
            let _ = sigaction(number, Some(&old), None);
        }
    }
    /// Whether an interrupt came since the last question.
    pub fn is_interrupted(&mut self) -> bool {
        let now = caught(SIGINT);
        std::mem::replace(&mut self.seen, now) != now
    }
    fn is_over() -> bool {
        caught(SIGHUP) + caught(SIGTERM) > 0
    }
    fn signal(&mut self) -> Option<Typed> {
        if Self::is_over() {
            return Some(Typed::Hangup);
        }
        self.is_interrupted().then_some(Typed::Interrupt)
    }
    /// Read more, or tell why there is no more.
    fn fill(&mut self) -> io::Result<Option<Typed>> {
        let mut bytes = [0; 4096];
        loop {
            // It can come while something else than a read goes on.
            if Self::is_over() {
                return Ok(Some(Typed::Hangup));
            }
            return match bu_sys::shell::read(0, &mut bytes) {
                Ok(0) => Ok(Some(Typed::End)),
                Ok(count) => {
                    self.buffer.extend_from_slice(&bytes[..count]);
                    Ok(None)
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => match self.signal() {
                    None => continue,
                    signal => Ok(signal),
                },
                // A terminal that somebody else has now, or that is gone.
                Err(_) if self.is_terminal => Ok(Some(Typed::Hangup)),
                Err(e) => Err(e),
            };
        }
    }
    /// The next line without its end.
    pub fn line(&mut self) -> io::Result<Typed> {
        let mut looked = 0;
        loop {
            if let Some(at) = self.buffer[looked..].iter().position(|c| *c == b'\n') {
                let mut line: Vec<u8> = self.buffer.drain(..=looked + at).collect();
                line.pop();
                return Ok(Typed::Line(line));
            }
            looked = self.buffer.len();
            match self.fill()? {
                None => (),
                Some(Typed::End) if !self.buffer.is_empty() => {
                    return Ok(Typed::Line(std::mem::take(&mut self.buffer)));
                }
                Some(other) => {
                    if !matches!(other, Typed::End) {
                        // The terminal drops the line as well.
                        self.buffer.clear();
                    }
                    return Ok(other);
                }
            }
        }
    }
    /// Read all that is left, and tell what ended it. `taken` has the text.
    pub fn rest(&mut self) -> io::Result<Typed> {
        loop {
            let end = self.fill()?;
            // One that came outside of a read counts as well.
            if let Some(signal) = self.signal() {
                return Ok(signal);
            }
            if let Some(end) = end {
                return Ok(end);
            }
        }
    }
    pub fn taken(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buffer)
    }
    /// Ask for a field of the header, whose value can be changed.
    pub fn field(&mut self, name: &str, value: &[u8]) -> io::Result<Typed> {
        let mut value = value.to_vec();
        if !self.is_terminal {
            return Ok(match self.line()? {
                Typed::Line(line) => {
                    value.extend(line);
                    Typed::Line(value)
                }
                other => other,
            });
        }
        let modes = Raw::new()?;
        show(&[name.as_bytes(), &value].concat());
        loop {
            if self.buffer.is_empty() {
                match self.fill()? {
                    None => (),
                    Some(Typed::End) => break,
                    Some(other) => return Ok(other),
                }
            }
            match self.buffer.remove(0) {
                b'\n' | b'\r' | 4 => break,
                8 | 127 => {
                    // A character is all of its bytes.
                    while value.pop().is_some_and(|c| c & 0xc0 == 0x80) {}
                    show(b"\r\x1b[K");
                    show(&[name.as_bytes(), &value].concat());
                }
                21 => {
                    value.clear();
                    show(b"\r\x1b[K");
                    show(name.as_bytes());
                }
                c if c.is_ascii_control() && c != b'\t' => (),
                c => {
                    value.push(c);
                    show_raw(&[c]);
                }
            }
        }
        // First the terminal, so that whoever sees the new line can type the next one.
        drop(modes);
        show_raw(b"\n");
        Ok(Typed::Line(value))
    }
}
/// The keys and the line that they make, without which nobody can type: if the terminal does
/// not take them, the next read says so.
fn show(text: &[u8]) {
    match text.strip_prefix(b"\r\x1b[K") {
        Some(_) => show_raw(text),
        None => show_raw(&harmless(text)),
    }
}
fn show_raw(text: &[u8]) {
    let mut out = bu_sys::stdout();
    let _ = io::Write::write_all(&mut out, text).and_then(|()| io::Write::flush(&mut out));
}

/// A terminal that gives each key at once, and shows none itself.
struct Raw(Termios);
impl Raw {
    fn new() -> io::Result<Self> {
        let input = io::stdin();
        let normal = bu_sys::terminal_attributes(input.as_fd())?;
        let mut modes = normal;
        modes.c_lflag &= !(lflag::ICANON | lflag::ECHO);
        (modes.c_cc[cc::VMIN], modes.c_cc[cc::VTIME]) = (1, 0);
        // These would stop or end the program before the modes are back.
        for key in [cc::VQUIT, cc::VSUSP, cc::VLNEXT] {
            modes.c_cc[key] = bu_sys::screen::DISABLED;
        }
        bu_sys::set_terminal_attributes(input.as_fd(), TCSADRAIN, &modes)?;
        Ok(Self(normal))
    }
}
impl Drop for Raw {
    fn drop(&mut self) {
        let _ = bu_sys::set_terminal_attributes(io::stdin().as_fd(), TCSADRAIN, &self.0);
    }
}
