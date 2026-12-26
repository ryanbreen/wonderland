//! The kernel's messages on Linux.
//!
//! The kernel gives each line of /proc/kmsg to one reader and once only, so that what an
//! earlier run has forwarded does not come again.
use bu_sys::signal::{sigaction, Sigaction, SIGINT, SIGQUIT, SIGTERM};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::fs::{OpenOptionsExt, PermissionsExt},
    },
};

const SOURCE: &str = "/proc/kmsg";
const PID_FILE: &str = "/run/klogd.pid";

/// The process ID file. Its lock keeps a second program from taking half of the lines.
pub struct Running(Option<File>);
impl Running {
    /// A place that the user may not write is no error.
    pub fn claim() -> io::Result<Self> {
        let mut options = File::options();
        options.write(true).create(true).truncate(false).mode(0o644);
        options.custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32);
        let Ok(file) = options.open(PID_FILE) else {
            return Ok(Self(None));
        };
        match bu_sys::lock_exclusive(file.as_fd()) {
            Ok(()) => Ok(Self(Some(file))),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                Err(io::Error::new(e.kind(), "Already running."))
            }
            Err(e) => Err(e),
        }
    }

    /// Give each line with its priority to `send`, until a signal ends the program.
    pub fn follow(
        mut self,
        mut send: impl FnMut(usize, &[u8]) -> io::Result<()>,
    ) -> io::Result<u8> {
        let mut options = File::options();
        options
            .read(true)
            .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32);
        let mut source = options.open(SOURCE).map_err(|e| {
            let reason = bu_diag::file_error(&e);
            io::Error::new(e.kind(), format!("{SOURCE}: {reason}"))
        })?;
        const ENDS: [i32; 3] = [SIGTERM, SIGINT, SIGQUIT];
        for signal in ENDS {
            sigaction(signal, Some(&Sigaction::counted()), None)?;
        }
        if let Some(file) = &mut self.0 {
            file.set_len(0)?;
            file.set_permissions(fs::Permissions::from_mode(0o644))?;
            writeln!(file, "{}", std::process::id())?;
        }
        let mut bytes = [0; 8192];
        let mut part = Vec::new();
        while ENDS.iter().all(|&n| bu_sys::handlers::caught(n) == 0) {
            // A signal ends the wait, or comes just before it and is seen after ten seconds.
            match bu_sys::terminal::poll_inputs(&[source.as_fd()], 10_000) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                ready => ready?,
            };
            match source.read(&mut bytes) {
                Ok(0) => break,
                Ok(n) => part.extend_from_slice(&bytes[..n]),
                Err(e) => match e.kind() {
                    // Nothing yet, or the ring went on past this reader.
                    io::ErrorKind::WouldBlock
                    | io::ErrorKind::Interrupted
                    | io::ErrorKind::BrokenPipe => continue,
                    _ => return Err(e),
                },
            }
            while let Some(end) = part.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = part.drain(..=end).collect();
                let (priority, text) = split(&line[..end]);
                send(priority, text)?;
            }
        }
        Ok(0)
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if self.0.is_some() {
            let _ = fs::remove_file(PID_FILE);
        }
    }
}

/// The priority before a line, or kern.info where it has none.
fn split(line: &[u8]) -> (usize, &[u8]) {
    let read = || {
        let rest = line.strip_prefix(b"<")?;
        let end = rest.iter().position(|&b| b == b'>')?;
        let number = std::str::from_utf8(&rest[..end]).ok()?.parse().ok()?;
        (number < 192).then_some((number, &rest[end + 1..]))
    };
    read().unwrap_or((6, line))
}

#[test]
fn a_line_has_its_priority_first() {
    assert_eq!(split(b"<4>[    1.5] a <b>"), (4, &b"[    1.5] a <b>"[..]));
    assert_eq!(split(b"<30>x"), (30, &b"x"[..]));
    assert_eq!(split(b"<192>x"), (6, &b"<192>x"[..]));
    assert_eq!(split(b"plain"), (6, &b"plain"[..]));
}
