//! What the service tools share: runit's option and error forms, account
//! lookups, TAI64N times, runsv's status record, and a wait for signals and
//! descriptors together. Written from the runit and daemontools man pages.
#![forbid(unsafe_code)]
pub mod account;
pub mod event;
pub mod server;
pub mod status;
pub mod tai;

use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

/// The status for an error that isn't in how the command was called.
pub const TROUBLE: u8 = 111;

/// The words these packages use for a failed system call.
pub fn reason(error: &io::Error) -> String {
    use io::ErrorKind::*;
    // ENOEXEC is 8 on every Unix this builds for (the libc crate).
    if error.raw_os_error() == Some(8) {
        return "exec format error".into();
    }
    match error.kind() {
        NotFound => "file does not exist",
        // EPERM is 1 on every Unix.
        PermissionDenied if error.raw_os_error() == Some(1) => "permission denied",
        PermissionDenied => "access denied",
        IsADirectory => "is a directory",
        NotADirectory => "not a directory",
        WouldBlock => "temporary failure",
        _ => return bu_diag::file_error(error).to_lowercase(),
    }
    .into()
}

/// Write one line to standard error in a single call, so lines from several
/// services on one terminal or log stay whole.
pub fn complain(parts: &[&[u8]]) {
    let mut line = parts.concat();
    line.push(b'\n');
    let _ = io::stderr().write_all(&line);
}

/// Why option parsing ended without a command to run.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    Help,
    Version,
    /// Without the command name, such as `illegal option -- x`.
    Bad(Vec<u8>),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options<'a> {
    pub given: Vec<(u8, Option<&'a OsStr>)>,
    pub operands: &'a [OsString],
}

/// Short options up to the first operand. The packages have no long options;
/// Wonderland adds --help and --version.
pub fn options<'a>(args: &'a [OsString], flags: &[u8], values: &[u8]) -> Result<Options<'a>, Stop> {
    let mut given = Vec::new();
    let mut at = 0;
    while let Some(word) = args.get(at) {
        let word = word.as_bytes();
        if word.len() < 2 || word[0] != b'-' {
            break;
        }
        at += 1;
        match word {
            b"--" => break,
            b"--help" => return Err(Stop::Help),
            b"--version" => return Err(Stop::Version),
            _ => (),
        }
        let mut cluster = &word[1..];
        while let Some((&option, rest)) = cluster.split_first() {
            cluster = rest;
            if flags.contains(&option) {
                given.push((option, None));
            } else if !values.contains(&option) {
                return Err(Stop::Bad([b"illegal option -- ", &[option][..]].concat()));
            } else if !rest.is_empty() {
                given.push((option, Some(OsStr::from_bytes(rest))));
                break;
            } else if let Some(value) = args.get(at) {
                given.push((option, Some(value)));
                at += 1;
            } else {
                return Err(Stop::Bad(
                    [b"option requires an argument -- ", &[option][..]].concat(),
                ));
            }
        }
    }
    Ok(Options {
        given,
        operands: &args[at..],
    })
}

/// Answer an option error, --help, or --version.
pub fn stop(
    name: &str,
    version: &str,
    usage: &str,
    help: &str,
    stop: Stop,
    status: u8,
) -> ExitCode {
    match stop {
        Stop::Help => bu_sys::finish(name, writeln!(io::stdout(), "Usage: {usage}\n{help}")),
        Stop::Version => bu_sys::finish(
            name,
            writeln!(io::stdout(), "{}", bu_diag::version_line(name, version)),
        ),
        Stop::Bad(message) => {
            complain(&[name.as_bytes(), b": ", &message]);
            wrong_use(usage, status)
        }
    }
}

/// runit's usage message: the line and an empty one.
pub fn wrong_use(usage: &str, status: u8) -> ExitCode {
    complain(&[b"usage: ", usage.as_bytes(), b"\n"]);
    status.into()
}

/// A plain decimal number, as every one of these packages reads it.
pub fn number(text: &OsStr) -> Option<u64> {
    let text = text.to_str()?;
    text.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse().ok())
        .flatten()
}

#[cfg(test)]
mod tests;
