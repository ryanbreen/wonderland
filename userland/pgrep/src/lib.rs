//! Process selectors from pgrep(1) and killall(1). All patterns and output
//! stay in the byte domain, including arguments read from proc_pid_cmdline(5).
#![forbid(unsafe_code)]
mod killall;
mod select;
#[cfg(test)]
mod tests;
mod wait;

use bu_bytes::{Charset, Unit};
use bu_opt::{
    Arg::{Flag, Required},
    Parsed, Spec,
};
use bu_proc::{Proc, Stat};
use bu_regex::{Options, Regex};
use bu_sys::{
    procctl::{wait_exits, Watch},
    process::kill,
    signal::*,
};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
    time::Duration,
};

fn syntax(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn number(raw: &[u8]) -> Option<u32> {
    std::str::from_utf8(raw).ok()?.parse().ok()
}

/// Whether a word is a number that no ID can be.
fn too_large(word: &[u8]) -> bool {
    !word.is_empty() && word.iter().all(u8::is_ascii_digit) && number(word).is_none()
}

/// An error about a word of the command line.
fn invalid(what: &str, word: &[u8]) -> io::Error {
    let word = String::from_utf8_lossy(word);
    io::Error::new(io::ErrorKind::InvalidInput, format!("{what}: {word}"))
}

fn account(proc: &Proc, raw: &[u8], group: bool) -> io::Result<u32> {
    if let Some(n) = number(raw) {
        return Ok(n);
    }
    if too_large(raw) {
        return Err(invalid("number too large", raw));
    }
    let id = if group {
        proc.group_id(raw)?
    } else {
        proc.user_id(raw)?
    };
    let what = if group { "group" } else { "user" };
    id.ok_or_else(|| invalid(&format!("invalid {what} name"), raw))
}

/// An ID in the status of a process such as "42", or of one of its threads, "42/task/43".
fn owner(proc: &Proc, place: &str, key: &[u8], column: usize) -> Option<u32> {
    let status = proc.status_at(place).ok()?;
    number(
        status
            .get(key)?
            .split(u8::is_ascii_whitespace)
            .filter(|s| !s.is_empty())
            .nth(column)?,
    )
}

/// The signal that a word names. The original of pkill knows the real-time ones as RTMIN+N.
/// That of killall takes their numbers only, and refuses the names that this one knows.
fn signal(raw: &[u8]) -> Option<i32> {
    // signal(7): signal zero probes existence, real-time signals end at 64.
    if let Some(n) = number(raw) {
        return (n <= 64).then_some(n as i32);
    }
    let upper = raw.to_ascii_uppercase();
    let key = upper.strip_prefix(b"SIG").unwrap_or(&upper);
    match key {
        b"POLL" => Some(SIGIO),
        b"CLD" => Some(SIGCHLD),
        b"IOT" => Some(SIGABRT),
        _ => {
            let named = |&n: &i32| signame(n).as_bytes().strip_prefix(b"SIG") == Some(key);
            (SIGHUP..=LAST_NAMED).find(named).or_else(|| {
                let name = std::str::from_utf8(key).ok()?;
                name.starts_with("RTMIN")
                    .then(|| bu_sys::real_time::number(name))
                    .flatten()
            })
        }
    }
}

// proc_pid_stat(5), field 22, in clock ticks since boot.
fn start(row: &Stat) -> i128 {
    row.field(22).unwrap_or_default()
}

/// Whether a process, or a thread of it, is still the one that was selected. Selection, and
/// especially an interactive prompt, can outlive an ID.
fn still_selected(proc: &Proc, process: u32, row: &Stat) -> bool {
    let now = match process == row.pid {
        true => proc.stat(process),
        false => proc.task_stat(process, row.pid),
    };
    now.is_ok_and(|s| {
        s.pid == row.pid
            && s.comm == row.comm
            && start(&s) == start(row)
            && s.field(5) == row.field(5)
    })
}

fn wait_tick() {
    std::thread::park_timeout(Duration::from_secs(1)) // killall(1), --wait
}

/// This process and those that it was started by.
fn ancestors(proc: &Proc, me: u32) -> BTreeSet<u32> {
    let mut found = BTreeSet::from([me]);
    let mut id = me;
    while let Ok(row) = proc.stat(id) {
        id = row.ppid;
        if id == 0 || !found.insert(id) {
            break;
        }
    }
    found
}

/// Whether a process has a thread that runs. The first one can end before the others, and the
/// process shows as a zombie then.
fn alive(proc: &Proc, row: &Stat) -> bool {
    let runs = |id| proc.task_stat(row.pid, id).is_ok_and(|s| s.state != b'Z');
    row.state != b'Z'
        || proc
            .tasks(row.pid)
            .unwrap_or_default()
            .into_iter()
            .any(runs)
}

/// Whether a group that this process may be in has one to wait for. This one stays to the end,
/// and so does whatever waits for it, which leaves its children uncollected meanwhile.
fn others(proc: &Proc, group: i32, me: u32) -> io::Result<bool> {
    let within = |row: &Stat| row.field(5) == Some(group.into());
    if !proc.stat(me).is_ok_and(|row| within(&row)) {
        return Ok(true);
    }
    let mine = ancestors(proc, me);
    let rest = proc.select(|s| within(s) && !mine.contains(&s.pid) && alive(proc, s))?;
    Ok(!rest.is_empty())
}

/// When a process that is still there started. pidwait does not wait for its parent to collect
/// it, as killall does.
fn lasting(proc: &Proc, pid: u32, pidwait: bool) -> io::Result<Option<i128>> {
    match proc.stat(pid) {
        Ok(row) if pidwait && !alive(proc, &row) => Ok(None),
        Ok(row) => Ok(Some(start(&row))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn wait_for(proc: &Proc, targets: Vec<(i32, i128)>, pidwait: bool) -> io::Result<()> {
    // pidwait learns of an end at once, where the system tells of it. Each watch takes a
    // descriptor, so there are not many, and some are left for the files that are read meanwhile.
    let spare: Vec<_> = (0..8)
        .map_while(|_| fs::File::open("/dev/null").ok())
        .collect();
    let watch = |&(pid, _): &(i32, i128)| pidwait.then(|| Watch::open(pid).ok()).flatten();
    let mut watches: Vec<Watch> = targets.iter().take(200).filter_map(watch).collect();
    drop(spare);
    wait::wait(
        targets,
        |pid| {
            match kill(pid, 0) {
                Err(e) if e.raw_os_error() == Some(bu_sys::errno::ESRCH) => return Ok(None),
                Err(e) if e.kind() != io::ErrorKind::PermissionDenied => return Err(e),
                // A process group is over with its last process.
                _ if pid < 0 => {
                    return Ok(others(proc, -pid, std::process::id())?.then_some(0));
                }
                _ => (),
            }
            lasting(proc, pid as u32, pidwait)
        },
        || {
            if watches.is_empty() {
                return wait_tick();
            }
            let open: Vec<_> = watches.iter().collect();
            match wait_exits(&open, Some(Duration::from_secs(1))) {
                Ok(over) => {
                    let mut at = 0..;
                    watches.retain(|_| at.next().is_some_and(|i| !over.contains(&i)));
                }
                Err(_) => watches.clear(),
            }
        },
    ) // killall(1), --wait
}

fn regex(pattern: &[u8], icase: bool) -> io::Result<Regex> {
    Regex::new_bytes(
        pattern,
        Options {
            icase,
            sed: true,
            ..Options::default()
        },
    )
    .map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("regex error: {}", e.regcomp(pattern)),
        )
    })
}

fn matches(re: &Regex, subject: &[u8], exact: bool) -> io::Result<bool> {
    let span = re
        .find_bytes(subject)
        .map_err(|_| io::Error::other("regular expression failed"))?;
    Ok(span.is_some_and(|range| !exact || range == (0..subject.len())))
}

const COMMON: [Spec; 2] = [
    Spec::new("help", Some('h'), Flag),
    Spec::new("version", Some('V'), Flag),
];

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args("pgrep", env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(name: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = bu_diag::Diagnostics(name);
    let all = name == "killall";
    let mut args: Vec<OsString> = argv.skip(1).collect();
    let prescanned = if name == "pkill" {
        take_signal_word(&mut args)
    } else {
        None
    };
    let (parsed, mut sig) = match parse_args(name, &args) {
        Ok((parsed, sig)) => (parsed, prescanned.unwrap_or(sig)),
        Err(e) => {
            let _ = io::stderr().write_all(&[name.as_bytes(), b": ", e.as_bytes(), b"\n"].concat());
            return ExitCode::from(if all { 1 } else { 2 });
        }
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => {
                return if all {
                    diag.report_help(&format!("{}\n", killall::HELP), 0)
                } else {
                    diag.report_help(
                        &format!("Usage: {name} [OPTIONS] [ERE]\n{}\n", select::HELP),
                        0,
                    )
                };
            }
            "version" => {
                return diag.report_version(version, 0);
            }
            "list" => {
                return diag.report_help(&format!("{}\n", bu_sys::signal::list()), 0);
            }
            "signal" => {
                let word = opt.value.unwrap();
                let Some(n) = signal(word.as_bytes()) else {
                    if all {
                        let word = word.to_string_lossy();
                        bu_sys::eprintln!("{word}: unknown signal; killall -l lists signals.");
                        return ExitCode::FAILURE;
                    }
                    bu_sys::eprintln!(
                        "Unknown signal \"{}\".\nTry `{name} --help' for more information.",
                        word.to_string_lossy()
                    );
                    return ExitCode::from(2);
                };
                sig = n;
            }
            _ => (),
        }
    }
    let proc = Proc::new("/");
    let result = if all {
        killall::run(&proc, parsed, sig, &mut io::stdin().lock(), kill)
    } else {
        select::run(&proc, name, parsed, sig)
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) if e.get_ref().is_some_and(|e| e.is::<select::Invalid>()) => {
            bu_sys::eprintln!(
                "{name}: pidfile not valid\nTry `{name} --help' for more information."
            );
            ExitCode::FAILURE
        }
        // The reader, such as head(1), has enough.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::FAILURE,
        Err(e) => {
            bu_sys::eprintln!("{name}: {}", bu_diag::file_error(&e));
            ExitCode::from(if all || bu_diag::is_write_error(&e) {
                1
            } else if e.kind() == io::ErrorKind::InvalidInput {
                2
            } else {
                3
            })
        }
    }
}

