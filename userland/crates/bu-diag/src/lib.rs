//! GNU command diagnostics. Commands choose their documented failure status.
#![forbid(unsafe_code)]
use bu_messages::tr;
use std::{
    borrow::Cow,
    ffi::OsStr,
    fmt::Display,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

pub const SUCCESS: u8 = 0;
pub const FAILURE: u8 = 1;
/// grep, diff and cmp reserve 1 for a negative result.
pub const TROUBLE: u8 = 2;
pub const TIMED_OUT: u8 = 124;
pub const INTERNAL_ERROR: u8 = 125;
pub const CANNOT_EXECUTE: u8 = 126;
pub const NOT_FOUND: u8 = 127;

/// Shown by the options that print license terms.
pub const LICENSE: &str = "\
Licensed under the MIT License or the Apache License, Version 2.0, at your option.
SPDX-License-Identifier: MIT OR Apache-2.0
See https://spdx.org/licenses/MIT.html and https://spdx.org/licenses/Apache-2.0.html
";

/// Why an operation failed, as [`bu_sys::errno::reason`] says it, in the language of the user.
pub fn file_error(error: &io::Error) -> String {
    let reason = bu_sys::errno::reason(error);
    // An error with a message of its own has it in that language.
    if error.get_ref().is_some() {
        return reason;
    }
    bu_messages::system(&reason).into_owned()
}

/// What a diagnostic says after the names. An `io::Error` says it in the
/// reference's words: its own `Display` would add "(os error N)", so this is
/// a trait of its own and not `Display`.
pub trait Reason {
    fn text(&self) -> Cow<'_, str>;
}
impl Reason for io::Error {
    fn text(&self) -> Cow<'_, str> {
        file_error(self).into()
    }
}
impl Reason for str {
    fn text(&self) -> Cow<'_, str> {
        self.into()
    }
}
impl Reason for String {
    fn text(&self) -> Cow<'_, str> {
        self.as_str().into()
    }
}
impl Reason for Cow<'_, str> {
    fn text(&self) -> Cow<'_, str> {
        self.as_ref().into()
    }
}
impl Reason for std::fmt::Arguments<'_> {
    fn text(&self) -> Cow<'_, str> {
        self.to_string().into()
    }
}
impl<T: Reason + ?Sized> Reason for &T {
    fn text(&self) -> Cow<'_, str> {
        (**self).text()
    }
}

fn operand_message(name: &OsStr, reason: impl Reason) -> String {
    format!("{}: {}", bu_quote::diagnostic(name), reason.text())
}

pub fn input_name(file: &OsStr) -> String {
    if file.as_bytes().contains(&b':') {
        return bu_quote::diagnostic(file);
    }
    String::from_utf8(bu_quote::Style::ShellEscape.quote_bytes(file.as_bytes()))
        .expect("shell-escape encodes every malformed byte")
}

/// A stream whose errors begin with a label, so that the text that reaches
/// `Diagnostics::finish` says which one failed: `f1: Is a directory`.
pub struct Labeled<R>(R, String);
impl<R> Labeled<R> {
    pub fn new(label: impl Into<String>, input: R) -> Self {
        Self(input, label.into())
    }
    pub fn get_ref(&self) -> &R {
        &self.0
    }
    fn tag<T>(label: &str, result: io::Result<T>) -> io::Result<T> {
        result.map_err(|e| labeled(label, e))
    }
}
impl<R: io::Read> io::Read for Labeled<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Self::tag(&self.1, self.0.read(buf))
    }
}
impl<R: io::BufRead> io::BufRead for Labeled<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Self::tag(&self.1, self.0.fill_buf())
    }
    fn consume(&mut self, n: usize) {
        self.0.consume(n)
    }
}
impl<W: Write> Write for Labeled<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Self::tag(&self.1, self.0.write(buf))
    }
    fn flush(&mut self) -> io::Result<()> {
        Self::tag(&self.1, self.0.flush())
    }
}
/// `LABEL: reason`, as an error of the same kind.
pub fn labeled(label: impl Display, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("{label}: {}", file_error(&error)),
    )
}
/// Open an operand, or standard input for a dash. The name begins every
/// error, from the open and from each read.
pub fn input(name: &OsStr) -> io::Result<Labeled<Box<dyn io::BufRead>>> {
    let label = input_name(name);
    match bu_io::input(name) {
        Ok(input) => Ok(Labeled(input, label)),
        Err(e) => Err(labeled(label, e)),
    }
}

