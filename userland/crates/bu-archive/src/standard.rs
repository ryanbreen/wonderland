//! Standard output, for listings, extracted text, and archives named `-`.
use super::Options;
use std::io::{self, IsTerminal, Write};

/// An archive in a file, whose write errors have the name of the file.
pub(crate) struct Sink<W> {
    inner: W,
    /// For tar. The reference's cpio names no file.
    name: Option<String>,
}
impl<W> Sink<W> {
    pub fn new(o: &Options, inner: W) -> Self {
        let name = String::from_utf8_lossy(&o.archive);
        Self {
            inner,
            name: o.tar.then(|| name.into_owned()),
        }
    }
}
impl<W: Write> Write for Sink<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.inner.write(bytes).map_err(|e| match &self.name {
            _ if e.kind() == io::ErrorKind::Interrupted => e,
            Some(name) => unwritten(name, &e),
            None => io::Error::new(
                e.kind(),
                format!("write error: {}", bu_diag::file_error(&e)),
            ),
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
fn unwritten(name: &str, error: &io::Error) -> io::Error {
    let reason = bu_diag::file_error(error);
    let text =
        format!("{name}: Cannot write: {reason}\ntar: Error is not recoverable: exiting now");
    io::Error::new(error.kind(), text)
}

/// A closed or failing standard output is an error here, in the reference's words.
pub(crate) struct Stdout {
    out: bu_sys::Shown,
    tar: bool,
    archive: bool,
    data: bool,
}
impl Stdout {
    /// For names.
    pub fn text(tar: bool) -> Self {
        Self {
            out: bu_sys::stdout(),
            tar,
            archive: false,
            data: false,
        }
    }
    /// For the data of members, whose names go before the error.
    pub fn data(tar: bool) -> Self {
        Self {
            data: tar,
            ..Self::text(tar)
        }
    }
    /// For an archive.
    pub fn archive(tar: bool) -> Self {
        Self {
            archive: true,
            ..Self::text(tar)
        }
    }
    pub fn is_terminal(&self) -> bool {
        io::stdout().is_terminal()
    }
    fn failure(&self, error: io::Error) -> io::Error {
        let reason = bu_diag::file_error(&error);
        let closed = error.raw_os_error() == Some(bu_sys::errno::EBADF);
        let text = match (self.tar, self.archive) {
            (true, false) if self.data => format!("Cannot write: {reason}"),
            (true, false) => "stdout: write error".into(),
            (true, true) => return unwritten("-", &error),
            (false, true) if closed => format!("standard output is closed: {reason}"),
            (false, _) => format!("write error: {reason}"),
        };
        io::Error::new(error.kind(), text)
    }
}
impl Write for Stdout {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Std's handle hides that the descriptor is closed.
        let written = bu_sys::stdout_ready().and_then(|()| {
            if self.archive {
                // Std's handle would split each record after its last newline.
                bu_sys::DataOutput.write(bytes)
            } else {
                self.out.write(bytes)
            }
        });
        written.map_err(|e| self.failure(e))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush().map_err(|e| self.failure(e))
    }
}
