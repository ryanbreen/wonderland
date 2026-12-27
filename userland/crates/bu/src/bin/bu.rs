#![forbid(unsafe_code)]
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::os::unix::{
    ffi::OsStrExt,
    fs::{symlink, MetadataExt},
};
use std::path::Path;
use std::process::ExitCode;

type Entry = fn(std::vec::IntoIter<OsString>) -> ExitCode;
// Invoked name, family, and argv-aware entry, which chooses the action of SIGPIPE.
type Command = (&'static str, &'static str, Entry);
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
    "sudoedit",
    "umount",
    "wall",
    "write",
];

/// The names that would break builds on macOS if they came before Apple's.
/// Apple's linker rejects the GNU archives that ar and ranlib write, and none of
/// these reads Mach-O files. --install leaves them out there unless
/// --object-tools asks for them.
const OBJECT_TOOLS: &[&str] = &[
    "ar", "nm", "objcopy", "objdump", "ranlib", "readelf", "size", "strip",
];

/// The names of the originals that two commands have names of their own beside. bu answers to
/// both, and --install links the originals' only if --original-names asks for them.
const ORIGINALS: &[(&str, &str)] = &[("nginx", "teapot"), ("certbot", "waxseal")];

const USAGE: &str = "\
Usage: bu COMMAND [ARG...]
       bu --list
       bu --help
       bu --version
       bu --install DIR [--symlink|--hardlink] [--privileged] [--object-tools]
                        [--original-names]
";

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
    // A program can start a command under any name, as exec -a does. A link that has the
    // name of a command says which one it is.
    let started = bu_sys::started_by();
    // For a relative path to a link FreeBSD tells the file that it leads to. That can be a
    // hard link for another command, such as grep for egrep, so the name given comes first.
    let sure = !cfg!(target_os = "freebsd") || started.as_deref().is_some_and(Path::is_symlink);
    let started = started.as_deref().and_then(Path::file_name);
    if sure || name != "bu" && find(name).is_none() {
        if let Some(own) = started.filter(|own| find(own).is_some()) {
            name = own;
        }
    }
    if name == "bu" {
        argv.remove(0);
        let Some(command) = argv.first() else {
            return usage();
        };
        // bu's own output stops quietly when a reader such as head(1) has enough.
        if command.as_bytes().starts_with(b"--") {
            if let Err(error) = bu_sys::default_sigpipe() {
                return report(Err(error));
            }
        }
        match command.as_bytes() {
            b"--help" if argv.len() == 1 => {
                return report(io::stdout().write_all(USAGE.as_bytes()))
            }
            b"--list" if argv.len() == 1 => return report(list()),
            b"--version" if argv.len() == 1 => return report(version()),
            b"--install" => {
                let Some((dir, options)) = argv[1..].split_first() else {
                    return usage();
                };
                let (mut hard, mut originals) = (None, false);
                let (mut privileged, mut object_tools) = (false, false);
                for option in options {
                    match option.as_bytes() {
                        b"--symlink" if hard.is_none() => hard = Some(false),
                        b"--hardlink" if hard.is_none() => hard = Some(true),
                        b"--privileged" if !privileged => privileged = true,
                        b"--object-tools" if !object_tools => object_tools = true,
                        b"--original-names" if !originals => originals = true,
                        _ => return usage(),
                    }
                }
                let object_tools = object_tools || !cfg!(target_os = "macos");
                return report(install(
                    Path::new(dir),
                    hard.unwrap_or(false),
                    privileged,
                    object_tools,
                    originals,
                ));
            }
            _ => name = command,
        }
    }
    let restricted = name == OsStr::from_bytes(RESTRICTED);
    let Some((_, _, entry)) = find(name) else {
        let _ =
            io::stderr().write_all(&[b"bu: unknown command: ", name.as_bytes(), b"\n"].concat());
        return ExitCode::from(127);
    };
    if restricted {
        // A link has this name, whatever name the program that started it gave.
        argv.insert(1, "--restricted".into());
    }
    entry(argv.into_iter())
}

