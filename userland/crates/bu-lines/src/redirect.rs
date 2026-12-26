//! :redir, which keeps what commands say in a file or a register too: Vim's reference manual,
//! various.txt.
use super::{Editor, RegisterShape, Result, WRITE};
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::ffi::OsStrExt,
};

/// Vim says nothing of it, and goes on without what the file did not take.
pub(crate) const UNKEPT: &str = "The file of :redir could not be written, and :redir has ended";

pub(crate) enum Redirect {
    File(File),
    /// A register, with what it has so far.
    Register(u8, Vec<u8>),
}

/// Text that goes to the screen, with a copy.
pub(crate) struct Tee<'a>(pub &'a mut dyn Write, pub Vec<u8>);

impl Write for Tee<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let count = self.0.write(bytes)?;
        self.1.extend(&bytes[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl Editor {
    pub(crate) fn redirect_to(&mut self, args: &[u8], force: bool) -> Result<()> {
        let to = match args {
            [b'E' | b'e', b'N' | b'n', b'D' | b'd'] => None,
            [b'=', b'>', ..] => return Err(super::more::SCRIPT),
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
        self.redirect = to;
        self.redirected(b"")
    }

    fn redirect_file(&mut self, name: &[u8], more: bool, force: bool) -> Result<Redirect> {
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

    /// Keep a message. Measured: each starts a line of its own, and so does a command that a
    /// person types.
    pub fn keep_message(&mut self, text: &[u8]) {
        if self.redirect.is_some() && self.redirected(&[b"\n", text].concat()).is_err() {
            self.redirect = None;
            self.unkept = true;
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

    /// Keep what a command wrote, whose lines end where those of the messages start.
    pub(crate) fn keep_output(&mut self, text: &[u8]) {
        if !text.is_empty() {
            self.keep_message(text.strip_suffix(b"\n").unwrap_or(text));
        }
    }
}