#[cfg(test)]
fn fixture(case: &str, comm: &str) -> (Proc, Stat) {
    let root = std::env::current_dir()
        .unwrap()
        .join(format!("../target/{case}-{}", std::process::id()));
    let proc = Proc::new(root);
    fs::create_dir_all(proc.process(42)).unwrap();
    fs::write(
        proc.process(42).join("stat"),
        format!("42 ({comm}) S 7 {}123", "0 ".repeat(17)),
    )
    .unwrap();
    let row = proc.stat(42).unwrap();
    (proc, row)
}

#[test]
fn reparented_worker_retains_identity() {
    let (proc, mut row) = fixture("worker", "daemon");
    row.ppid = 6;
    assert!(still_selected(&proc, 42, &row));
    fs::write(
        proc.process(42).join("stat"),
        format!("42 (daemon) S 6 {}124", "0 ".repeat(17)),
    )
    .unwrap();
    assert!(!still_selected(&proc, 42, &row));
    fs::remove_dir_all(proc.procfs().parent().unwrap()).unwrap();
}

fn parse_args<'a>(name: &str, args: &'a [OsString]) -> Result<(Parsed<'a>, i32), OsString> {
    let all = name == "killall";
    let mut table = if all {
        killall::options()
    } else {
        select::options(name)
    };
    table.extend(COMMON);
    if name != "pkill" && !all {
        table.push(Spec::short_only("inverse", 'v'));
    }
    // For killall only getopt knows which words are option values or follow
    // "--". pkill takes its signal word before parsing (take_signal_word).
    let shorthand = std::cell::Cell::new(None);
    let mut parsed = bu_opt::parse_native(
        &table,
        args,
        std::env::var_os("POSIXLY_CORRECT").is_some(),
        |word| {
            if all && shorthand.get().is_none() {
                shorthand.set(word.strip_prefix(b"-").and_then(signal));
                return shorthand.get().is_some();
            }
            false
        },
    )?;
    if let Some(sig) = shorthand.get() {
        let index = parsed
            .operands
            .iter()
            .position(|arg| arg.as_bytes().strip_prefix(b"-").and_then(signal) == Some(sig))
            .unwrap();
        parsed.operands.remove(index);
    }
    Ok((parsed, shorthand.get().unwrap_or(SIGTERM)))
}

