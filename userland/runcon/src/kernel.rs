//! What the kernel says about security contexts, and how it runs a command.
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

use super::EINVAL;

/// What the command asks of the kernel. Contexts have no NUL at their end.
pub trait Kernel {
    /// The calling process's context.
    fn current(&mut self) -> io::Result<Vec<u8>>;
    /// Whether the kernel runs SELinux.
    fn selinux(&mut self) -> bool;
    /// The context of a file, as named.
    fn file(&mut self, path: &OsStr) -> io::Result<Vec<u8>>;
    /// The context of a process in `from` that runs a file with context `file`.
    fn transition(&mut self, from: &[u8], file: &[u8]) -> io::Result<Vec<u8>>;
    /// Whether the policy has this context.
    fn check(&mut self, context: &[u8]) -> io::Result<()>;
    /// Take this context at the next execve(2).
    fn set(&mut self, context: &[u8]) -> io::Result<()>;
    /// Become the command. This returns only when that fails.
    fn run(&mut self, command: &OsStr, args: &[&OsStr]) -> io::Error;
}

pub struct System;

/// Where the kernel answers questions about its policy.
const POLICY: &str = "/sys/fs/selinux";

fn without_nul(mut text: Vec<u8>) -> Vec<u8> {
    while text.last().is_some_and(|&b| b == 0 || b == b'\n') {
        text.pop();
    }
    text
}

fn invalid() -> io::Error {
    io::Error::from_raw_os_error(EINVAL)
}

/// The number that the policy has for processes.
fn process_class() -> io::Result<u16> {
    let text = fs::read_to_string(Path::new(POLICY).join("class/process/index"))?;
    text.trim().parse().map_err(|_| invalid())
}

impl Kernel for System {
    fn current(&mut self) -> io::Result<Vec<u8>> {
        // proc(5): a kernel without a security module refuses this read, and
        // Breenix and macOS have no such file.
        let context = fs::read("/proc/self/attr/current").map(without_nul);
        match context {
            Ok(context) if !context.is_empty() => Ok(context),
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Err(invalid()),
        }
    }

    fn selinux(&mut self) -> bool {
        Path::new(POLICY).join("enforce").exists()
    }

    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    fn file(&mut self, path: &OsStr) -> io::Result<Vec<u8>> {
        let mut context = vec![0; 65536];
        let length = bu_xattr::native::get(Path::new(path), false, b"security.selinux", &mut context)?;
        context.truncate(length);
        Ok(without_nul(context))
    }
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    fn file(&mut self, _: &OsStr) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn transition(&mut self, from: &[u8], file: &[u8]) -> io::Result<Vec<u8>> {
        let mut create = File::options().read(true).write(true).open(Path::new(POLICY).join("create"))?;
        let class = process_class()?.to_string();
        create.write_all(&[from, file, class.as_bytes()].join(&b' '))?;
        let mut answer = Vec::new();
        create.read_to_end(&mut answer)?;
        Ok(without_nul(answer))
    }

    fn check(&mut self, context: &[u8]) -> io::Result<()> {
        // One write is one question.
        let question = [context, b"\0"].concat();
        File::options().write(true).open(Path::new(POLICY).join("context"))?.write_all(&question)
    }

    fn set(&mut self, context: &[u8]) -> io::Result<()> {
        bu_privilege::set_label(&[context, b"\0"].concat())
    }

    fn run(&mut self, command: &OsStr, args: &[&OsStr]) -> io::Error {
        execute(command, args, std::env::var_os("PATH").as_deref())
    }
}

/// Execute a command as execvp(3) does. Each file on the path is tried in turn,
/// so the shell gets the very file that the kernel found to be no program, and
/// not one that this process may not execute.
pub(super) fn execute(command: &OsStr, args: &[&OsStr], path: Option<&OsStr>) -> io::Error {
    let named = command.as_encoded_bytes().contains(&b'/') || command.is_empty();
    let files: Vec<PathBuf> = if named {
        vec![command.into()]
    } else {
        // An empty place on the path is the current directory.
        let places = std::env::split_paths(path.unwrap_or(OsStr::new("/bin:/usr/bin")));
        let place = |p: PathBuf| if p.as_os_str().is_empty() { ".".into() } else { p };
        places.map(|p| place(p).join(command)).collect()
    };
    let mut reason = io::Error::from(io::ErrorKind::NotFound);
    for file in files {
        let mut direct = Command::new(&file);
        let error = bu_sys::preserve_sigpipe(direct.arg0(command).args(args)).exec();
        if error.raw_os_error() == Some(bu_sys::errno::ENOEXEC) {
            // POSIX: a file that the kernel cannot run is a script for the shell.
            let mut shell = Command::new("/bin/sh");
            return bu_sys::preserve_sigpipe(shell.arg(&file).args(args)).exec();
        }
        // The search goes on after these, and a refusal is the reason to give.
        match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                if reason.kind() == io::ErrorKind::PermissionDenied => {}
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::PermissionDenied => {
                reason = error;
            }
            _ => return error,
        }
    }
    reason
}