/// Render an option value in an error without losing malformed bytes.
pub fn option_value(value: &OsStr) -> bu_bytes::DisplayBytes<'_> {
    use bu_bytes::ByteSlice;
    value.as_bytes().diagnostic()
}

/// Tag descriptor failures so a filter can continue on input errors only.
#[derive(Debug)]
struct WriteError(io::Error);
impl Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", tr!("write error"), file_error(&self.0))
    }
}
impl std::error::Error for WriteError {}
pub fn is_write_error(error: &io::Error) -> bool {
    write_reason(error).is_some()
}
/// Why a write to `stdout` failed, for a command with words of its own.
/// `None` is an error of something else.
pub fn write_reason(error: &io::Error) -> Option<String> {
    let failed = error.get_ref()?.downcast_ref::<WriteError>()?;
    Some(file_error(&failed.0))
}
/// `write error: reason`, for a command that words its own diagnostic. An
/// error from `stdout` says so already.
pub fn write_error(error: &io::Error) -> String {
    let reason = file_error(error);
    if is_write_error(error) {
        reason
    } else {
        format!("{}: {reason}", tr!("write error"))
    }
}
/// The output of a command that goes on after a failed write, or that has nobody to tell of
/// one, such as its help. The first failure is kept, and [`Output::finish`] tells it.
pub struct Output<W> {
    to: W,
    failed: Option<io::Error>,
}
impl<W: Write> Output<W> {
    pub fn new(to: W) -> Self {
        Self { to, failed: None }
    }
    fn keep<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        if let Err(e) = &result {
            if e.kind() != io::ErrorKind::Interrupted {
                self.failed.get_or_insert_with(|| io::Error::new(e.kind(), file_error(e)));
            }
        }
        result
    }
    /// The status of the command `name`: `status`, or `failure` after a message where that
    /// says success and not all of the output was written.
    pub fn finish(mut self, name: &str, status: u8, failure: u8) -> ExitCode {
        let _ = self.flush();
        match self.failed {
            Some(e) if status == 0 => {
                let _ = writeln!(bu_sys::messages(), "{name}: {}", write_error(&e));
                failure.into()
            }
            _ => status.into(),
        }
    }
}
impl<W: Write> Write for Output<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.to.write(bytes);
        self.keep(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        let written = self.to.flush();
        self.keep(written)
    }
}
pub struct FilterOutput;
impl Write for FilterOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        bu_sys::Stdout
            .write(bytes)
            .map_err(|e| io::Error::new(e.kind(), WriteError(e)))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn stdout(
    f: impl FnOnce(&mut bu_io::Output<FilterOutput>) -> io::Result<()>,
) -> io::Result<()> {
    bu_io::standard_output(FilterOutput, f)
}

pub use bu_bytes::version_line;

/// Write the version line and its newline to standard output.
pub fn print_version(name: &str, version: &str) -> io::Result<()> {
    stdout(|out| writeln!(out, "{}", version_line(name, version)))
}

/// The line after a message about wrong use.
pub fn try_help(name: &str) -> String {
    tr!("Try '%s --help' for more information.", name)
}