// pkill in the pinned image (procps 4.0.4, bcapture --linux probes) takes
// the first word of the form -SIGNAL from anywhere in its arguments, an
// option's value or a word after "--" included. A later one reaches option
// parsing, and a word naming no signal stays where it is.
fn take_signal_word(args: &mut Vec<OsString>) -> Option<i32> {
    let word = |w: &OsString| w.as_bytes().strip_prefix(b"-").and_then(signal);
    let i = args.iter().position(|w| word(w).is_some())?;
    word(&args.remove(i))
}

#[test]
fn pkill_takes_the_first_signal_word_anywhere() {
    for (words, expected, rest) in [
        (&["-q", "-42", "alpha"][..], Some(42), &["-q", "alpha"][..]),
        (&["-u", "-9", "alpha"], Some(9), &["-u", "alpha"]),
        (&["-F", "-9", "alpha"], Some(9), &["-F", "alpha"]),
        (&["--", "-9", "alpha"], Some(9), &["--", "alpha"]),
        (&["alpha", "-HUP"], Some(SIGHUP), &["alpha"]),
        (&["-9", "-15", "alpha"], Some(9), &["-15", "alpha"]),
        (&["-x", "-FOO", "alpha"], None, &["-x", "-FOO", "alpha"]),
    ] {
        let mut args = words.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(take_signal_word(&mut args), expected, "{words:?}");
        assert_eq!(args, rest, "{words:?}");
    }
}

