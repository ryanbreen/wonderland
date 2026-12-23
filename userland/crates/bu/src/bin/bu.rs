#![forbid(unsafe_code)]
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::os::unix::{ffi::OsStrExt, fs::symlink};
use std::path::Path;
use std::process::ExitCode;

enum Pipe {
    Default,
    Ignore,
    Inherit,
}

type Entry = fn(std::vec::IntoIter<OsString>) -> ExitCode;
// Invoked name, family, startup disposition, and argv-aware entry.
type Command = (&'static str, &'static str, Pipe, Entry);
include!("../table.rs");

/// The names that this project or a Linux system installs set-user-ID or
/// set-group-ID. --install leaves them out unless --privileged asks for them.
const PRIVILEGED: &[&str] = &[
    "chage",
    "chfn",
    "chsh",
    "crontab",
    "expiry",
    "gpasswd",
    "mount",
    "newgidmap",
    "newgrp",
    "newuidmap",
    "passwd",
    "sg",
    "su",
    "sudo",
    "umount",
    "wall",
    "write",
];

fn main() -> ExitCode {
    // One file holds every command, so a set-user-ID bit meant for sudo would
    // also cover cp and the shell. The separate programs may have the bit.
    let (real, effective) = bu_sys::user_ids();
    if real != effective || bu_sys::real_gid() != bu_sys::effective_gid() {
        let _ = io::stderr().write_all(
            b"bu: refusing to run set-user-ID or set-group-ID, because this file holds every command\n",
        );
        return ExitCode::from(126);
    }
    let mut argv: Vec<_> = std::env::args_os().collect();
    let Some(path) = argv.first() else {
        return usage();
    };
    let mut name = Path::new(path).file_name().unwrap_or(path);
    // A nested flock can execute the staged binary via this literal path.
    #[cfg(target_os = "linux")]
    let resolved = (path == "/proc/self/exe").then(std::env::current_exe);
    #[cfg(target_os = "linux")]
    if let Some(Ok(exe)) = &resolved {
        name = exe.file_name().unwrap_or(name);
    }
    // login(1) starts a shell under its name after a dash, as in -psh.
    if let Some(rest) = name.as_bytes().strip_prefix(b"-") {
        name = OsStr::from_bytes(rest);
    }
    if name == "bu" {
        argv.remove(0);
        let Some(command) = argv.first() else {
            return usage();
        };
        match command.as_bytes() {
            b"--list" if argv.len() == 1 => return report(list()),
            b"--version" if argv.len() == 1 => return report(version()),
            b"--install" => {
                let Some((dir, options)) = argv[1..].split_first() else {
                    return usage();
                };
                let (mut hard, mut privileged) = (None, false);
                for option in options {
                    match option.as_bytes() {
                        b"--symlink" if hard.is_none() => hard = Some(false),
                        b"--hardlink" if hard.is_none() => hard = Some(true),
                        b"--privileged" if !privileged => privileged = true,
                        _ => return usage(),
                    }
                }
                return report(install(dir, hard.unwrap_or(false), privileged));
            }
            _ => name = command,
        }
    }
    if name == "sh" || name == "ash" {
        // psh(1) answers to both. They are not in --list, so --install does not
        // put another sh ahead of the system's.
        name = OsStr::new("psh");
    }
    let Some((_, _, pipe, entry)) = COMMANDS.iter().find(|(key, ..)| name == *key) else {
        let _ =
            io::stderr().write_all(&[b"bu: unknown command: ", name.as_bytes(), b"\n"].concat());
        return ExitCode::from(127);
    };
    // Keep later, option-dependent changes in the command (e.g. split).
    let result = match pipe {
        Pipe::Default => bu_sys::default_sigpipe(),
        Pipe::Ignore => bu_sys::ignore_sigpipe(),
        Pipe::Inherit => {
            bu_sys::restore_sigpipe();
            Ok(())
        }
    };
    if let Err(error) = result {
        return report(Err(error));
    }
    entry(argv.into_iter())
}

fn list() -> io::Result<()> {
    let mut out = io::stdout().lock();
    for (name, ..) in COMMANDS {
        writeln!(out, "{name}")?;
    }
    out.flush()
}

/// bu prints the release, and each command its own version.
fn version() -> io::Result<()> {
    let release = include_str!("../../../../CORE-RELEASE")
        .lines()
        .find(|line| !line.starts_with('#'))
        .unwrap_or_default();
    writeln!(io::stdout(), "{}", bu_diag::version_line("bu", release))
}

fn install(dir: &OsStr, hard: bool, privileged: bool) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let exe = if hard { exe.canonicalize()? } else { exe };
    let dir = Path::new(dir);
    fs::create_dir_all(dir)?;
    let wanted = |name: &str| privileged || !PRIVILEGED.contains(&name);
    for (name, ..) in COMMANDS.iter().filter(|(name, ..)| wanted(name)) {
        let dest = dir.join(name);
        let result = if hard {
            fs::hard_link(&exe, &dest)
        } else {
            symlink(&exe, &dest)
        };
        result.map_err(|e| io::Error::new(e.kind(), format!("{name}: {e}")))?;
    }
    let mut out = io::stdout().lock();
    if !privileged {
        writeln!(
            out,
            "Left out {} names that systems install set-user-ID or set-group-ID:\n  {}\n\
             Add --privileged to link them too. As links to bu, most of them work only for root.",
            PRIVILEGED.len(),
            PRIVILEGED.join(" ")
        )?;
    }
    writeln!(
        out,
        "Do not make bu or a link to it set-user-ID: it holds every command, and refuses to run that way."
    )?;
    out.flush()
}

fn report(result: io::Result<()>) -> ExitCode {
    if let Err(error) = result {
        let _ = writeln!(io::stderr(), "bu: {error}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn usage() -> ExitCode {
    let _ = io::stderr().write_all(b"Usage: bu COMMAND [ARG...]\n       bu --list\n       bu --version\n       bu --install DIR [--symlink|--hardlink] [--privileged]\n");
    ExitCode::from(2)
}
