//! :redir, which keeps what commands say in a file or a register too: Vim's reference manual,
//! various.txt.
use super::{locks::Changes, value::Value, Editor, RegisterShape, Result, WRITE};
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::ffi::OsStrExt,
    rc::Rc,
};

/// Vim says nothing of it, and goes on without what the file did not take.
pub(crate) const UNKEPT: &str = "The file of :redir could not be written, and :redir has ended";

pub(crate) enum Redirect {
    File(File),
    /// A register, with what it has so far.
    Register(u8, Vec<u8>),
    /// A variable, which gets it all at the end.
    Variable(Vec<u8>, Vec<u8>),
}

/// What a command wrote since something was kept last. A message comes after it.
#[derive(Default)]
pub(crate) struct Written {
    text: RefCell<Vec<u8>>,
    known: Cell<bool>,
}

impl Written {
    pub(crate) fn add(&self, bytes: &[u8]) {
        if !self.known.get() {
            self.text.borrow_mut().extend(bytes);
        }
    }
    /// Write something that was kept already.
    pub(crate) fn again<T>(&self, write: impl FnOnce() -> T) -> T {
        let before = self.known.replace(true);
        let result = write();
        self.known.set(before);
        result
    }
}

/// Text that goes to the screen, with a copy.
pub(crate) struct Tee<'a>(pub &'a mut dyn Write, pub Rc<Written>);