#[test]
fn signal_position_respects_values_and_terminator() {
    for (name, words, expected) in [
        ("killall", ["-e", "-WINCH", "alpha"], SIGWINCH),
        ("killall", ["-q", "alpha", "-0"], 0),
        ("killall", ["-u", "-9", "alpha"], SIGTERM),
        ("killall", ["-v", "--", "-9"], SIGTERM),
    ] {
        let args = Vec::from(words.map(OsString::from));
        let (parsed, sig) = parse_args(name, &args).unwrap();
        assert_eq!(sig, expected);
        assert_eq!(
            parsed.operands,
            [if words[1] == "--" { "-9" } else { "alpha" }]
        );
    }
}

/// A name or a command line that moves no cursor, as ps shows it in this locale.
fn printable(bytes: &[u8], command_line: bool) -> Vec<u8> {
    shown(bytes, command_line, Charset::of_locale())
}

fn shown(bytes: &[u8], command_line: bool, charset: Charset) -> Vec<u8> {
    let ascii = charset == Charset::Bytes;
    let mut text = Vec::with_capacity(bytes.len());
    for (at, unit) in charset.unit_indices(bytes) {
        let own = &bytes[at..at + unit.width()];
        match unit {
            Unit::Scalar('\n') if command_line => text.push(b' '),
            Unit::Scalar(c) if ascii && c.is_ascii_control() => text.push(b'.'),
            Unit::Scalar(c) if bu_locale::wcwidth(c) >= 0 && c != '\0' => text.extend(own),
            _ => text.resize(text.len() + own.len(), b'?'),
        }
    }
    text
}
