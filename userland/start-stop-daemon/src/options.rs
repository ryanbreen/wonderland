//! The command line.
use crate::{fatal, usage, Failure, Level};
use bu_opt::{
    Arg::{Flag, Required},
    Parsed, Spec,
};
use bu_privilege::{Accounts, System, User};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    time::Duration,
};

pub const TABLE: &[Spec] = &[
    Spec::new("start", Some('S'), Flag),
    Spec::new("stop", Some('K'), Flag),
    Spec::new("status", Some('T'), Flag),
    Spec::new("help", Some('H'), Flag),
    Spec::new("version", Some('V'), Flag),
    Spec::new("pid", None, Required),
    Spec::new("ppid", None, Required),
    Spec::new("pidfile", Some('p'), Required),
    Spec::new("exec", Some('x'), Required),
    Spec::new("name", Some('n'), Required),
    Spec::new("user", Some('u'), Required),
    Spec::new("group", Some('g'), Required),
    Spec::new("chuid", Some('c'), Required),
    Spec::new("signal", Some('s'), Required),
    Spec::new("startas", Some('a'), Required),
    Spec::new("chroot", Some('r'), Required),
    Spec::new("chdir", Some('d'), Required),
    Spec::new("nicelevel", Some('N'), Required),
    Spec::new("procsched", Some('P'), Required),
    Spec::new("iosched", Some('I'), Required),
    Spec::new("umask", Some('k'), Required),
    Spec::new("background", Some('b'), Flag),
    Spec::new("notify-await", None, Flag),
    Spec::new("notify-timeout", None, Required),
    Spec::new("no-close", Some('C'), Flag),
    Spec::new("output", Some('O'), Required),
    Spec::new("make-pidfile", Some('m'), Flag),
    Spec::new("remove-pidfile", None, Flag),
    Spec::new("retry", Some('R'), Required),
    Spec::new("test", Some('t'), Flag),
    Spec::new("oknodo", Some('o'), Flag),
    Spec::new("quiet", Some('q'), Flag),
    Spec::new("verbose", Some('v'), Flag),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Start,
    Stop,
    Status,
}

/// One step of --retry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Signal(i32),
    Wait(Duration),
}

/// What --retry does with processes that go on.
#[derive(Debug, Default, PartialEq)]
pub struct Schedule {
    pub steps: Vec<Step>,
    /// The step to go back to after the last one.
    pub repeat: Option<usize>,
}

/// A name of a policy or class, its number, and the priority to give it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Priority {
    pub name: &'static str,
    pub number: u32,
    pub level: i32,
}

/// The group that --chuid or --group names, with the text that named it.
#[derive(Debug, PartialEq)]
pub struct RunGroup {
    pub id: u32,
    pub text: OsString,
}

#[derive(Debug)]
pub struct Options {
    pub command: Command,
    pub pid: Option<i32>,
    pub ppid: Option<i32>,
    pub pidfile: Option<OsString>,
    /// The program of --exec, as its path is printed and looked up.
    pub exec: Option<OsString>,
    pub name: Option<OsString>,
    /// The owner to look for, with the text that named it.
    pub user: Option<(OsString, u32)>,
    pub run_as: Option<User>,
    pub group: Option<RunGroup>,
    pub signal: i32,
    /// The program to start.
    pub program: Option<OsString>,
    pub chroot: Option<OsString>,
    pub chdir: OsString,
    pub nice: i32,
    pub policy: Option<Priority>,
    pub io_class: Option<Priority>,
    pub umask: Option<u32>,
    pub background: bool,
    pub notify: bool,
    pub notify_timeout: Duration,
    pub close: bool,
    pub output: Option<OsString>,
    pub make_pidfile: bool,
    pub remove_pidfile: bool,
    pub retry: Option<Schedule>,
    pub test: bool,
    pub oknodo: bool,
    pub level: Level,
    pub arguments: Vec<OsString>,
}

/// strtol(3) with base 10, for a whole argument.
fn decimal(text: &OsStr) -> Option<i64> {
    text.to_str()?.trim_ascii_start().parse().ok()
}

/// A number from 0 to that of the largest int, in the notation of C.
fn mask(text: &OsStr) -> Option<u32> {
    let text = text.to_str()?.trim_ascii_start();
    let digits = text.strip_prefix('+').unwrap_or(text);
    let hex = digits.strip_prefix("0x").or(digits.strip_prefix("0X"));
    let (digits, base) = match hex {
        Some(hex) => (hex, 16),
        None if digits.starts_with('0') => (digits, 8),
        None => (digits, 10),
    };
    if !digits.starts_with(|c: char| c.is_digit(base)) {
        return None;
    }
    let value = u32::from_str_radix(digits, base).ok()?;
    i32::try_from(value).is_ok().then_some(value)
}

