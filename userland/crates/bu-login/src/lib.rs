//! The programs that begin a session: agetty asks for a name, login and su
//! authenticate, and sulogin and vlock guard a console. They share the
//! accounts library's one session path, the timed prompt, and the records of
//! utmp(5). Interfaces follow the util-linux and vlock manuals.
#![forbid(unsafe_code)]
mod config;
pub mod getty;
pub mod input;
pub mod job;
mod issue;
pub mod launch;
pub mod session;
pub mod login;
mod proxy;
pub mod su;
pub mod sulogin;
pub mod taps;
pub mod vlock;

/// termios(3) flags that bu_sys::terminal does not name, in the Linux layout
/// that Breenix shares and the BSD layout of macOS and FreeBSD.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod tflag {
    pub const IXOFF: u32 = 0x1000;
    pub const ECHOKE: u32 = 0x800;
    pub const HUPCL: u32 = 0x400;
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
mod tflag {
    pub const IXOFF: u32 = 0x400;
    pub const ECHOKE: u32 = 1;
    pub const HUPCL: u32 = 0x4000;
}

use bu_opt::{Parsed, Spec};
use bu_accounts as accounts;
use bu_crypt::By;
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};

/// Why a program that checks passwords does nothing on macOS.
pub const UNSUPPORTED: &str = "not supported on macOS, where passwords and sessions belong to Apple's own login system";

const ROOT: &str = "/";
fn root() -> &'static Path {
    Path::new(ROOT)
}

/// Whether the line, a name under /dev, is a virtual console.
fn virtual_console(line: &[u8]) -> bool {
    line == b"console"
        || line
            .strip_prefix(b"tty")
            .is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit))
}

/// The terminal type of a line when nothing names one: agetty(8)'s for a
/// virtual console, and what the reference gives login on any other line.
fn default_term(line: &[u8]) -> &'static str {
    match virtual_console(line) {
        true if cfg!(target_os = "breenix") => "breenix",
        true => "linux",
        false => "vt102",
    }
}

/// One diagnostic line. Operands keep their bytes.
fn complain(name: &str, parts: &[&[u8]]) {
    let mut line = [name.as_bytes(), b": "].concat();
    line.extend(parts.concat());
    line.push(b'\n');
    let _ = io::stderr().lock().write_all(&line);
}

/// A file read whole for a lookup. Like the accounts library, refuse one over
/// 1 MiB, so that no answer comes from a part of it.
fn database(path: &Path) -> io::Result<Vec<u8>> {
    const LIMIT: u64 = 1024 * 1024;
    let mut data = Vec::new();
    let file = std::fs::File::open(path)?;
    file.take(LIMIT + 1).read_to_end(&mut data)?;
    if data.len() as u64 > LIMIT {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(data)
}

/// `WHAT: 'OPERAND'`, with the operand's own bytes.
fn quoted(what: &str, operand: &[u8]) -> Vec<u8> {
    [what.as_bytes(), b": '", operand, b"'"].concat()
}
/// `OPERAND: REASON`, with the operand's own bytes.
fn failed(operand: &[u8], error: &io::Error) -> Vec<u8> {
    [operand, b": ", bu_diag::file_error(error).as_bytes()].concat()
}

fn parse<'a>(
    name: &str,
    version: &str,
    help: &str,
    specs: &[Spec],
    args: &'a [OsString],
) -> Result<Parsed<'a>, ExitCode> {
    let diag = bu_diag::Diagnostics(name);
    let parsed = bu_opt::getopt_native(specs, args).map_err(|e| diag.usage_os(&e, 1))?;
    for option in &parsed.options {
        match option.name {
            "help" => return Err(diag.report_help(help, 0)),
            "version" => return Err(diag.report_version(version, 0)),
            _ => {}
        }
    }
    Ok(parsed)
}
fn has(parsed: &Parsed, name: &str) -> bool {
    parsed.options.iter().any(|o| o.name == name)
}
fn value<'a>(parsed: &Parsed<'a>, name: &str) -> Option<&'a OsStr> {
    parsed.options.iter().rev().find(|o| o.name == name)?.value
}
fn decimal(text: &OsStr) -> Option<u64> {
    let text = text.to_str()?;
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// One line in the authentication log.
fn log(
    program: &str,
    user: &str,
    target: &str,
    tty: &str,
    refused: Option<&str>,
    cmd: &str,
) -> accounts::Result<()> {
    accounts::log(
        root(),
        &accounts::session::Record {
            program,
            user,
            target,
            tty,
            refused,
            cmd,
        },
    )
}

/// Spend the time of the password checks that a refused attempt did not make.
/// An account's hash is checked here or by the system's library, and a missing
/// account's by nobody. With both checks behind each refusal, its timing does
/// not tell the three apart, at the costs that passwd here and Debian's use.
fn decoy(password: &[u8], done: Option<By>) {
    // A hash of a random password that was not kept, by Debian's mkpasswd.
    const YESCRYPT: &[u8] =
        b"$y$j9T$imK9qJcijVEjL24UZNBE81$uxo7urtYxDPbXrIzaNjK4oNhUY76Oh6w2Yiwyz6w9z5";
    if done != Some(By::Own) {
        let setting = format!("$6$rounds={}$wonderlanddecoy.", bu_crypt::DEFAULT_ROUNDS);
        let _ = bu_crypt::crypt(password, &setting);
    }
    if done != Some(By::System) {
        let _ = bu_crypt::check(YESCRYPT, password);
    }
}

/// Ask for a new password twice and store it. `old` has authenticated the
/// account. On an error the old password stays.
fn renew(
    input: &input::Input<'_>,
    account: &accounts::Account,
    old: &session::Secret,
) -> Result<(), input::Stop> {
    let first = input.secret(b"New password: ")?;
    if first.0 != input.secret(b"Retype new password: ")?.0 {
        return Err(input::Stop::Failed("the passwords do not match".into()));
    }
    bu_shadow::renew(&account.name, old, &first).map_err(input::Stop::Failed)
}

fn bytes(text: &OsStr) -> &[u8] {
    text.as_bytes()
}
