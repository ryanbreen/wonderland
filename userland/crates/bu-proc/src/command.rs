//! Which command a process runs, when one file holds many of them, as `bu` does. Links with
//! the names of the commands lead to that file, so the file alone does not tell.
use crate::{Proc, Stat};
use std::{
    ffi::OsStr,
    fs,
    io::{self, BufRead, BufReader},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

/// The name of the file that holds every command.
const MANY: &[u8] = b"bu";
/// The end of a line that only this file has, whatever its name.
const SAYS: &[u8] = b"because this file holds every command\n";
/// Linux and Breenix keep this much of a name.
const KEPT: usize = 15;

fn cut(name: &[u8]) -> &[u8] {
    &name[..name.len().min(KEPT)]
}

/// The last part of a path.
fn base(word: &[u8]) -> &[u8] {
    word.rsplit(|&b| b == b'/').next().unwrap_or_default()
}

/// The command that a program is asked for by its first argument: login(1) puts a dash
/// before the name of a shell.
fn asked(word: &[u8]) -> &[u8] {
    let name = base(word);
    name.strip_prefix(b"-").unwrap_or(name)
}

/// Whether a process with this name and these arguments runs the command `name`. In doubt the
/// answer is no, because the caller may be about to end the process.
fn goes_by(comm: &[u8], argv: &[Vec<u8>], name: &[u8]) -> bool {
    let first = argv.first().map(|word| asked(word)).unwrap_or_default();
    // For a script the system keeps the script's name, and starts its interpreter with the
    // path of the interpreter, perhaps one argument, and the path of the script. So
    // /etc/init.d/cron runs bash, and not cron.
    let mut rest = argv.iter().skip(1).take(2);
    if cut(first) != comm && rest.any(|word| cut(base(word)) == comm) {
        return first == name;
    }
    match comm {
        // Started by the file's own name, it takes the command from its first argument. When
        // another program started it by the path of the file, it goes by the name it was given.
        MANY if first == MANY => {
            name == MANY || argv.get(1).is_some_and(|word| word == name)
        }
        // A program that starts itself through /proc/self/exe has the name of that link.
        MANY | b"exe" | b"" => first == name,
        _ => comm == cut(name),
    }
}

/// Whether a file says of itself that it holds every command.
fn says_many(program: &Path) -> io::Result<bool> {
    let mut file = BufReader::with_capacity(1 << 16, fs::File::open(program)?);
    let mut line = Vec::new();
    while file.read_until(b'\n', &mut line)? > 0 {
        if line.ends_with(SAYS) {
            return Ok(true);
        }
        line.clear();
    }
    Ok(false)
}

impl Proc {
    /// Whether a program is a file that holds many commands. The caller's own file is one if
    /// it answers to the name of another program too. `bu --install --hardlink` leaves none
    /// with the name of the file, so one of several names has to be read. In doubt it is one.
    pub fn holds_many(&self, program: &Path, file: &fs::Metadata) -> bool {
        let own = self.metadata("self/exe");
        own.is_ok_and(|own| (own.dev(), own.ino()) == (file.dev(), file.ino()))
            || fs::canonicalize(program)
                .is_ok_and(|path| path.file_name() == Some(OsStr::from_bytes(MANY)))
            || file.is_file() && file.nlink() > 1 && says_many(program).unwrap_or(true)
    }

    /// Whether a process that runs a file of many commands runs the one of this path.
    pub fn runs_command(&self, process: &Stat, program: &Path) -> bool {
        let name = program.file_name().unwrap_or_default().as_bytes();
        let argv = self.cmdline(process.pid).unwrap_or_default();
        goes_by(&process.comm, &argv, name)
    }
}

#[test]
fn bu_says_that_it_holds_every_command() {
    // As it stands in the source, with the line feed as an escape.
    let source = include_str!("../../bu/src/bin/bu.rs");
    let says = std::str::from_utf8(SAYS).unwrap().trim_end();
    assert!(source.contains(&format!("{says}\\n")));
}

#[test]
fn a_file_of_many_commands_is_told_by_the_name_that_started_it() {
    let goes = |comm: &str, argv: &[&str], name: &str| {
        let argv: Vec<_> = argv.iter().map(|word| word.as_bytes().to_vec()).collect();
        goes_by(comm.as_bytes(), &argv, name.as_bytes())
    };
    assert!(goes("cron", &["/usr/sbin/cron", "-f"], "cron"));
    assert!(!goes("sleep", &["sleep", "100"], "cron"));
    assert!(!goes("sleep", &["cron", "100"], "cron"));
    assert!(goes("sleep", &["nap", "100"], "sleep"));
    assert!(goes("bash", &["-bash"], "bash"));
    assert!(goes("start-stop-daem", &["start-stop-daemon"], "start-stop-daemon"));
    // By the file itself, and by its path under another name.
    assert!(goes("bu", &["bu", "cron", "-f"], "cron"));
    assert!(goes("bu", &["/usr/lib/bu", "cron", "-f"], "bu"));
    assert!(!goes("bu", &["bu", "sleep", "cron"], "cron"));
    assert!(goes("bu", &["cron", "-f"], "cron"));
    assert!(!goes("bu", &["cron", "-f"], "bu"));
    assert!(goes("exe", &["cron"], "cron"));
    // A script has its own name, and its interpreter's file.
    let script = ["/usr/bin/bash", "/etc/init.d/cron", "stop"];
    assert!(!goes("cron", &script, "cron"));
    assert!(goes("cron", &script, "bash"));
    assert!(!goes("cron", &["/bin/bash", "-e", "/etc/init.d/cron"], "cron"));
    // Nothing to go by but the name that the system keeps.
    assert!(goes("cron", &[], "cron"));
    assert!(!goes("", &[], "cron"));
}
