//! The sessions of systemd-logind, for a system whose utmp(5) nobody writes.
//!
//! systemd-logind(8) keeps a file for each session in /run/systemd/sessions, named after
//! the session, whose lines are the fields that sd_session_is_active(3) and
//! org.freedesktop.login1(5) describe. Which fields, sessions, and files count was found
//! by running Debian 13's who, users, pinky, w, uptime, top, and wall over files that
//! differ in one point each.
use crate::{Record, USER};
use std::{fs, io::Read, os::unix::ffi::OsStrExt, path::Path};

pub const SESSIONS: &str = "/run/systemd/sessions";

/// What a damaged or hostile file can make a command read.
const LIMIT: u64 = 64 * 1024;

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub user: Vec<u8>,
    pub class: Vec<u8>,
    pub seat: Vec<u8>,
    pub line: Vec<u8>,
    pub host: Vec<u8>,
    pub remote_user: Vec<u8>,
    /// The process that registered the session, or 0.
    pub leader: i32,
    /// Microseconds since the epoch, as sd_session_get_start_time(3) gives them.
    pub started: u64,
}

impl Session {
    pub fn parse(text: &[u8]) -> Self {
        let mut session = Self::default();
        for line in text.split(|&b| b == b'\n') {
            let Some(at) = line.iter().position(|&b| b == b'=') else {
                continue;
            };
            let value = unquote(&line[at + 1..]);
            let number = || std::str::from_utf8(&value).ok().and_then(|s| s.parse::<u64>().ok());
            match line[..at].trim_ascii() {
                b"USER" => session.user = value,
                b"CLASS" => session.class = value,
                b"SEAT" => session.seat = value,
                b"TTY" => session.line = value,
                b"REMOTE_HOST" => session.host = value,
                b"REMOTE_USER" => session.remote_user = value,
                b"LEADER" => {
                    session.leader = number().and_then(|n| i32::try_from(n).ok()).unwrap_or(0);
                }
                b"REALTIME" => session.started = number().unwrap_or(0),
                _ => {}
            }
        }
        session
    }

    /// Whether a person is logged in: w, uptime, and top count the classes whose names
    /// begin with "user", and leave greeters, lock screens, and background jobs out.
    pub fn login(&self) -> bool {
        self.class.starts_with(b"user") && !self.user.is_empty()
    }

    /// The row that w shows: one for a session, with an empty line when it has no terminal.
    pub fn record(&self) -> Record {
        Record {
            kind: USER,
            pid: self.leader,
            line: self.line.clone(),
            user: self.user.clone(),
            host: self.host.clone(),
            seconds: (self.started / 1_000_000) as i64,
            micros: (self.started % 1_000_000) as i64,
            ..Record::default()
        }
    }

    /// The rows that who, users, and pinky show: one for the seat, and one for the
    /// terminal. The per-user service manager is no login.
    pub fn records(&self) -> Vec<Record> {
        if self.user.is_empty() || self.class.starts_with(b"manager") {
            return Vec::new();
        }
        let mut row = self.record();
        if !self.host.is_empty() && !self.remote_user.is_empty() {
            row.host = [&self.remote_user, b"@".as_slice(), &self.host].concat();
        }
        [&self.seat, &self.line]
            .into_iter()
            .filter(|line| !line.is_empty())
            .map(|line| Record {
                line: line.clone(),
                ..row.clone()
            })
            .collect()
    }
}

/// A value as systemd's environment files quote it: single or double quotation marks
/// around it, and a backslash before a character that stands for itself.
fn unquote(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut quote = None;
    let mut bytes = text.trim_ascii().iter().copied();
    while let Some(b) = bytes.next() {
        match (b, quote) {
            (b'\\', None | Some(b'"')) => out.extend(bytes.next()),
            (b'"' | b'\'', None) => quote = Some(b),
            (b, Some(q)) if b == q => quote = None,
            _ => out.push(b),
        }
    }
    out
}

/// Every session in a directory such as [`SESSIONS`], in the directory's order, as
/// sd_get_sessions(3) gives them, or None when there is no such directory. A session's
/// name has only letters and digits, which passes over the files that logind is still
/// writing and its pipes.
pub fn read(directory: &Path) -> Option<Vec<Session>> {
    let entries = fs::read_dir(directory).ok()?;
    Some(
        entries
            .filter_map(Result::ok)
            .filter(|e| {
                let name = e.file_name();
                name.as_bytes().iter().all(u8::is_ascii_alphanumeric)
                    && e.file_type().is_ok_and(|kind| kind.is_file())
            })
            .filter_map(|e| {
                let mut text = Vec::new();
                // A session that ends while we read leaves no file.
                fs::File::open(e.path()).ok()?.take(LIMIT).read_to_end(&mut text).ok()?;
                Some(Session::parse(&text))
            })
            .collect(),
    )
}

/// proc_stat(5) btime, the boot record that utmp(5) would hold.
#[cfg(not(any(target_os = "freebsd", target_os = "macos")))]
pub(crate) fn boot() -> Option<Record> {
    let text = fs::read_to_string("/proc/stat").ok()?;
    let seconds = text.lines().find_map(|l| l.strip_prefix("btime "))?;
    Some(Record {
        kind: crate::BOOT,
        line: b"~".to_vec(),
        user: b"reboot".to_vec(),
        seconds: seconds.trim().parse().ok()?,
        ..Record::default()
    })
}
