use bu_proc::{Proc, Stat};
use std::{
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

fn base(s: &[u8]) -> &[u8] {
    s.rsplit(|&b| b == b'/').next().unwrap_or_default()
}
/// Whether a process that was started as `program` has the name that was asked for. As with
/// the original, a path asks for a program of its last part too, if that has no path.
pub fn matches_name(query: &[u8], program: &[u8]) -> bool {
    query == program || query == base(program) || base(query) == program
}

/// A program that was asked for by its whole path, and not by its name.
pub struct Program<'a> {
    given: &'a Path,
    /// The file that the path leads to.
    file: Option<PathBuf>,
    /// Whether that file holds many commands, and the path says which one is meant.
    many: bool,
}

impl<'a> Program<'a> {
    /// The program of a path, or None for a name.
    pub fn new(proc: &Proc, query: &'a [u8]) -> Option<Self> {
        let given = Path::new(OsStr::from_bytes(query));
        if !given.is_absolute() {
            return None;
        }
        let many = fs::metadata(given).is_ok_and(|file| proc.holds_many(given, &file));
        let file = fs::canonicalize(given).ok();
        Some(Self { given, file, many })
    }

    /// Whether a process runs it. `running` is where /proc says that its file is, and `name`
    /// is the name it was started with, which has to do if that cannot be read.
    pub fn runs(&self, proc: &Proc, stat: &Stat, running: Option<&Path>, name: &[u8]) -> bool {
        let Some(running) = running else {
            return name == self.given.as_os_str().as_bytes();
        };
        // The file can have been replaced since. The path is then that of the old one.
        let was = running.as_os_str().as_bytes();
        let was = was.strip_suffix(b" (deleted)").map(|path| Path::new(OsStr::from_bytes(path)));
        let same = |path: &Path| Some(path) == self.file.as_deref();
        if self.many {
            return same(was.unwrap_or(running)) && proc.runs_command(stat, self.given);
        }
        was.unwrap_or(running) == self.given || same(running)
    }
}
pub fn script<'a>(argv: &'a [Vec<u8>], comm: &[u8]) -> Option<&'a [u8]> {
    let first = base(argv.first()?);
    let known = matches!(
        first,
        b"sh"
            | b"bash"
            | b"dash"
            | b"bsh"
            | b"ash"
            | b"zsh"
            | b"ksh"
            | b"perl"
            | b"ruby"
            | b"awk"
            | b"gawk"
    ) || first
        .strip_prefix(b"python")
        .is_some_and(|v| v.iter().all(|b| b.is_ascii_digit() || *b == b'.'));
    // For a shebang exec, comm names the script (at most 15 bytes),
    // even when argv[0] is a custom interpreter.
    let candidate = |arg: &[u8]| {
        let file = base(arg);
        known || (!comm.is_empty() && comm == &file[..file.len().min(15)])
    };
    let mut args = argv[1..].iter();
    while let Some(arg) = args.next() {
        if arg == b"--" {
            return args.next().filter(|arg| candidate(arg)).map(Vec::as_slice);
        }
        let shell = matches!(
            first,
            b"sh" | b"bash" | b"dash" | b"bsh" | b"ash" | b"zsh" | b"ksh"
        );
        if (shell && arg.starts_with(b"-") && arg.contains(&b'c'))
            || (!shell && (arg == b"-c" || arg == b"-e"))
        {
            return None;
        }
        if !arg.starts_with(b"-") {
            return candidate(arg).then_some(arg);
        }
    }
    None
}

#[test]
fn shell_terminator_and_inline_program() {
    let argv = [b"/bin/sh".to_vec(), b"--".to_vec(), b"/tmp/-a\xff".to_vec()];
    assert!(matches_name(b"-a\xff", script(&argv, b"sh").unwrap()));
    let argv = [b"sh".to_vec(), b"-ec".to_vec(), b"echo".to_vec()];
    assert_eq!(script(&argv, b"sh"), None);
}

#[test]
fn shebang_with_custom_interpreter() {
    let argv = [
        b"/w/myinterp".to_vec(),
        b"-f".to_vec(),
        b"/tmp/jobs".to_vec(),
    ];
    assert_eq!(script(&argv, b"jobs"), Some(b"/tmp/jobs".as_slice()));
    assert_eq!(script(&argv, b"myinterp"), None);
}