impl Write for Tee<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let count = self.0.write(bytes)?;
        self.1.add(&bytes[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// How many messages are kept.
const MESSAGES: usize = 500;

impl Editor {
    pub(crate) fn redirect_to(&mut self, args: &[u8], force: bool) -> Result<()> {
        if self.capturing {
            return Err("E930: Cannot use :redir inside execute()");
        }
        let to = match args {
            [b'E' | b'e', b'N' | b'n', b'D' | b'd'] => None,
            [b'=', b'>', rest @ ..] => {
                let more = rest.starts_with(b">");
                let name = rest[usize::from(more)..].trim_ascii();
                let is_part = |b: &u8| super::expression::is_name(b) || matches!(b, b':' | b'#');
                if name.is_empty() || !name.iter().all(is_part) {
                    return Err(self.blame(name, "E121: Undefined variable:"));
                }
                let own = [b"s:", name].concat();
                let name = if self.is_own_name(name) { &own } else { name };
                let known = self.variable(name).filter(|_| more);
                let text = known.map_or(Ok(Vec::new()), |value| value.text())?;
                self.set_variable(name, Value::Text(text.clone()))?;
                Some(Redirect::Variable(name.to_vec(), text))
            }
            [b'>', b'>', name @ ..] => Some(self.redirect_file(name, true, true)?),
            [b'>', name @ ..] => Some(self.redirect_file(name, false, force)?),
            [b'@', name, rest @ ..] if name.is_ascii_alphabetic() || *name == b'"' => {
                let more = match rest {
                    b"" | b">" => name.is_ascii_uppercase(),
                    b">>" => true,
                    _ => return Err(self.blame(args, "Not an argument")),
                };
                let name = name.to_ascii_lowercase();
                let known = self.buffer.register(name).filter(|_| more);
                let text = known.map_or(Vec::new(), |(lines, shape)| {
                    let mut text = lines.join(&b'\n');
                    if shape == RegisterShape::Lines {
                        text.push(b'\n');
                    }
                    text
                });
                Some(Redirect::Register(name, text))
            }
            _ => return Err(self.blame(args, "Not an argument")),
        };
        // What was written so far belongs to where it went until now.
        self.keep_written(false);
        self.below = false;
        if let Some(Redirect::Variable(name, text)) = std::mem::replace(&mut self.redirect, to) {
            self.set_variable(&name, Value::Text(text))?;
        }
        self.redirected(b"")
    }

    /// Keep what commands say for a variable of a function of Vim9 script, or end that. Returns
    /// what there was.
    pub(crate) fn redirect_apart(&mut self, on: bool) -> Vec<u8> {
        self.keep_written(false);
        self.below = false;
        if on {
            let own = Redirect::Variable(Vec::new(), Vec::new());
            self.nine.redirected = self.redirect.replace(own);
            return Vec::new();
        }
        let before = self.nine.redirected.take();
        match std::mem::replace(&mut self.redirect, before) {
            Some(Redirect::Variable(_, text)) => text,
            _ => Vec::new(),
        }
    }
    fn redirect_file(&mut self, name: &[u8], more: bool, force: bool) -> Result<Redirect> {
        self.may(Changes::Files)?;
        let name = self.filename(super::commands::trimmed(name))?;
        let mut options = OpenOptions::new();
        match (more, force) {
            (true, _) => options.append(true).create(true),
            (_, true) => options.write(true).create(true).truncate(true),
            _ => options.write(true).create_new(true),
        };
        match options.open(OsStr::from_bytes(&name)) {
            Ok(file) => Ok(Redirect::File(file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(self.blame(&name, "It exists")),
            Err(_) => Err(self.blame(&name, "Cannot open for writing")),
        }
    }

    /// Add to what :redir keeps, if it does.
    fn redirected(&mut self, text: &[u8]) -> Result<()> {
        match &mut self.redirect {
            None => Ok(()),
            Some(Redirect::File(file)) => file.write_all(text).map_err(|_| WRITE),
            Some(Redirect::Variable(_, known)) => {
                known.extend(text);
                Ok(())
            }
            Some(Redirect::Register(name, known)) => {
                known.extend(text);
                let (lines, shape) = match known.strip_suffix(b"\n") {
                    Some(lines) => (lines, RegisterShape::Lines),
                    None => (&known[..], RegisterShape::Chars),
                };
                let lines = lines.split(|&b| b == b'\n').map(|line| line.into());
                self.buffer.set_register(*name, lines.collect(), shape);
                Ok(())
            }
        }
    }

    fn put_in_redirect(&mut self, text: &[u8]) {
        if self.redirect.is_some() && self.redirected(text).is_err() {
            self.redirect = None;
            self.unkept = true;
        }
    }

    /// Insert mode ends, whose name goes from the message line.
    pub fn end_mode(&mut self) {
        self.mode_ended = self.flag("showmode").then_some(self.messages.len());
    }
    /// Keep what was done for :messages.
    pub fn note_down(&mut self, note: &[u8]) {
        // Measured: that a file is new, or a text empty, is not among them.
        let passing =
            |line: &&[u8]| line.is_empty() || line.ends_with(b"]") || line.starts_with(b"--");
        let lines = note.split(|&b| b == b'\n').filter(|line| !passing(line));
        self.messages.extend(lines.map(<[u8]>::to_vec));
        let many = self.messages.len().saturating_sub(MESSAGES);
        self.messages.drain(..many);
    }

    /// Keep a message. Measured: each starts a line of its own, and so does a command that a
    /// person types.
    pub fn keep_message(&mut self, text: &[u8]) {
        self.keep_written(false);
        self.put_in_redirect(&[b"\n", text].concat());
        self.below = true;
    }

    /// Keep what the command that runs wrote so far, whose lines end where those of the messages
    /// start. Measured: with -s each line that is printed keeps its end too, but not the last one
    /// of :g, which `open` says.
    pub(crate) fn keep_written(&mut self, open: bool) {
        let text = std::mem::take(&mut *self.written.text.borrow_mut());
        if text.is_empty() || self.redirect.is_none() {
            return;
        }
        let text = text.strip_suffix(b"\n").unwrap_or(&text);
        if self.silent() && !self.hushing {
            let text = text.split(|&b| b == b'\n');
            let lines = text.flat_map(|line| [b"\n", line, b"\n"].concat());
            let mut lines: Vec<u8> = lines.collect();
            lines.truncate(lines.len() - usize::from(open));
            self.put_in_redirect(&lines);
        } else {
            self.put_in_redirect(&[b"\n", text].concat());
        }
        self.below = true;
    }

    /// Keep a line that ex read as a command.
    pub(crate) fn keep_command(&mut self, line: &[u8]) {
        let start: &[u8] = if self.below { b"\n:" } else { b":" };
        self.put_in_redirect(&[start, line, b"\n"].concat());
        self.below = false;
    }

    /// Keep a line that ex read as text.
    pub(crate) fn keep_typed(&mut self, line: &[u8]) {
        self.fed = true;
        self.put_in_redirect(&[line, b"\n"].concat());
    }

    /// Keep the line that ex goes to. Measured: it comes right after what was there.
    pub(crate) fn keep_row(&mut self, row: usize) {
        if self.redirect.is_some() {
            let line = self.printed_row(row);
            self.put_in_redirect(&line);
            self.below = true;
        }
    }

    /// Run something whose output ex -s does not show. Measured: :redir keeps it all the same.
    pub(crate) fn unseen(
        &mut self,
        run: impl FnOnce(&mut Self, &mut dyn Write) -> Result<()>,
    ) -> Result<()> {
        let mut said = Vec::new();
        let result = run(self, &mut said);
        self.keep_output(&said);
        result
    }

    fn keep_output(&mut self, text: &[u8]) {
        if !text.is_empty() {
            self.keep_message(text.strip_suffix(b"\n").unwrap_or(text));
        }
    }
}
