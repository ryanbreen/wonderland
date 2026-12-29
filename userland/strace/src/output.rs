//! Where the trace goes, and which thread's line is still open there.
use crate::options::{about, refuse, Config, Refusal};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::process::{Child, Command, Stdio};

enum To {
    Stderr,
    File(File),
    /// The command after | or !.
    Command(Box<Child>),
}

pub struct Output {
    to: To,
    /// The thread whose line has no end yet, and how long it is so far.
    pub open: Option<i32>,
    pub column: usize,
    line: Vec<u8>,
    /// Why nothing more can be written.
    pub failure: Option<io::Error>,
}

/// Write all of the bytes. A descriptor that someone else made nonblocking is waited for when it is full.
pub fn send_all(mut to: impl Write + AsFd, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        match to.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(count) => bytes = &bytes[count..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                match bu_sys::terminal::poll_any(&[], &[to.as_fd()], -1) {
                    Err(error) if error.kind() != io::ErrorKind::Interrupted => return Err(error),
                    _ => {}
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

impl Output {
    fn new(to: To) -> Self {
        Self { to, open: None, column: 0, line: Vec::new(), failure: None }
    }

    /// Whether the output goes to a command.
    pub fn is_command(config: &Config) -> bool {
        matches!(config.output.as_deref(), Some([b'|' | b'!', ..]))
    }
    /// The output that all threads share. Under -ff each has its own, from [`Output::own`].
    pub fn shared(config: &Config) -> Result<Self, Refusal> {
        let Some(name) = config.output.as_deref().filter(|_| !config.separate) else {
            return Ok(Self::new(To::Stderr));
        };
        if let [b'|' | b'!', command @ ..] = name {
            let child = Command::new("/bin/sh").arg("-c").arg(OsStr::from_bytes(command)).stdin(Stdio::piped()).spawn();
            return match child {
                Ok(child) => Ok(Self::new(To::Command(Box::new(child)))),
                Err(error) => refuse(format!("exec: {}", bu_diag::file_error(&error))),
            };
        }
        Self::file(name, config.append)
    }
    /// FILE.THREAD, which goes on where an earlier thread with the same ID wrote it already.
    pub fn own(config: &Config, thread: i32, is_first: bool) -> Result<Self, Refusal> {
        let name = config.output.as_deref().unwrap_or_default();
        Self::file(&[name, format!(".{thread}").as_bytes()].concat(), config.append || !is_first)
    }
    fn file(name: &[u8], append: bool) -> Result<Self, Refusal> {
        let mut options = File::options();
        options.create(true).append(append).write(true).truncate(!append);
        match options.open(OsStr::from_bytes(name)) {
            Ok(file) => Ok(Self::new(To::File(file))),
            Err(error) => refuse(about("Can't fopen '", name, &format!("': {}", bu_diag::file_error(&error)))),
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        if self.failure.is_some() || bytes.is_empty() {
            return;
        }
        let result = match &mut self.to {
            To::Stderr => send_all(io::stderr(), bytes),
            To::File(file) => send_all(file, bytes),
            To::Command(child) => match &mut child.stdin {
                Some(stdin) => send_all(stdin, bytes),
                None => Ok(()),
            },
        };
        self.failure = result.err();
    }

    /// Put something into the line of a thread. The line of another one is cut before that.
    pub fn add(&mut self, thread: i32, text: &[u8]) {
        self.line.clear();
        self.cut(thread);
        self.line.extend_from_slice(text);
        self.open = Some(thread);
        match text.iter().rposition(|&byte| byte == b'\n') {
            Some(at) => {
                self.column = text.len() - at - 1;
                if self.column == 0 {
                    self.open = None;
                }
            }
            None => self.column += text.len(),
        }
        let line = std::mem::take(&mut self.line);
        self.send(&line);
        self.line = line;
    }
    /// End the line that another thread left open.
    fn cut(&mut self, thread: i32) {
        if self.open.is_some_and(|open| open != thread) {
            self.line.extend_from_slice(b" <unfinished ...>\n");
            self.open = None;
            self.column = 0;
        }
    }

    /// End the output, and wait for the command that takes it.
    pub fn finish(&mut self) {
        if let To::Command(child) = &mut self.to {
            drop(child.stdin.take());
            // The end of the command may have been seen already among those of the traced processes.
            let _ = child.wait();
        }
    }
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.send(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
