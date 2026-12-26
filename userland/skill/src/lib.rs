//! procps skill(1) and snice(1). Resolve every selector before acting.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg::*, Spec};
use bu_proc::Proc;
use bu_sys::{
    process::{setpriority, Scope},
    signal::{kill, SIGTERM},
};
use std::{
    ffi::OsString,
    fs,
    io::{self, BufRead, Write},
    os::unix::fs::FileTypeExt,
    process::ExitCode,
};

const OPTIONS: [Spec; 14] = [
    Spec::new("command", Some('c'), Required),
    Spec::new("fast", Some('f'), Flag),
    Spec::new("interactive", Some('i'), Flag),
    Spec::new("list", Some('l'), Flag),
    Spec::new("no-action", Some('n'), Flag),
    Spec::new("pid", Some('p'), Required),
    Spec::new("table", Some('L'), Flag),
    Spec::new("tty", Some('t'), Required),
    Spec::new("user", Some('u'), Required),
    Spec::new("ns", None, Required),
    Spec::new("nslist", None, Required),
    Spec::new("verbose", Some('v'), Flag),
    Spec::new("warnings", Some('w'), Flag),
    Spec::new("help", Some('h'), Flag),
];
const VERSION: Spec = Spec::new("version", Some('V'), Flag);

const HELP: &str = " [OPTION]... EXPRESSION...
Each EXPRESSION is a process number, the name of a command, or one of the first six options
below. A process must match one of every kind that is there.

  -c, --command NAME   processes with this command name
  -p, --pid PID        the process with this number
  -t, --tty TTY        processes on this terminal
  -u, --user USER      processes of this user
      --ns PID         processes in the same namespaces as this one
      --nslist LIST    compare only these: ipc, mnt, net, pid, user, and uts

  -n, --no-action      print the process numbers, and change nothing
  -i, --interactive    ask before each process
  -v, --verbose        say what is done with each process
  -f, --fast           change nothing else than to refuse -i and -v
  -w, --warnings       change nothing
  -l, --list           list the names of the signals
  -L, --table          list them with their numbers
  -h, --help           show this help
  -V, --version        show the version
";
const SPACES: [&str; 6] = ["ipc", "mnt", "net", "pid", "user", "uts"];

#[derive(Default)]
struct Selection {
    pids: Vec<u32>,
    users: Vec<u32>,
    ttys: Vec<Vec<u8>>,
    commands: Vec<Vec<u8>>,
    /// The namespaces that a process must be in. Without a number, one could not be read.
    spaces: Vec<(&'static str, Option<u64>)>,
    /// A name of no user or terminal, or --nslist without --ns, which nothing matches.
    /// The original goes by the other expressions then, and signals processes that were
    /// not meant.
    nothing: bool,
}
impl Selection {
    fn matches(&self, pid: u32, comm: &[u8], uid: Option<u32>, tty: &str) -> bool {
        !self.nothing
            && (self.pids.is_empty() || self.pids.contains(&pid))
            && (self.users.is_empty() || uid.is_some_and(|id| self.users.contains(&id)))
            && (self.ttys.is_empty() || self.ttys.iter().any(|s| s == tty.as_bytes()))
            && (self.commands.is_empty() || self.commands.iter().any(|s| s == comm))
    }
    fn is_empty(&self) -> bool {
        self.pids.is_empty()
            && self.users.is_empty()
            && self.commands.is_empty()
            && self.ttys.is_empty()
            && self.spaces.is_empty()
    }
    fn user(&mut self, id: Option<u32>) {
        self.nothing |= id.is_none();
        self.users.extend(id);
    }
    fn tty(&mut self, name: &[u8]) {
        let name = name.strip_prefix(b"/dev/").unwrap_or(name);
        if name == b"?" || is_terminal(name) {
            self.ttys.push(name.to_vec());
        } else {
            self.nothing = true;
        }
    }
}

/// Whether a file of /dev may be a terminal.
fn is_terminal(name: &[u8]) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let path = std::path::Path::new("/dev").join(std::ffi::OsStr::from_bytes(name));
    !name.is_empty() && fs::metadata(path).is_ok_and(|m| m.file_type().is_char_device())
}

/// What ends the program without its work done.
enum Stop {
    /// Wrong use, which --help explains.
    Usage(Vec<u8>),
    Error(String),
    Write(io::Error),
}
impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Self::Error(bu_diag::file_error(&e).to_string())
    }
}

