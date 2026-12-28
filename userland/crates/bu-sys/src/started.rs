//! This program, started once more.
use std::{ffi::OsStr, io, os::unix::process::CommandExt, process::Command};

/// This program once more, called `name`, for a server that goes on in the background or that
/// does each piece of its work in a process of its own.
///
/// A file that was replaced while it ran is used as it was, so that both processes are of one
/// version.
pub fn again(name: impl AsRef<OsStr>) -> io::Result<Command> {
    let path = std::env::current_exe()?;
    // The path of a file that was replaced ends in " (deleted)", and nothing has it. A process
    // that is started through the link is called "exe", so that is only for this case.
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    let path = if path.exists() { path } else { "/proc/self/exe".into() };
    let mut command = Command::new(path);
    command.arg0(name);
    Ok(command)
}
