//! Which command a process runs, when one file holds many of them, as `bu` does. Links with
//! the names of the commands lead to that file, so the file alone does not tell.
use crate::{Proc, Stat};
use std::{
    cell::OnceCell,
    ffi::OsStr,
    fs,
    io::{self, Read},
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
    // Started by the file's own name, it takes the command from its first argument.
    let given = first == name || first == MANY && argv.get(1).is_some_and(|word| word == name);
    // For a script the system keeps the script's name, and starts its interpreter with the
    // path of the interpreter, perhaps one argument, and the path of the script. So
    // /etc/init.d/cron runs bash, and not cron.
    let mut rest = argv.iter().skip(1).take(2);
    if cut(first) != comm && rest.any(|word| cut(base(word)) == comm) {
        return given;
    }
    match comm {
        // When another program started it by the path of the file, it goes by the name it was
        // given. A program that starts itself through /proc/self/exe has the name of that link.
        MANY | b"exe" | b"" => given,
        _ => comm == cut(name),
    }
}

/// Whether a file says of itself that it holds every command.
fn says_many(program: &Path) -> io::Result<bool> {
    let mut file = fs::File::open(program)?;
    let mut part = Vec::new();
    while file.by_ref().take(1 << 16).read_to_end(&mut part)? > 0 {
        if part.split_inclusive(|&b| b == b'\n').any(|line| line.ends_with(SAYS)) {
            return Ok(true);
        }
        // The line can go on in the next part.
        part.drain(..part.len().saturating_sub(SAYS.len()));
    }
    Ok(false)
}

fn same(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

/// The path of a program. It can be one name of many for a file, and then it says which command
/// of that file is meant.
pub struct Program<'a> {
    path: &'a Path,
    file: fs::Metadata,
    /// Whether the file holds many commands, once a process that runs it has been found.
    many: OnceCell<bool>,
}
impl<'a> Program<'a> {
    pub fn new(path: &'a Path, file: fs::Metadata) -> Self {
        let many = OnceCell::new();
        Self { path, file, many }
    }

    /// Whether a process runs the file.
    pub fn runs_file(&self, proc: &Proc, process: &Stat) -> bool {
        let running = proc.metadata(format!("{}/exe", process.pid));
        running.is_ok_and(|running| same(&running, &self.file))
    }

    /// Whether a process that runs the file runs the command of the path.
    pub fn is_meant(&self, proc: &Proc, process: &Stat) -> bool {
        !*self.many.get_or_init(|| proc.holds_many(self.path, &self.file))
            || proc.runs_command(process, self.path)
    }
}

impl Proc {
    /// Whether a program is a file that holds many commands. The caller's own file is one if
    /// it answers to the name of another program too. `bu --install --hardlink` leaves none
    /// with the name of the file, and the file can have been renamed, so one of several names has
    /// to be read. In doubt it is one, as where the path leads to another file by now.
    pub fn holds_many(&self, program: &Path, file: &fs::Metadata) -> bool {
        let names = file.nlink() > 1 || program.is_symlink();
        self.metadata("self/exe").is_ok_and(|own| same(&own, file))
            || fs::canonicalize(program)
                .is_ok_and(|path| path.file_name() == Some(OsStr::from_bytes(MANY)))
            || file.is_file() && names && says_many(program).unwrap_or(true)
            || !fs::metadata(program).is_ok_and(|now| same(&now, file))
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

/// The line counts wherever the parts that are read begin, and nothing like it does.
#[test]
fn a_file_is_read_to_its_end() {
    let path = std::env::temp_dir().join(format!("bu-proc-says-{}", std::process::id()));
    for before in [0, (1 << 16) - 20, (1 << 16) - SAYS.len(), 1 << 16, 200_000] {
        let mut text = vec![0; before];
        text.extend(&SAYS[..SAYS.len() - 1]);
        fs::write(&path, &text).unwrap();
        assert!(!says_many(&path).unwrap(), "{before}");
        text.extend(b"\nmore");
        fs::write(&path, &text).unwrap();
        assert!(says_many(&path).unwrap(), "{before}");
    }
    fs::remove_file(path).unwrap();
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
    let script = ["/bin/bu", "bash", "/usr/bin/backup"];
    assert!(goes("backup", &script, "bash"));
    assert!(!goes("backup", &script, "backup"));
    // Nothing to go by but the name that the system keeps.
    assert!(goes("cron", &[], "cron"));
    assert!(!goes("", &[], "cron"));
}