/// Take the signal out of `args`: the first word that names one, wherever it is.
fn signal(args: &mut Vec<OsString>) -> Option<i32> {
    let number = |word: &OsString| match word.as_encoded_bytes().strip_prefix(b"-")? {
        b"" => None,
        name if name.eq_ignore_ascii_case(b"EXIT") => Some(0),
        name => kill::parse(name),
    };
    let (at, found) = args
        .iter()
        .enumerate()
        .find_map(|(i, a)| Some((i, number(a)?)))?;
    args.remove(at);
    Some(found)
}

/// Take each priority out of `args`, such as +4 and -4. The last one counts.
fn priority(args: &mut Vec<OsString>) -> Option<i32> {
    let number = |word: &OsString| {
        let word = word.to_str()?;
        let signed = word.starts_with(['+', '-']);
        signed.then(|| word.parse::<i32>().ok()).flatten()
    };
    let last = args.iter().rev().find_map(number);
    args.retain(|word| number(word).is_none());
    last.map(|n| n.clamp(-20, 20))
}

fn pid(word: &[u8]) -> Option<u32> {
    let number: i64 = std::str::from_utf8(word).ok()?.parse().ok()?;
    // No process has a number out of this range, so 0 stands for all of those.
    Some(
        u32::try_from(number)
            .ok()
            .filter(|&n| n <= i32::MAX as u32)
            .unwrap_or(0),
    )
}

/// `TTY USER PID COMMAND`, up to where the outcome goes. The name is anyone's choice, so
/// a period stands for each control character, as in the original.
fn row(tty: &str, user: &[u8], pid: u32, comm: &[u8]) -> Vec<u8> {
    let mut line = format!("{tty:<8} ").into_bytes();
    line.extend(user);
    line.resize(line.len() + 8usize.saturating_sub(user.len()), b' ');
    line.extend(format!(" {pid:>5} ").bytes());
    let shown = |&b: &u8| if b.is_ascii_control() { b'.' } else { b };
    line.extend(comm.iter().take(16).map(shown));
    line.resize(line.len() + 16usize.saturating_sub(comm.len()) + 3, b' ');
    line
}

