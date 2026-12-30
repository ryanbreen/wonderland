//! The built-ins of `enable -f`. Bash comes with their like as compiled files, which a program
//! can load. This one loads no files and has them itself. Each runs in the process of the shell,
//! so it ends nothing, and leaves the folder, the mask, and the descriptors as they were.
mod accept;
mod copy;
mod files;
mod finfo;
mod lists;
mod names;
mod people;
mod print;
mod seq;
mod stat;
mod times;

use bu_shell::loadable::{loadable, Bytes, Flow, Loadable, Shell};
use std::{ffi::OsStr, io, os::unix::ffi::OsStrExt, path::Path};

pub static TABLE: &[Loadable] = &[
    accept::ACCEPT,
    lists::ASORT,
    names::BASENAME,
    copy::CAT,
    lists::CSV,
    lists::CUT,
    names::DIRNAME,
    lists::DSV,
    loadable(
        "false",
        |_, _| Ok(1),
        "false",
        "Fail.",
        "Exit status:\nAlways 1.\n",
    )
    .plain(),
    finfo::FDFLAGS,
    finfo::FINFO,
    print::GETCONF,
    copy::HEAD,
    people::ID,
    files::LN,
    people::LOGNAME,
    files::MKDIR,
    files::MKFIFO,
    files::MKTEMP,
    names::PATHCHK,
    print::PRINT,
    print::PRINTENV,
    print::PUSH,
    names::REALPATH,
    files::RM,
    files::RMDIR,
    seq::SEQ,
    people::SETPGID,
    times::SLEEP,
    stat::STAT,
    times::STRFTIME,
    times::SYNC,
    copy::TEE,
    loadable(
        "true",
        |_, _| Ok(0),
        "true",
        "Succeed.",
        "Exit status:\nAlways 0.\n",
    )
    .plain(),
    people::TTY,
    people::UNAME,
    files::UNLINK,
    people::WHOAMI,
];

fn path(name: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(name))
}

fn reason(error: &io::Error) -> String {
    bu_diag::file_error(error)
}

/// Write a message, which names the command, the script, and the line. Gives the status 1.
fn fail(shell: &Shell, parts: &[&[u8]]) -> i32 {
    shell.error(&parts.concat());
    1
}

/// The same for a call that failed.
fn failed(shell: &Shell, parts: &[&[u8]], error: &io::Error) -> i32 {
    shell.error_about(&parts.concat(), &reason(error));
    1
}

/// A message without the script and the line, as some of these have it.
fn tell(shell: &Shell, parts: &[&[u8]]) {
    shell.error_text(&[&parts.concat()[..], b"\n"].concat());
}

/// The status of a built-in that a signal ended.
fn stopped(shell: &Shell) -> i32 {
    128 + shell.traps.interrupting_work().unwrap_or(0)
}

fn is_stop(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Interrupted
}

/// The options without a value, as one set of letters.
fn has(options: &[(u8, &[u8])], letter: u8) -> bool {
    options.iter().any(|(own, _)| *own == letter)
}

/// The value of the last option of a letter.
fn value<'a>(options: &[(u8, &'a [u8])], letter: u8) -> Option<&'a [u8]> {
    let mut all = options.iter().rev();
    all.find(|(own, _)| *own == letter).map(|(_, value)| *value)
}

/// The most common end: one line of text.
fn line(shell: &Shell, name: &str, text: &[u8]) -> Flow<i32> {
    let line: Bytes = [text, b"\n"].concat();
    bu_shell::loadable::write_out(shell, name.as_bytes(), &line)
}

/// Read the options of a command, or end with the status after a wrong one.
macro_rules! options {
    ($shell:expr, $args:expr, $known:expr, $line:expr) => {
        match bu_shell::loadable::read_options($shell, $args, $known, $line) {
            Ok(found) => found,
            Err(status) => return Ok(status),
        }
    };
}
use options;