/// The other name of bash(1), which starts it restricted. --install links it too.
const RESTRICTED: &[u8] = b"rbash";

/// The command of a name.
fn find(name: &OsStr) -> Option<&'static Command> {
    // psh(1) answers to both. They are not in --list, so --install does not
    // put another sh ahead of the system's.
    let name = match name.as_bytes() {
        b"sh" | b"ash" => OsStr::new("psh"),
        RESTRICTED => OsStr::new("bash"),
        _ => name,
    };
    let ours = ORIGINALS.iter().find(|(original, _)| name == *original);
    let name = ours.map_or(name, |(_, ours)| OsStr::new(ours));
    COMMANDS.iter().find(|(key, ..)| name == *key)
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

fn install(
    dir: &Path,
    hard: bool,
    privileged: bool,
    object_tools: bool,
    originals: bool,
) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let file = exe.canonicalize()?;
    let this = file.metadata()?;
    let place = dir.display();
    let failed = |e: io::Error| {
        let reason = bu_diag::file_error(&e);
        io::Error::other(if hard {
            format!("cannot make hard links in {place}: {reason}; try --symlink")
        } else {
            format!("cannot make symbolic links in {place}: {reason}")
        })
    };
    let link = |dest: &Path| {
        if hard {
            fs::hard_link(&file, dest)
        } else {
            symlink(&exe, dest)
        }
    };
    fs::create_dir_all(dir)
        .map_err(|e| io::Error::other(format!("{place}: {}", bu_diag::file_error(&e))))?;
    let wanted = |name: &str| {
        (privileged || !PRIVILEGED.contains(&name))
            && (object_tools || !OBJECT_TOOLS.contains(&name))
    };
    let names = COMMANDS.iter().map(|(name, ..)| *name);
    let names = names.filter(|name| wanted(name)).map(OsStr::new);
    let linked = if originals { ORIGINALS } else { &[] };
    let more = linked.iter().map(|(original, _)| OsStr::new(original));
    for name in names.chain([OsStr::from_bytes(RESTRICTED)]).chain(more) {
        let dest = dir.join(name);
        match link(&dest) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            other => {
                other.map_err(failed)?;
                continue;
            }
        }
        // An earlier installation left this name. A link that leads to this bu
        // works already. Nothing else is ours to replace.
        let ours = dest
            .metadata()
            .is_ok_and(|found| (found.dev(), found.ino()) == (this.dev(), this.ino()));
        if !ours {
            return Err(io::Error::other(format!(
                "{} exists and is not a link to this bu; remove it, or choose another folder",
                dest.display()
            )));
        }
        if hard && dest.is_symlink() {
            // Make the hard link beside it, so the name never goes missing.
            let new = dir.join(format!(".bu-{}", std::process::id()));
            link(&new)
                .and_then(|()| fs::rename(&new, &dest))
                .map_err(failed)?;
        }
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
    if !object_tools {
        writeln!(
            out,
            "Left out {} names that would break builds of C code on macOS if this folder came first in PATH:\n  {}\n\
             Apple's linker rejects the archives they write, and they cannot read macOS object files.\n\
             Add --object-tools to link them too.",
            OBJECT_TOOLS.len(),
            OBJECT_TOOLS.join(" ")
        )?;
    }
    if !originals {
        for (original, ours) in ORIGINALS {
            writeln!(out, "{ours} is compatible with {original}, and answers to that name too.")?;
        }
        writeln!(out, "Add --original-names to link those names.")?;
    }
    writeln!(
        out,
        "Do not make bu or a link to it set-user-ID: it holds every command, and refuses to run that way."
    )?;
    out.flush()
}

fn report(result: io::Result<()>) -> ExitCode {
    if let Err(error) = result {
        let _ = writeln!(io::stderr(), "bu: {}", bu_diag::file_error(&error));
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn usage() -> ExitCode {
    let _ = io::stderr().write_all(USAGE.as_bytes());
    ExitCode::from(2)
}
