//! Standard output, for listings, extracted text, and archives named `-`.
use std::io::{self, IsTerminal, StdoutLock, Write};

/// A closed or failing standard output is an error here, in the reference's words.
pub(crate) struct Stdout {
    out: StdoutLock<'static>,
    tar: bool,
    archive: bool,
}
impl Stdout {
    /// For names and file data.
    pub fn text(tar: bool) -> Self {
        Self { out: io::stdout().lock(), tar, archive: false }
    }
    /// For an archive.
    pub fn archive(tar: bool) -> Self {
        Self { archive: true, ..Self::text(tar) }
    }
    pub fn is_terminal(&self) -> bool {
        self.out.is_terminal()
    }
    fn failure(&self, error: io::Error) -> io::Error {
        let reason = bu_diag::file_error(&error);
        let closed = error.raw_os_error() == Some(bu_sys::errno::EBADF);
        let text = match (self.tar, self.archive) {
            (true, false) => "stdout: write error".into(),
            (true, true) => {
                format!("-: Cannot write: {reason}\ntar: Error is not recoverable: exiting now")
            }
            (false, true) if closed => format!("standard output is closed: {reason}"),
            (false, _) => format!("write error: {reason}"),
        };
        io::Error::new(error.kind(), text)
    }
}
impl Write for Stdout {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Std's handle hides that the descriptor is closed.
        let written = bu_sys::stdout_ready().and_then(|()| self.out.write(bytes));
        written.map_err(|e| self.failure(e))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush().map_err(|e| self.failure(e))
    }
}
