//! What sftp(1) and scp(1) share: how they reach a server, find files there, and copy files and
//! folders with the protocol of `bu_ssh::sftp`.
#![forbid(unsafe_code)]

pub mod address;
pub mod copy;
pub mod line;
pub mod meter;
pub mod paths;
pub mod pipe;
pub mod reach;
pub mod stop;
pub mod tuning;

use bu_ssh::{log, sftp};
use std::{
    os::unix::ffi::OsStrExt,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        OnceLock,
    },
};

/// The server is gone. Nothing more can be done.
#[derive(Debug)]
pub struct Lost(pub bu_ssh::Error);
impl From<bu_ssh::Error> for Lost {
    fn from(error: bu_ssh::Error) -> Self {
        Self(error)
    }
}
/// No server was reached, and the user knows why.
#[derive(Debug)]
pub struct Told;
pub type Result<T> = std::result::Result<T, Lost>;
/// A server and the program that leads to it.
pub type Server = sftp::Sftp<pipe::Pipe>;

static NAME: OnceLock<&str> = OnceLock::new();
/// What stands in front of each message.
pub fn name(name: &'static str) {
    let _ = NAME.set(name);
}
/// Say an error or a warning.
pub fn say(text: &str) {
    let name = NAME.get().copied().unwrap_or_default();
    log::error(&format!("{name}{text}"));
}
static TELLS: AtomicBool = AtomicBool::new(false);
/// Whether each folder of a copy is told on standard output.
pub fn tell(tells: bool) {
    TELLS.store(tells, Relaxed);
}
fn tells() -> bool {
    TELLS.load(Relaxed)
}
/// A name for a message or a list, with octal numbers for what a terminal could act on.
pub fn shown(name: &[u8]) -> String {
    let mut text = String::with_capacity(name.len());
    for chunk in name.utf8_chunks() {
        for letter in chunk.valid().chars() {
            match letter.is_control() {
                true => text += &format!("\\{:03o}", u32::from(letter)),
                false => text.push(letter),
            }
        }
        for byte in chunk.invalid() {
            text += &format!("\\{byte:03o}");
        }
    }
    text
}
/// The same for a path on this computer.
pub fn local(path: &Path) -> String {
    shown(path.as_os_str().as_bytes())
}

/// What a status of the server means, in the words of this system. Anything else that ended a
/// request is the end of the session.
pub fn why(error: sftp::Error) -> Result<&'static str> {
    match error {
        sftp::Error::Ssh(error) => Err(Lost(error)),
        sftp::Error::Status(code) => Ok(match code {
            4 => "Failure",
            8 => "Operation unsupported",
            code => sftp::text(code),
        }),
    }
}
/// Whether a request was done. If not, the reason is told after the words of `what`.
pub fn did<T>(done: sftp::Result<T>, what: impl FnOnce() -> String) -> Result<Option<T>> {
    match done {
        Ok(value) => Ok(Some(value)),
        Err(error) => {
            let why = why(error)?;
            say(&format!("{}: {why}", what()));
            Ok(None)
        }
    }
}
/// The most that the server says one request can read or write. A larger one could end the session.
fn most(server: &mut Server) -> Result<Option<usize>> {
    if !server.has(sftp::Extra::Limits) {
        return Ok(None);
    }
    match server.limits() {
        // A message holds a kilobyte of other things at most.
        Ok([whole, reads, writes, _]) => {
            let limits = [whole.saturating_sub(1024), reads, writes];
            let least = limits.into_iter().filter(|limit| *limit > 0).min();
            Ok(least.map(|least| usize::try_from(least).unwrap_or(usize::MAX)))
        }
        Err(error) => {
            why(error)?;
            Ok(None)
        }
    }
}