fn process_number(text: &OsStr, what: &str) -> Result<i32, Failure> {
    decimal(text)
        .and_then(|n| i32::try_from(n).ok())
        .filter(|&n| n > 0)
        .ok_or_else(|| usage(format!("{what} value must be a number greater than 0")))
}

/// The signals that the original knows by name. Others need their numbers.
const SIGNALS: [&str; 19] = [
    "ABRT", "ALRM", "CHLD", "CONT", "FPE", "HUP", "ILL", "INT", "KILL", "PIPE", "QUIT", "SEGV",
    "STOP", "TERM", "TSTP", "TTIN", "TTOU", "USR1", "USR2",
];

/// A signal by the name that kill(1) prints, or by number.
fn signal(text: &OsStr) -> Option<i32> {
    if text.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return text.to_str()?.parse().ok();
    }
    signal_name(text)
}
fn signal_name(text: &OsStr) -> Option<i32> {
    SIGNALS.iter().find(|name| text == **name)?;
    bu_privilege::signal_number(text)
}

impl Schedule {
    /// `signal` is that of --signal, which only a lone number of seconds uses.
    pub fn read(text: &OsStr, signal: i32) -> Result<Self, Failure> {
        let short = || usage("--retry takes timeout, or schedule list of at least two items");
        let words: Vec<_> = text.as_bytes().split(|&b| b == b'/').collect();
        if let [word] = words[..] {
            return Err(match step(word)? {
                Some(Step::Wait(time)) => {
                    let steps = [signal, bu_sys::signal::SIGKILL]
                        .map(|s| [Step::Signal(s), Step::Wait(time)]);
                    return Ok(Self {
                        steps: steps.concat(),
                        repeat: None,
                    });
                }
                _ => short(),
            });
        }
        let mut schedule = Self::default();
        for word in words {
            match step(word)? {
                Some(step) => schedule.steps.push(step),
                None if schedule.repeat.is_some() => {
                    return Err(usage("invalid schedule: 'forever' appears more than once"))
                }
                None => schedule.repeat = Some(schedule.steps.len()),
            }
        }
        if schedule.repeat == Some(schedule.steps.len()) {
            return Err(usage(
                "invalid schedule: 'forever' appears last, nothing to repeat",
            ));
        }
        Ok(schedule)
    }
}

/// One item of a schedule. `forever` is not a step.
fn step(word: &[u8]) -> Result<Option<Step>, Failure> {
    let text = OsStr::from_bytes(word);
    if word == b"forever" {
        return Ok(None);
    }
    if word.first().is_some_and(u8::is_ascii_digit) {
        return decimal(text)
            .and_then(|seconds| u32::try_from(seconds).ok())
            .filter(|&seconds| seconds <= i32::MAX as u32)
            .map(|seconds| Some(Step::Wait(Duration::from_secs(seconds.into()))))
            .ok_or_else(|| usage("invalid timeout value in schedule"));
    }
    let number = match word.strip_prefix(b"-").map(OsStr::from_bytes) {
        Some(rest) => signal(rest),
        None => signal_name(text),
    };
    number.map(|n| Some(Step::Signal(n))).ok_or_else(|| {
        usage(
            "invalid schedule item (must be [-]<signal-name>, \
             -<signal-number>, <timeout> or 'forever'",
        )
    })
}

