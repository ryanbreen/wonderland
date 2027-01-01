//! Where a transfer writes: a file, which opens with the first byte, or
//! standard output.
use super::{body, console, reason, trace, Error, Options, Result};
use std::{
    ffi::{OsStr, OsString},
    fs::{File, Metadata},
    io::{self, IsTerminal, Seek, SeekFrom, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    sync::{Mutex, PoisonError},
};

pub(crate) const FULL: Error = (23, "Failed writing body");
/// The source is shorter than what -C has of it.
pub(crate) const BEYOND: Error = (36, "Offset is beyond the end of the file");
const CHANGED: Error = (23, "The file to go on with has changed");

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

/// What waits for standard output, and which transfer each part of it is for.
struct Held {
    text: Vec<u8>,
    parts: Vec<(u64, usize)>,
    /// The transfers with a part that did not go out, until they end with that error.
    lost: Vec<(u64, io::ErrorKind)>,
}
static HELD: Mutex<Held> = Mutex::new(Held {
    text: Vec::new(),
    parts: Vec::new(),
    lost: Vec::new(),
});
/// How much can wait.
const PAGE: usize = 4096;

impl Held {
    /// Write what waits. Whoever does it, an error is for the transfers whose parts are left.
    fn send(&mut self) {
        let mut sent = 0;
        let error = loop {
            let rest = &self.text[sent..];
            if rest.is_empty() {
                break None;
            }
            match bu_sys::DataOutput.write(rest) {
                Ok(0) => break Some(io::ErrorKind::WriteZero),
                Ok(n) => sent += n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => break Some(error.kind()),
            }
        };
        self.text.clear();
        let mut end = 0;
        for (id, length) in self.parts.drain(..) {
            end += length;
            if let Some(kind) = error.filter(|_| end > sent) {
                self.lost.push((id, kind));
            }
        }
    }
    /// Whether something of this transfer did not go out.
    fn whole(&self, id: u64) -> io::Result<()> {
        match self.lost.iter().find(|(lost, _)| *lost == id) {
            Some((_, kind)) => Err((*kind).into()),
            None => Ok(()),
        }
    }
}

/// Standard output. What goes to a pipe or to a file waits until there is a page of it or
/// until its transfer ends, unless -N asks otherwise, so a short text does not land in the
/// middle of the meter. All that shares standard output comes through here and stays in
/// order. What was taken for a transfer goes out, or that transfer ends with the error.
pub(crate) struct Page {
    waits: bool,
}
impl Page {
    /// For a text that goes out at once, as a message does.
    pub(crate) fn now() -> Self {
        Self { waits: false }
    }

    fn new(opts: &Options) -> Self {
        let waits = !opts.lacks("buffer") && !io::stdout().is_terminal();
        Self { waits }
    }
}
impl Write for Page {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let (id, _) = trace::here();
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        if self.waits {
            held.whole(id)?;
            if held.text.len() + data.len() <= PAGE {
                held.text.extend_from_slice(data);
                held.parts.push((id, data.len()));
                return Ok(data.len());
            }
        }
        held.send();
        if self.waits {
            held.whole(id)?;
        }
        let written = bu_sys::DataOutput.write(data);
        if let Err(error) = written.as_ref().map_err(io::Error::kind) {
            if self.waits && error != io::ErrorKind::Interrupted {
                held.lost.push((id, error));
            }
        }
        written
    }
    /// The end of a transfer, which learns here what became of its text.
    fn flush(&mut self) -> io::Result<()> {
        if !self.waits {
            return Ok(());
        }
        let (id, _) = trace::here();
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        if held.parts.iter().any(|(part, _)| *part == id) {
            held.send();
        }
        let whole = held.whole(id);
        held.lost.retain(|(lost, _)| *lost != id);
        whole
    }
}

