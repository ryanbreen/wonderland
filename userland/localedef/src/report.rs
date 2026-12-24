//! Diagnostics of the compiler, and the counts that decide its exit status.
use std::cell::Cell;
use std::io::{self, Write};

#[derive(Default)]
pub struct Report {
    /// Write no warnings, and no errors without a line of the source.
    pub quiet: bool,
    /// Count the errors, but do not write them.
    pub silent: bool,
    pub verbose: bool,
    pub errors: Cell<usize>,
    pub warnings: Cell<usize>,
}

fn line(parts: &[&[u8]]) {
    let mut text = parts.concat();
    text.push(b'\n');
    let _ = io::stderr().write_all(&text);
}

impl Report {
    /// Count what is wrong, and write nothing.
    pub fn silent() -> Self {
        Self {
            quiet: true,
            silent: true,
            ..Self::default()
        }
    }
    /// An error in what a locale says as a whole.
    pub fn error(&self, message: impl AsRef<[u8]>) {
        if self.quiet {
            self.errors.set(self.errors.get() + 1);
        } else {
            self.fatal(message);
        }
    }
    /// An error that keeps a locale from being written.
    pub fn fatal(&self, message: impl AsRef<[u8]>) {
        self.errors.set(self.errors.get() + 1);
        if !self.silent {
            line(&[b"[error] ", message.as_ref()]);
        }
    }
    pub fn warning(&self, message: impl AsRef<[u8]>) {
        self.warnings.set(self.warnings.get() + 1);
        if !self.quiet {
            line(&[b"[warning] ", message.as_ref()]);
        }
    }
    /// An error at a line of a source file, without a label, as the reference
    /// writes it. The line is skipped and the rest is compiled, so only a
    /// message that calls itself an error counts.
    pub fn source(&self, file: &[u8], number: usize, message: impl AsRef<[u8]>) {
        let counts = message.as_ref().starts_with(b"[error]");
        if counts {
            self.errors.set(self.errors.get() + 1);
        }
        if !(self.silent || counts && self.quiet) {
            line(&[
                file,
                b":",
                number.to_string().as_bytes(),
                b": ",
                message.as_ref(),
            ]);
        }
    }
}