pub struct Diagnostics<'a>(pub &'a str);
impl Diagnostics<'_> {
    pub fn error(&self, reason: impl Reason, status: u8) -> ExitCode {
        if let Ok(mut err) = bu_io::stderr() {
            let text = reason.text();
            let _ = writeln!(err, "{}: {}", self.0, bu_quote::marks(&text));
        }
        status.into()
    }
    /// Report an operand failure without ending a multi-file command.
    pub fn input_result<T>(
        &self,
        file: &std::ffi::OsStr,
        result: io::Result<T>,
        failed: &mut bool,
    ) -> Option<T> {
        result
            .map_err(|e| {
                *failed = true;
                self.error(
                    format_args!("{}: {}", input_name(file), file_error(&e)),
                    FAILURE,
                );
            })
            .ok()
    }
    pub fn operand(&self, operand: impl AsRef<OsStr>, reason: impl Reason) -> ExitCode {
        self.error(operand_message(operand.as_ref(), reason), FAILURE)
    }
    /// `cmd: NAME: reason` with the name's bytes as given, unquoted, as the
    /// util-linux and e2fsprogs tools print device and file names.
    pub fn plain_operand(&self, operand: impl AsRef<OsStr>, reason: impl Reason) -> ExitCode {
        let mut stderr = bu_sys::messages().lock();
        let _ = write!(stderr, "{}: ", self.0)
            .and_then(|_| stderr.write_all(operand.as_ref().as_bytes()))
            .and_then(|_| writeln!(stderr, ": {}", reason.text()));
        FAILURE.into()
    }
    /// Treat a failed operand as EOF so buffered output can still be flushed.
    /// The caller returns the recorded status after processing the other files.
    pub fn input<'a>(
        &'a self,
        path: &'a std::ffi::OsStr,
        status: &'a std::cell::Cell<u8>,
    ) -> impl io::Read + 'a {
        struct Input<'a> {
            file: Option<std::fs::File>,
            diag: &'a Diagnostics<'a>,
            path: &'a std::ffi::OsStr,
            status: &'a std::cell::Cell<u8>,
        }
        impl io::Read for Input<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let Some(file) = &mut self.file else {
                    return Ok(0);
                };
                match file.read(buf) {
                    Err(e) if e.kind() != io::ErrorKind::Interrupted => {
                        let name = input_name(self.path);
                        self.diag.error(labeled(name, e), FAILURE);
                        self.status.set(FAILURE);
                        self.file = None;
                        Ok(0)
                    }
                    result => result,
                }
            }
        }
        let file = std::fs::File::open(path)
            .map_err(|e| {
                self.error(labeled(input_name(path), e), FAILURE);
                status.set(FAILURE);
            })
            .ok();
        Input {
            file,
            diag: self,
            path,
            status,
        }
    }

    pub fn usage_os(&self, reason: &OsStr, status: u8) -> ExitCode {
        let mut stderr = bu_sys::messages().lock();
        let _ = write!(stderr, "{}: ", self.0)
            .and_then(|_| stderr.write_all(reason.as_bytes()))
            .and_then(|_| writeln!(stderr, "\n{}", try_help(self.0)));
        status.into()
    }
    pub fn usage(&self, reason: impl Reason, status: u8) -> ExitCode {
        self.error(
            format_args!("{}\n{}", reason.text(), try_help(self.0)),
            status,
        )
    }
    /// SIGPIPE normally ends the process. If the caller ignores it, a reader that
    /// has gone is an error like any other. After `quiet_sigpipe`, the writers of
    /// `bu_sys` pass it over, so it does not get here.
    /// `stdout` names a failed write as one. A command names the file that an
    /// input error came from before it gets here.
    pub fn finish(&self, result: io::Result<()>, status: u8) -> ExitCode {
        match result {
            Ok(()) => status.into(),
            Err(e) => self.error(e, FAILURE),
        }
    }
    /// Report failed information writes with the same diagnostic as other reports.
    pub fn report_help(&self, text: &str, status: u8) -> ExitCode {
        let mut out = Reports::default();
        out.bytes(&[&bu_sys::carried(bu_messages::help(text).as_bytes())]);
        out.finish(self, status.into())
    }
    pub fn report_version(&self, version: &str, status: u8) -> ExitCode {
        let mut out = Reports::default();
        out.line(format_args!("{}", version_line(self.0, version)));
        out.finish(self, status.into())
    }
    pub fn help(&self, text: &str, status: u8) -> ExitCode {
        let text = bu_messages::help(text);
        self.finish(stdout(|out| out.write_all(&bu_sys::carried(text.as_bytes()))), status)
    }
    pub fn version(&self, version: &str, status: u8) -> ExitCode {
        self.finish(print_version(self.0, version), status)
    }
}

// bcapture, GNU rm and stat -c %N, C.UTF-8, the pinned coreutils release.
#[test]
fn operand_diagnostic_quotes_bad_bytes() {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::OsStr::from_bytes(b"a\xff\xfeb");
    assert_eq!(
        operand_message(name, "missing"),
        r"'a'$'\377\376''b': missing"
    );
}

/// Verbose file operations must still finish after a failed report.
#[derive(Default)]
pub struct Reports(Option<io::Error>);
impl Reports {
    pub fn line(&mut self, message: std::fmt::Arguments<'_>) {
        if self.0.is_none() {
            let line = format!("{message}\n");
            self.0 = stdout(|out| out.write_all(&bu_sys::carried(line.as_bytes()))).err();
        }
    }
    pub fn bytes(&mut self, pieces: &[&[u8]]) {
        if self.0.is_none() {
            self.0 =
                stdout(|out| pieces.iter().try_for_each(|bytes| out.write_all(bytes))).err();
        }
    }
    /// Whether the pipe that the reports go to has no reader any more.
    pub fn has_lost_reader(&self) -> bool {
        let e = self.0.as_ref();
        e.is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
    }
    pub fn finish(self, diag: &Diagnostics<'_>, status: ExitCode) -> ExitCode {
        match self.0 {
            Some(e) => diag.error(write_error(&e), FAILURE),
            None => status,
        }
    }
}