/// `NAME` or `NAME:PRIORITY`. A priority of no digits is refused.
fn named<'a>(
    text: &'a OsStr,
    names: &[(&'static str, u32)],
    what: &str,
) -> Result<(&'static str, u32, Option<i32>), Failure> {
    let mut parts = text.as_bytes().splitn(2, |&b| b == b':');
    let name: &'a [u8] = parts.next().unwrap_or_default();
    let level = match parts.next() {
        None => None,
        Some(level) => Some(
            decimal(OsStr::from_bytes(level))
                .and_then(|n| i32::try_from(n).ok())
                .filter(|&n| n >= 0)
                .ok_or_else(|| {
                    Failure::Fatal(format!("invalid {what} scheduler priority").into())
                })?,
        ),
    };
    let found = names.iter().find(|(known, _)| known.as_bytes() == name);
    let &(name, number) = found.ok_or_else(|| usage(format!("invalid {what} scheduler policy")))?;
    Ok((name, number, level))
}

fn within(level: i32, least: i32, most: i32, what: &str) -> Result<i32, Failure> {
    if level < least {
        return Err(usage(format!("{what} scheduler priority less than min")));
    }
    if level > most {
        return Err(usage(format!("{what} scheduler priority greater than max")));
    }
    Ok(level)
}

/// sched_setscheduler(2) numbers the policies, and sched(7) gives fifo and rr
/// the priorities from 1 to 99.
fn policy(text: &OsStr) -> Result<Priority, Failure> {
    const NAMES: [(&str, u32); 3] = [("other", 0), ("fifo", 1), ("rr", 2)];
    let (name, number, level) = named(text, &NAMES, "process")?;
    let level = match number {
        0 => 0,
        _ => within(level.unwrap_or(0), 1, 99, "process")?,
    };
    Ok(Priority {
        name,
        number,
        level,
    })
}

/// ioprio_set(2) numbers the classes, and gives each the levels from 0 to 7.
fn io_class(text: &OsStr) -> Result<Priority, Failure> {
    const NAMES: [(&str, u32); 3] = [("real-time", 1), ("best-effort", 2), ("idle", 3)];
    let (name, number, level) = named(text, &NAMES, "IO")?;
    let level = match number {
        3 => 7,
        _ => within(level.unwrap_or(4), 0, 7, "IO")?,
    };
    Ok(Priority {
        name,
        number,
        level,
    })
}

fn quoted(text: &OsStr) -> OsString {
    [OsStr::new("'"), text, OsStr::new("' not found")]
        .into_iter()
        .collect()
}
fn group(text: &OsStr) -> Result<RunGroup, Failure> {
    let id = decimal(text)
        .and_then(|n| u32::try_from(n).ok())
        .or_else(|| System.group(text));
    let id = id.filter(|&id| id != u32::MAX);
    id.map(|id| RunGroup {
        id,
        text: text.to_owned(),
    })
    .ok_or_else(|| fatal("group ", &quoted(text), None))
}
fn account(text: &OsStr) -> Result<User, Failure> {
    let numbered = decimal(text).and_then(|n| u32::try_from(n).ok());
    numbered
        .map_or_else(|| System.user(text), |uid| System.user_by_id(uid))
        .ok_or_else(|| fatal("user ", &quoted(text), None))
}
/// The owner to look for. A number needs no account.
fn owner(text: &OsStr) -> Result<u32, Failure> {
    match decimal(text) {
        Some(n) => u32::try_from(n).ok().filter(|&uid| uid != u32::MAX),
        None => System.user(text).map(|user| user.uid),
    }
    .ok_or_else(|| fatal("user ", &quoted(text), None))
}

impl Options {
    pub fn read(parsed: &Parsed<'_>) -> Result<Self, Failure> {
        let mut command = None;
        let mut options = Self {
            command: Command::Status,
            pid: None,
            ppid: None,
            pidfile: None,
            exec: None,
            name: None,
            user: None,
            run_as: None,
            group: None,
            signal: bu_sys::signal::SIGTERM,
            program: None,
            chroot: None,
            chdir: "/".into(),
            nice: 0,
            policy: None,
            io_class: None,
            umask: None,
            background: false,
            notify: false,
            notify_timeout: Duration::from_secs(60),
            close: true,
            output: None,
            make_pidfile: false,
            remove_pidfile: false,
            retry: None,
            test: false,
            oknodo: false,
            level: Level::Normal,
            arguments: parsed
                .operands
                .iter()
                .map(|&word| word.to_owned())
                .collect(),
        };
        let mut retry = None;
        for option in &parsed.options {
            let value = option.value.unwrap_or_default();
            let owned = || Some(value.to_owned());
            match option.name {
                "start" | "stop" | "status" => {
                    let new = match option.name {
                        "start" => Command::Start,
                        "stop" => Command::Stop,
                        _ => Command::Status,
                    };
                    if command.is_some_and(|old| old != new) {
                        return Err(usage("only one command can be specified"));
                    }
                    command = Some(new);
                }
                "pid" => options.pid = Some(process_number(value, "pid")?),
                "ppid" => options.ppid = Some(process_number(value, "ppid")?),
                "pidfile" => options.pidfile = owned(),
                "exec" => options.exec = owned(),
                "name" => options.name = owned(),
                "user" => options.user = Some((value.to_owned(), owner(value)?)),
                "group" => options.group = Some(group(value)?),
                "chuid" => {
                    let mut parts = value
                        .as_bytes()
                        .splitn(2, |&b| b == b':')
                        .map(OsStr::from_bytes);
                    let name = parts.next().unwrap_or_default();
                    let named = parts.next();
                    if named.is_some_and(OsStr::is_empty) {
                        return Err(Failure::Fatal("missing group name".into()));
                    }
                    options.run_as = Some(account(name)?);
                    if let Some(name) = named {
                        options.group = Some(group(name)?);
                    }
                }
                "signal" => {
                    options.signal = signal(value).ok_or_else(|| {
                        usage("signal value must be numeric or name of signal (KILL, INT, ...)")
                    })?;
                }
                "startas" => options.program = owned(),
                "chroot" => options.chroot = owned(),
                "chdir" => options.chdir = value.to_owned(),
                // atoi(3), as the original reads it.
                "nicelevel" => options.nice = leading_number(value),
                "procsched" => options.policy = Some(policy(value)?),
                "iosched" => options.io_class = Some(io_class(value)?),
                "umask" => {
                    let mask = mask(value);
                    options.umask =
                        Some(mask.ok_or_else(|| usage("umask value must be a positive number"))?);
                }
                "background" => options.background = true,
                "notify-await" => options.notify = true,
                "notify-timeout" => {
                    let seconds = decimal(value).and_then(|n| i32::try_from(n).ok());
                    let seconds = seconds.and_then(|n| u64::try_from(n).ok());
                    let seconds = seconds.ok_or_else(|| usage("invalid notify timeout value"))?;
                    options.notify_timeout = Duration::from_secs(seconds);
                }
                "no-close" => options.close = false,
                "output" => options.output = owned(),
                "make-pidfile" => options.make_pidfile = true,
                "remove-pidfile" => options.remove_pidfile = true,
                "retry" => retry = Some(value),
                "test" => options.test = true,
                "oknodo" => options.oknodo = true,
                "quiet" => options.level = Level::Quiet,
                "verbose" => options.level = Level::Verbose,
                _ => {}
            }
        }
        if let Some(text) = retry {
            options.retry = Some(Schedule::read(text, options.signal)?);
        }
        options.command =
            command.ok_or_else(|| usage("need one of --start or --stop or --status"))?;
        options.check()?;
        Ok(options)
    }

    fn check(&mut self) -> Result<(), Failure> {
        if self.pid.is_none()
            && self.ppid.is_none()
            && self.pidfile.is_none()
            && self.exec.is_none()
            && self.user.is_none()
            && self.name.is_none()
        {
            return Err(usage(
                "need at least one of --exec, --pid, --ppid, --pidfile, --user or --name",
            ));
        }
        if self.pid.is_some() && self.pidfile.is_some() {
            return Err(usage("need either --pid or --pidfile, not both"));
        }
        if self.program.is_none() {
            self.program.clone_from(&self.exec);
        }
        if self.command == Command::Start && self.program.is_none() {
            return Err(usage("--start needs --exec or --startas"));
        }
        if self.make_pidfile && self.pidfile.is_none() {
            return Err(usage("--make-pidfile requires --pidfile"));
        }
        if self.remove_pidfile && self.pidfile.is_none() {
            return Err(usage("--remove-pidfile requires --pidfile"));
        }
        if !self.background && !self.close {
            return Err(usage("--no-close is only relevant with --background"));
        }
        if let Some(output) = &self.output {
            if !self.background {
                return Err(usage("--output is only relevant with --background"));
            }
            if !output.as_bytes().starts_with(b"/") {
                return Err(usage("--output file needs to be an absolute filename"));
            }
        }
        // The program is looked for from the root directory, that of --chroot if
        // it is given.
        if let Some(exec) = &mut self.exec {
            let root = self.chroot.as_deref();
            if root.is_some() || !exec.as_bytes().starts_with(b"/") {
                let root = root.unwrap_or(OsStr::new("/"));
                *exec = [root, OsStr::new("/"), exec].into_iter().collect();
            }
        }
        Ok(())
    }
}

/// The number that a text starts with, or 0.
fn leading_number(text: &OsStr) -> i32 {
    let text = text.as_bytes().trim_ascii_start();
    let sign = usize::from(matches!(text.first(), Some(b'-' | b'+')));
    let digits = text[sign..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let number = std::str::from_utf8(&text[..sign + digits]).unwrap_or_default();
    match number.parse::<i32>() {
        Ok(number) => number,
        Err(_) if digits == 0 => 0,
        Err(_) if number.starts_with('-') => i32::MIN,
        Err(_) => i32::MAX,
    }
}