fn run(nice: bool, version: &str, mut args: Vec<OsString>) -> Result<(), Stop> {
    let cmd = if nice { "snice" } else { "skill" };
    let value = if nice {
        priority(&mut args).unwrap_or(4)
    } else {
        signal(&mut args).unwrap_or(SIGTERM)
    };
    let table: Vec<Spec> = OPTIONS.into_iter().chain([VERSION]).collect();
    // With POSIXLY_CORRECT too, an option after the first word is one. As the name of a
    // command, it would add processes to those of the others.
    let (parsed, end) = match bu_opt::parse_native(&table, &args, false, |_| false) {
        Ok(parsed) => (parsed, Ok(())),
        Err(reason) => (bu_opt::getopt_partial(&table, &args).0, Err(reason)),
    };
    let p = Proc::new("/");
    let mut selected = Selection::default();
    let (mut dry, mut verbose, mut interactive, mut fast) = (false, false, false, false);
    let mut out = bu_sys::stdout();
    let (mut beside, mut spaces) = (None, None);
    let number = |word: &[u8]| {
        pid(word).ok_or_else(|| {
            let word = bu_bytes::ByteSlice::diagnostic(word);
            Stop::Error(format!("failed to parse argument: '{word}'"))
        })
    };
    for option in &parsed.options {
        let word = option.value.map_or(&b""[..], |v| v.as_encoded_bytes());
        match option.name {
            "help" => {
                let first = if nice { "[+N | -N]" } else { "[-SIGNAL]" };
                return write!(out, "Usage: {cmd} {first}{HELP}").map_err(Stop::Write);
            }
            "version" => {
                let line = bu_diag::version_line(cmd, version);
                return writeln!(out, "{line}").map_err(Stop::Write);
            }
            "list" | "table" => {
                return kill::list(option.name == "table").map_err(Stop::Write);
            }
            "no-action" => dry = true,
            "interactive" => interactive = true,
            "verbose" => verbose = true,
            "fast" => fast = true,
            "command" => selected.commands.push(word.to_vec()),
            "pid" => selected.pids.push(number(word)?),
            "tty" => selected.tty(word),
            "user" => selected.user(p.user_id(word)?),
            "ns" => {
                let wrong = || Stop::Usage([b"invalid pid number ", word].concat());
                beside = Some(pid(word).ok_or_else(wrong)?);
            }
            "nslist" => {
                let find = |word: &[u8]| SPACES.into_iter().find(|s| s.as_bytes() == word);
                let named = word.split(|&b| b == b',').map(|word| {
                    find(word).ok_or_else(|| Stop::Usage([b"invalid namespace: ", word].concat()))
                });
                spaces = Some(named.collect::<Result<Vec<_>, _>>()?);
            }
            // -w has no effect in the original either.
            _ => (),
        }
    }
    end.map_err(|reason| Stop::Usage(reason.into_encoded_bytes()))?;
    if fast && (verbose || interactive) || interactive && (verbose || dry) {
        let clash = if interactive {
            "-i makes no sense with -v, -f, and -n"
        } else {
            "-v makes no sense with -i and -f"
        };
        return Err(Stop::Error(clash.into()));
    }
    for word in &parsed.operands {
        let word = word.as_encoded_bytes();
        // The original's manual page speaks of users and terminals here too, but it takes
        // every other word for the name of a command.
        if pid(word).is_some() {
            selected.pids.push(number(word)?);
        } else {
            selected.commands.push(word.to_vec());
        }
    }
    match (beside, spaces) {
        (Some(pid), spaces) => {
            // The original takes every process if --nslist does not say what to compare.
            let spaces = spaces.unwrap_or_else(|| SPACES.to_vec());
            selected.spaces = spaces.iter().map(|&s| (s, p.namespace(pid, s))).collect();
        }
        (None, spaces) => selected.nothing |= spaces.is_some(),
    }
    if selected.is_empty() {
        return Err(Stop::Error("no process selection criteria".into()));
    }
    let mut answers = io::stdin().lock();
    for s in p.select(|s| {
        s.pid != std::process::id()
            && s.pid > 0
            && s.pid <= i32::MAX as u32
            && (selected.pids.is_empty() || selected.pids.contains(&s.pid))
    })? {
        let tty = bu_proc::terminal(s.tty);
        let uid = bu_holds::uid(&p, s.pid);
        let beside =
            |&(space, id): &(&str, Option<u64>)| id.is_some() && p.namespace(s.pid, space) == id;
        if !selected.matches(s.pid, &s.comm, uid, &tty) || !selected.spaces.iter().all(beside) {
            continue;
        }
        let row = || row(&tty, &bu_holds::user(&p, uid), s.pid, &s.comm);
        if interactive {
            let _ = bu_sys::messages().write_all(&[&row()[..], b"? "].concat());
            let mut answer = Vec::new();
            answers.read_until(b'\n', &mut answer)?;
            if !matches!(answer.first(), Some(b'y' | b'Y')) {
                continue;
            }
        }
        let result = if dry {
            Ok(())
        // A prompt may have outlived the selected process.
        } else if !p
            .stat(s.pid)
            .is_ok_and(|now| now.field(22) == s.field(22) && now.comm == s.comm)
        {
            Err(io::Error::from_raw_os_error(bu_sys::errno::ESRCH))
        } else if nice {
            setpriority(Scope::Process, s.pid, value)
        } else {
            kill(s.pid as i32, value)
        };
        if verbose {
            let outcome = match &result {
                Ok(()) => "Success".into(),
                Err(e) => bu_diag::file_error(e).to_string(),
            };
            let line = [&row()[..], outcome.as_bytes(), b"\n"].concat();
            let _ = bu_sys::messages().write_all(&line);
        } else if dry {
            writeln!(out, "{}", s.pid).map_err(Stop::Write)?;
        }
    }
    Ok(())
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    entry(false, env!("CARGO_PKG_VERSION"), argv)
}
pub fn entry(nice: bool, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diagnostics = Diagnostics(if nice { "snice" } else { "skill" });
    let args: Vec<_> = argv.skip(1).collect();
    if args.is_empty() {
        return diagnostics.usage("no process selection criteria", 1);
    }
    match run(nice, version, args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop::Usage(reason)) => {
            use std::os::unix::ffi::OsStrExt;
            diagnostics.usage_os(std::ffi::OsStr::from_bytes(&reason), 1)
        }
        Err(Stop::Error(reason)) => diagnostics.error(reason, 1),
        Err(Stop::Write(e)) => diagnostics.error(bu_diag::write_error(&e), 1),
    }
}
#[cfg(test)]
mod tests;
