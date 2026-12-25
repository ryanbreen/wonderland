//! What init is asked for, and the login records that it writes. telinit(8), halt(8),
//! reboot(8), poweroff(8), and shutdown(8) ask init through this crate. Breenix's init
//! answers on a socket, and Linux's reads a FIFO. Breenix's init also records boots and
//! level changes with it.
#![forbid(unsafe_code)]
use bu_utmp::{self as db, Record};
use std::{ffi::OsString, io, path::Path, process::ExitCode};

#[cfg(target_os = "linux")]
mod fifo;
#[cfg(target_os = "linux")]
use fifo as backend;
#[cfg(not(target_os = "linux"))]
mod socket;
#[cfg(not(target_os = "linux"))]
use socket as backend;
#[cfg(not(target_os = "linux"))]
pub use socket::send;

#[cfg(test)]
mod tests;

pub struct Records<'a> {
    live: &'a Path,
    history: &'a Path,
}
pub fn records() -> Records<'static> {
    Records {
        live: Path::new(db::LIVE),
        history: Path::new(db::HISTORY),
    }
}
fn system(kind: i16, user: &[u8], id: [u8; 4], pid: i32) -> Record {
    Record {
        kind,
        user: user.to_vec(),
        id,
        pid,
        line: b"~".to_vec(),
        seconds: db::now(),
        ..Record::default()
    }
}
impl Records<'_> {
    fn publish(&self, record: Record) -> io::Result<()> {
        db::update(self.live, &record)?;
        db::append(self.history, &record)
    }
    pub fn boot(&self) -> io::Result<()> {
        // Login readers run without privilege. Leave existing site policy
        // intact, and create new public databases before the first update.
        use std::os::unix::fs::OpenOptionsExt;
        for path in [self.live, self.history] {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o644)
                .open(path)
            {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
                _ => (),
            }
        }
        self.publish(system(db::BOOT, b"reboot", *b"~~\0\0", 0))
    }
    pub fn level(&self, previous: u8, current: u8) -> io::Result<()> {
        self.publish(system(
            db::RUN_LEVEL,
            b"runlevel",
            *b"rl\0\0",
            i32::from(u16::from_be_bytes([previous, current])),
        ))
    }
    pub fn sweep(&self, gone: impl Fn(i32) -> bool) -> io::Result<()> {
        db::sweep(self.live, self.history, gone)
    }
    pub fn shutdown(&self) -> io::Result<()> {
        // last(1) shows the release of the kernel, from where another host would stand.
        let release = bu_sys::system_fields().map(|fields| fields[2].as_encoded_bytes().to_vec());
        let record = Record {
            line: b"~~".to_vec(),
            host: release.unwrap_or_default(),
            ..system(db::RUN_LEVEL, b"shutdown", *b"~~\0\0", 0)
        };
        db::append(self.history, &record)
    }
}
pub fn reap() -> io::Result<()> {
    records().sweep(bu_sys::process_gone)
}

/// How the system goes down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stop {
    /// Halt, or turn the power off, as init is set up.
    Down,
    Halt,
    PowerOff,
    Restart,
    /// Leave one shell, for maintenance.
    Maintenance,
}

/// Whether an init that takes requests is there, before anything is announced.
pub fn ready() -> io::Result<()> {
    backend::ready()
}

/// The number of seconds that `-t` names.
pub fn seconds(word: &[u8]) -> Option<i32> {
    std::str::from_utf8(word)
        .ok()
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))?
        .parse()
        .ok()
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    client("init", argv)
}

pub fn client(name: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    backend::client(name, argv)
}
