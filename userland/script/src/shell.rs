//! The shell that SHELL names, for a recording and for a live replay.
use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt, process::CommandExt},
    path::Path,
    process::Command,
};

/// SHELL, or /bin/sh. The account's shell in /etc/passwd plays no part, as in util-linux.
pub(crate) fn name() -> OsString {
    env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into())
}

/// Run `shell`, or the program of that name in PATH when the file is not there.
pub(crate) fn command(shell: &OsStr) -> Command {
    let there = fs::metadata(shell).is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
    let name = Path::new(shell).file_name().unwrap_or(shell);
    let mut command = Command::new(if there { shell } else { name });
    command.arg0(name);
    command
}

/// What the session shows, and records, when `program` cannot start.
pub(crate) fn failure(ours: &str, program: &OsStr, error: &io::Error) -> Vec<u8> {
    let reason = bu_diag::file_error(error);
    let parts = [ours.as_bytes(), b": failed to execute ", program.as_bytes()];
    [
        &parts.concat(),
        b": ".as_slice(),
        reason.as_bytes(),
        b"\r\n",
    ]
    .concat()
}
