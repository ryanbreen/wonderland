//! Where a transfer writes: a file, which opens with the first byte, or
//! standard output.
use super::{console, reason, Error, Options, Result};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, IsTerminal, Seek, SeekFrom, Write},
    os::unix::fs::DirBuilderExt,
};

pub(crate) const FULL: Error = (23, "Failed writing body");

/// How a file opens.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum How {
    Replace,
    /// Go on at this offset.
    Resume(u64),
    /// Never replace one, and with `next` try NAME.1 and so on.
    New {
        next: bool,
    },
}

enum Out {
    File(File),
    Other(Box<dyn Write>),
}
impl Out {
    fn writer(&mut self) -> &mut dyn Write {
        match self {
            Self::File(file) => file,
            Self::Other(out) => out,
        }
    }
}

pub(crate) struct Sink<'a> {
    opts: &'a Options,
    /// The file, or None for standard output.
    pub(crate) name: Option<OsString>,
    pub(crate) how: How,
    /// Whether the server still has to name the file.
    pub(crate) waits: bool,
    out: Option<Out>,
    /// How long the file was before.
    first: u64,
    /// Standard output, where the user named no file.
    guard: bool,
    pub(crate) failed: Option<Error>,
    pub(crate) count: u64,
}
impl<'a> Sink<'a> {
    pub(crate) fn new(opts: &'a Options, name: Option<OsString>, guard: bool, how: How) -> Self {
        Self {
            opts,
            name,
            how,
            waits: false,
            out: None,
            first: 0,
            guard: guard && io::stdout().is_terminal(),
            failed: None,
            count: 0,
        }
    }
    /// Whether this made or changed a file.
    pub(crate) fn made(&self) -> bool {
        self.name.is_some() && self.first == 0
    }
    /// Take the name that the server gives. No file gives way to it.
    pub(crate) fn rename(&mut self, name: OsString) {
        if self.name.as_ref() == Some(&name) && self.out.is_some() {
            // An earlier try made it.
            return;
        }
        let next = matches!(self.how, How::New { next: true });
        (self.name, self.how, self.out) = (Some(name), How::New { next }, None);
    }
    /// Forget what an earlier try wrote to the file.
    pub(crate) fn again(&mut self) {
        if let Some(Out::File(file)) = &mut self.out {
            let cut = file.set_len(self.first);
            let _ = cut.and_then(|()| file.seek(SeekFrom::Start(self.first)));
        }
        self.count = 0;
        self.failed = None;
    }
    /// Close the output. The result is the name of the file, if there is one.
    pub(crate) fn close(&mut self) -> Option<OsString> {
        let file = matches!(self.out.take(), Some(Out::File(_)));
        self.name.clone().filter(|_| file)
    }
    /// Whether what this writes appears on the terminal.
    pub(crate) fn shown(&self) -> bool {
        self.name.is_none() && io::stdout().is_terminal()
    }
    fn start(&mut self) -> io::Result<Out> {
        let Some(name) = &self.name else {
            return Ok(Out::Other(if self.opts.lacks("buffer") {
                Box::new(Direct)
            } else {
                Box::new(io::stdout())
            }));
        };
        directories(self.opts, name)?;
        let file = match self.how {
            How::Replace => File::create(name)?,
            How::Resume(_) => File::options().append(true).create(true).open(name)?,
            How::New { next } => {
                let new = |name: &OsStr| File::options().write(true).create_new(true).open(name);
                let mut found = new(name);
                for number in 1..100 {
                    let there =
                        matches!(&found, Err(e) if e.kind() == io::ErrorKind::AlreadyExists);
                    if !(next && there) {
                        break;
                    }
                    let mut other = name.clone();
                    other.push(format!(".{number}"));
                    found = new(&other);
                    if found.is_ok() {
                        self.name = Some(other);
                        break;
                    }
                }
                found?
            }
        };
        if let How::Resume(_) = self.how {
            self.first = file.metadata()?.len();
        }
        Ok(Out::File(file))
    }
    /// Open the output for this many bytes.
    pub(crate) fn open(&mut self, bytes: usize) -> io::Result<()> {
        if self.out.is_some() {
            return Ok(());
        }
        match self.start() {
            Ok(out) => self.out = Some(out),
            Err(error) => {
                let name = self.name.clone().unwrap_or_default();
                let name = name.to_string_lossy();
                let why = reason(&error);
                console::warn(&format!("Failed to open the file {name}: {why}"));
                self.failed = Some(refused(bytes));
                return Err(io::Error::other("cannot open the output"));
            }
        }
        Ok(())
    }
    /// End the output, which exists then even if nothing arrived.
    pub(crate) fn finish(&mut self) -> Result<()> {
        let done = self.open(0).and_then(|()| self.flush());
        match (self.failed.take(), done) {
            (Some(error), _) => Err(error),
            (None, Err(_)) => Err(FULL),
            (None, Ok(())) => Ok(()),
        }
    }
    /// The error behind a failed write, if the output caused it.
    pub(crate) fn cause(&mut self, other: Error) -> Error {
        self.failed.take().unwrap_or(other)
    }
}
fn refused(bytes: usize) -> Error {
    let text = format!("client returned ERROR on write of {bytes} bytes");
    super::message(23, text)
}
impl Write for Sink<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.open(data.len())?;
        if self.guard && data.contains(&0) {
            console::warn(
                "Binary output can mess up your terminal. Use \"--output -\" to tell curl to \
                 output it to your terminal anyway, or consider \"--output <FILE>\" to save to \
                 a file.",
            );
            // The warning says it all.
            self.failed = Some((23, ""));
            return Err(io::Error::other("binary output"));
        }
        let Some(out) = &mut self.out else {
            return Ok(0);
        };
        match out.writer().write(data) {
            Ok(n) => {
                self.count += n as u64;
                Ok(n)
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Err(error),
            Err(error) => {
                self.failed = Some(refused(data.len()));
                Err(error)
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match &mut self.out {
            Some(out) => out.writer().flush(),
            None => Ok(()),
        }
    }
}

/// Standard output without a buffer, for -N.
struct Direct;
impl Write for Direct {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut out = io::stdout();
        let n = out.write(data)?;
        out.flush().map(|()| n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Make the directories that a file needs, for --create-dirs.
fn directories(opts: &Options, path: &OsStr) -> io::Result<()> {
    let parent = std::path::Path::new(path).parent();
    match parent.filter(|_| opts.has("create-dirs")) {
        Some(parent) => std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o750)
            .create(parent),
        None => Ok(()),
    }
}

/// Write what a side file such as the one of -D gets.
pub(crate) fn side(name: &[u8]) -> io::Result<Box<dyn Write + Send>> {
    use std::os::unix::ffi::OsStrExt;
    Ok(if name == b"-" {
        Box::new(io::stdout())
    } else {
        Box::new(File::create(OsStr::from_bytes(name))?)
    })
}