enum Out {
    File(File),
    Page(Page),
}
impl Out {
    fn writer(&mut self) -> &mut dyn Write {
        match self {
            Self::File(file) => file,
            Self::Page(out) => out,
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
    /// Whether the file has to be as long as the offset of the resumption, as
    /// -C - read that from the file.
    pub(crate) exact: bool,
    /// Whether the output is a regular file.
    regular: bool,
    /// Standard output, where the user named no file.
    guard: bool,
    pub(crate) failed: Option<Error>,
    /// How many bytes this wrote.
    sent: usize,
    /// The headers of the replies that led here, which go in front of the first
    /// byte. A file keeps what it holds until then.
    pub(crate) before: Vec<u8>,
    /// How many of the next bytes the output has already, for -C with a server
    /// that sends all of them.
    pub(crate) skip: u64,
    /// Whether the source is there, or some of those bytes.
    skipped: bool,
    /// Whether the file starts with headers, so that its length does not tell
    /// how much of the body it has.
    pub(crate) headed: bool,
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
            exact: false,
            regular: false,
            guard: guard && io::stdout().is_terminal(),
            failed: None,
            sent: 0,
            before: Vec::new(),
            skip: 0,
            skipped: false,
            headed: false,
        }
    }
    /// Whether this wrote all that a regular file holds. A device or a FIFO is
    /// no file of a transfer.
    pub(crate) fn made(&self) -> bool {
        self.regular && self.first == 0
    }
    /// The file that has the name. The way to it can lead through a directory that
    /// --create-dirs makes.
    fn there(&self) -> Option<Metadata> {
        let name = self.name.as_ref()?;
        let _ = directories(self.opts, name);
        std::fs::metadata(name).ok()
    }
    /// Whether opening the output would empty this file.
    pub(crate) fn empties(&self, file: &Metadata) -> bool {
        let own = (self.how == How::Replace).then(|| self.there()).flatten();
        file.is_file() && own.is_some_and(|own| (own.dev(), own.ino()) == (file.dev(), file.ino()))
    }
    /// Whether a header without its body would replace what a file holds, or go behind a part
    /// of a body.
    pub(crate) fn harms(&self) -> bool {
        // An earlier try leaves the file open, with the part that was there before.
        let opened = self.out.is_some() && self.first == 0;
        let new = opened || matches!(self.how, How::New { .. });
        !new && self
            .there()
            .is_some_and(|own| own.is_file() && own.len() > 0)
    }
    /// Check that the file still is as long as it was for -C -.
    pub(crate) fn same(&self) -> Result<()> {
        let (Some(name), How::Resume(offset), true) = (&self.name, self.how, self.exact) else {
            return Ok(());
        };
        match std::fs::metadata(name) {
            Ok(meta) if meta.len() == offset => Ok(()),
            _ => Err(CHANGED),
        }
    }
    /// The source is there, even if it holds nothing.
    pub(crate) fn begins(&mut self) {
        self.skipped = true;
    }
    /// Take the name that the server gives. A file gives way to it only with --clobber.
    pub(crate) fn rename(&mut self, name: OsString) {
        if self.name.as_ref() == Some(&name) && self.out.is_some() {
            // An earlier try made it.
            return;
        }
        let next = matches!(self.how, How::New { next: true });
        let how = match self.opts.has("clobber") {
            true => How::Replace,
            false => How::New { next },
        };
        (self.name, self.how, self.out) = (Some(name), how, None);
    }
    /// Forget what an earlier try wrote to the file.
    pub(crate) fn again(&mut self) -> Result<()> {
        if let Some(Out::File(file)) = &mut self.out {
            // Another program can cut the file short, whose first part is gone then.
            let length = file.metadata().map_or(self.first, |meta| meta.len());
            if self.regular && length < self.first {
                return Err(CHANGED);
            }
            let extra = length.saturating_sub(self.first);
            if self.regular && extra > 0 {
                console::note(&format!("Throwing away {extra} bytes"));
            }
            let cut = file.set_len(self.first);
            let _ = cut.and_then(|()| file.seek(SeekFrom::Start(self.first)));
        }
        self.failed = None;
        self.before.clear();
        (self.skip, self.skipped) = (0, false);
        Ok(())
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
            return Ok(Out::Page(Page::new(self.opts)));
        };
        directories(self.opts, name)?;
        let file = match self.how {
            How::Replace => create(name)?,
            How::Resume(offset) => {
                // What follows the first part makes no sense without it.
                let whole = self.exact && offset > 0;
                let file = File::options().append(true).create(!whole).open(name)?;
                if self.exact && file.metadata()?.len() != offset {
                    return Err(io::Error::other(CHANGED.1));
                }
                file
            }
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
        let meta = file.metadata()?;
        self.regular = meta.is_file();
        if let How::Resume(_) = self.how {
            self.first = meta.len();
        }
        Ok(Out::File(file))
    }
    /// Open the output for this many bytes.
    pub(crate) fn open(&mut self, bytes: usize) -> io::Result<()> {
        if self.out.is_none() {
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
        }
        let before = std::mem::take(&mut self.before);
        if let Some(out) = self.out.as_mut().filter(|_| !before.is_empty()) {
            let written = out.writer().write_all(&before);
            written.inspect_err(|_| self.failed = Some(refused(before.len())))?;
        }
        Ok(())
    }
    /// End the output, which exists then even if nothing arrived.
    pub(crate) fn finish(&mut self) -> Result<()> {
        if self.skip > 0 && self.skipped {
            return Err(BEYOND);
        }
        let done = self.open(0).and_then(|()| self.flush());
        match (self.failed.take(), done) {
            (Some(error), _) => Err(error),
            (None, Err(_)) => Err(FULL),
            (None, Ok(())) => Ok(()),
        }
    }
    /// Let go of what waits for standard output, once the meter has its last line.
    pub(crate) fn release(&mut self) -> Result<()> {
        // A file has nothing to do with a reader of standard output that is slow.
        let headers = self.opts.get("dump-header") == Some(b"-");
        if self.name.is_some() && !headers {
            return Ok(());
        }
        let end = Page { waits: true }.flush();
        end.map_err(|error| match error.kind() {
            // The original tells nobody that the reader of a short text left early.
            io::ErrorKind::BrokenPipe => (23, ""),
            _ => FULL,
        })
    }
    /// The error behind a failed write, if the output caused it.
    pub(crate) fn cause(&mut self, other: Error) -> Error {
        self.failed.take().unwrap_or(other)
    }
}
pub(crate) fn refused(bytes: usize) -> Error {
    // The original gathers output, and names the buffer for what is larger than a page.
    let text = match bytes > 4096 {
        true => format!(
            "Failure writing output to destination, passed {} returned 0",
            bytes.min(16384)
        ),
        false => return unsent(bytes),
    };
    super::message(23, text)
}
/// The error for a line of a header that -D or --etag-save could not write, by its length.
pub(crate) fn unsent(bytes: usize) -> Error {
    super::message(23, format!("client returned ERROR on write of {bytes} bytes"))
}
/// The same for the first of some lines, which a full device or a closed pipe refuses.
pub(crate) fn undumped(headers: &[u8]) -> Error {
    let end = headers.iter().position(|b| *b == b'\n');
    unsent(end.map_or(headers.len(), |end| end + 1))
}
impl Write for Sink<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.open(data.len())?;
        if self.skip > 0 && !data.is_empty() {
            let count = usize::try_from(self.skip).map_or(data.len(), |n| n.min(data.len()));
            self.skip -= count as u64;
            self.skipped = true;
            return Ok(count);
        }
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
                self.sent = self.sent.saturating_add(n);
                Ok(n)
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Err(error),
            Err(error) => {
                // The original gathers a short text, and tells nobody that its reader left early.
                let gone = self.name.is_none() && error.kind() == io::ErrorKind::BrokenPipe;
                let short = self.sent.saturating_add(data.len()) < 4096;
                self.failed = Some(match gone && short && !self.opts.lacks("buffer") {
                    true => (23, ""),
                    false => refused(data.len()),
                });
                Err(error)
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match &mut self.out {
            Some(Out::File(file)) => file.flush(),
            // This waits for the end of the meter.
            _ => Ok(()),
        }
    }
}

/// Open a file, and empty it if it is there. A server can reply before it has
/// all of a request, so what the request still takes from the file stays.
fn create(name: &OsStr) -> io::Result<File> {
    if let Ok(there) = std::fs::metadata(name) {
        body::save(name.as_ref(), &there)?;
    }
    File::create(name)
}

/// Make the directories that a file needs, for --create-dirs.
pub(crate) fn directories(opts: &Options, path: &OsStr) -> io::Result<()> {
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
pub(crate) fn side(opts: &Options, name: &[u8]) -> io::Result<Box<dyn Write + Send>> {
    use std::os::unix::ffi::OsStrExt;
    Ok(if name == b"-" {
        bu_sys::stdout_ready()?;
        Box::new(Page::new(opts))
    } else {
        let name = OsStr::from_bytes(name);
        directories(opts, name)?;
        Box::new(create(name)?)
    })
}
