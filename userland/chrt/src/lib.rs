//! chrt(1) of util-linux 2.41.5, with the extended policy of 2.42.4, from the manual page and
//! the output of both.
#![forbid(unsafe_code)]
use bu_diag::{Diagnostics, Reports};
use bu_intarg::{decimal, int32, message};
use bu_opt::{Arg::*, Spec};
use bu_sys::{
    klog::{sched_getparam, sched_getscheduler, sched_priority_range, sched_setscheduler},
    process::{getpriority, Scope},
    sched::{getattr, setattr, SchedAttr, RESET_ON_FORK},
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, ErrorKind::*},
    process::ExitCode,
};

// sched_setscheduler(2): the libc crate's SCHED_*, and SCHED_RESET_ON_FORK.
const OTHER: u32 = 0;
const RR: u32 = 2;
const BATCH: u32 = 3;
const IDLE: u32 = 5;
const DEADLINE: u32 = 6;
const EXT: u32 = 7;
const POLICIES: [(&str, u32, &str); 7] = [
    ("other", OTHER, "OTHER"),
    ("fifo", 1, "FIFO"),
    ("rr", RR, "RR"),
    ("batch", BATCH, "BATCH"),
    ("idle", IDLE, "IDLE"),
    ("deadline", DEADLINE, "DEADLINE"),
    ("ext", EXT, "EXT"),
];
const RESET: u32 = 0x40000000;

const OPTIONS: &[Spec] = &[
    Spec::new("fifo", Some('f'), Flag),
    Spec::new("rr", Some('r'), Flag),
    Spec::new("other", Some('o'), Flag),
    Spec::new("batch", Some('b'), Flag),
    Spec::new("idle", Some('i'), Flag),
    Spec::new("deadline", Some('d'), Flag),
    Spec::new("ext", Some('e'), Flag),
    Spec::new("reset-on-fork", Some('R'), Flag),
    Spec::new("all-tasks", Some('a'), Flag),
    Spec::new("max", Some('m'), Flag),
    Spec::new("pid", Some('p'), Flag),
    Spec::new("verbose", Some('v'), Flag),
    Spec::new("sched-runtime", Some('T'), Required),
    Spec::new("sched-deadline", Some('D'), Required),
    Spec::new("sched-period", Some('P'), Required),
    Spec::new("clamp-min", Some('U'), Required),
    Spec::new("clamp-max", Some('X'), Required),
    Spec::new("reclaim-grub", Some('G'), Flag),
    Spec::new("deadline-overrun", Some('O'), Flag),
    Spec::new("help", Some('h'), Flag),
    Spec::new("version", Some('V'), Flag),
];

const HELP: &str = "Usage: chrt [OPTION]... PRIORITY COMMAND [ARG]...
       chrt [OPTION]... -p PRIORITY PID
       chrt [-a] -p PID
Run COMMAND with a scheduling policy, or set or show the policy of process PID.

  -o, --other                 The ordinary policy
  -b, --batch                 For work that nobody waits for
  -i, --idle                  Only when nothing else wants to run
  -r, --rr                    Real time, in turns with others of the same priority (the usual one)
  -f, --fifo                  Real time, without turns
  -d, --deadline              So much time in every period, with -T, -D, and -P
  -e, --ext                   As a scheduler loaded into the kernel decides

  -T, --sched-runtime NS      The time to run at a stretch, in nanoseconds
  -D, --sched-deadline NS     When that time has to be over
  -P, --sched-period NS       How often it comes again
  -R, --reset-on-fork         Give children the ordinary policy

  -p, --pid                   Act on a process that runs
  -a, --all-tasks             Act on all of its threads
  -v, --verbose               Show the policy before and after
  -m, --max                   Show the priorities that each policy has
  -h, --help                  Show this summary
  -V, --version               Show the release
";

enum Failure {
    /// Wrong use, with a hint about --help.
    Usage(OsString),
    Other(String),
}
impl<T: Into<String>> From<T> for Failure {
    fn from(message: T) -> Self {
        Self::Other(message.into())
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = Diagnostics("chrt");
    let mut out = Reports::default();
    let args: Vec<_> = argv.skip(1).collect();
    let status = match run(&args, &mut out) {
        Ok(status) => status,
        Err(Failure::Usage(reason)) => diag.usage_os(&reason, 1),
        Err(Failure::Other(reason)) => diag.error(reason, 1),
    };
    out.finish(&diag, status)
}

/// What sched_getattr(2) tells, or what the older calls do on a system without it.
fn attributes(tid: u32) -> io::Result<SchedAttr> {
    match getattr(tid) {
        Err(e) if e.kind() == Unsupported => {
            let mut found = SchedAttr::default();
            found.policy = sched_getscheduler(tid)?;
            found.priority = sched_getparam(tid)? as u32;
            if found.policy & RESET != 0 {
                found.policy ^= RESET;
                found.flags = RESET_ON_FORK;
            }
            Ok(found)
        }
        result => result,
    }
}

fn report(out: &mut Reports, id: u32, tid: u32, when: &str) -> Result<(), Failure> {
    let id = if id == 0 { std::process::id() } else { id };
    let found = attributes(tid).map_err(|e| format!("failed to get pid {id}'s policy: {}", bu_diag::file_error(&e)))?;
    let name = POLICIES.iter().find(|known| known.1 == found.policy).ok_or("unknown scheduling policy")?.2;
    let reset = if found.flags & RESET_ON_FORK == 0 { "" } else { "|SCHED_RESET_ON_FORK" };
    out.line(format_args!("pid {id}'s {when} scheduling policy: SCHED_{name}{reset}"));
    out.line(format_args!("pid {id}'s {when} scheduling priority: {}", found.priority));
    let SchedAttr { runtime, deadline, period, .. } = found;
    match found.policy {
        DEADLINE => out
            .line(format_args!("pid {id}'s {when} runtime/deadline/period parameters: {runtime}/{deadline}/{period}")),
        // An older kernel has none for these.
        OTHER | BATCH if runtime > 0 => out.line(format_args!("pid {id}'s {when} runtime parameter: {runtime}")),
        _ => {}
    }
    Ok(())
}

fn limits(out: &mut Reports) -> Result<(), Failure> {
    // The original has no line for the last one.
    for (_, policy, name) in POLICIES.into_iter().filter(|known| known.1 != EXT) {
        match sched_priority_range(policy) {
            Ok((least, most)) => out.line(format_args!("SCHED_{name} min/max priority\t: {least}/{most}")),
            // FreeBSD has only the first three.
            Err(e) if e.kind() == InvalidInput => out.line(format_args!("SCHED_{name} is not supported")),
            Err(e) => return Err(bu_diag::file_error(&e).into()),
        }
    }
    Ok(())
}

/// What to set.
struct Wanted {
    policy: u32,
    priority: i32,
    reset: bool,
    runtime: u64,
    deadline: u64,
    period: u64,
}
impl Wanted {
    fn check(&self) -> Result<(), Failure> {
        if self.runtime > 0 && !matches!(self.policy, OTHER | BATCH | DEADLINE) {
            return Err("--sched-runtime option is supported for SCHED_OTHER, SCHED_BATCH and SCHED_DEADLINE".into());
        }
        if self.deadline.max(self.period) > 0 && self.policy != DEADLINE {
            return Err("--sched-{deadline,period} options are supported for SCHED_DEADLINE only".into());
        }
        // A system that lacks the policy says so when it is set.
        let known = sched_priority_range(self.policy);
        if known.is_ok_and(|(least, most)| !(least..=most).contains(&self.priority)) {
            let priority = self.priority;
            return Err(
                format!("unsupported priority value for the policy: {priority}: see --max for valid range").into()
            );
        }
        Ok(())
    }

    fn set(&self, tid: u32) -> io::Result<()> {
        let mut attr = match getattr(tid) {
            // FreeBSD has the older call alone.
            Err(e) if e.kind() == Unsupported && self.policy != DEADLINE && self.runtime == 0 => {
                return sched_setscheduler(tid, self.policy | if self.reset { RESET } else { 0 }, self.priority);
            }
            result => result?,
        };
        // The nice value stays as it is. A process in real time does not tell its own above.
        attr.nice = getpriority(Scope::Process, tid)?;
        attr.policy = self.policy;
        attr.flags = if self.reset { RESET_ON_FORK } else { 0 };
        attr.priority = self.priority as u32;
        (attr.runtime, attr.deadline, attr.period) = (self.runtime, self.deadline, self.period);
        if self.policy == DEADLINE {
            // What was not given is as long as what holds it.
            attr.deadline = if attr.deadline == 0 { attr.period } else { attr.deadline };
            attr.runtime = if attr.runtime == 0 { attr.deadline } else { attr.runtime };
        }
        setattr(tid, &attr)
    }
}

fn run(args: &[OsString], out: &mut Reports) -> Result<ExitCode, Failure> {
    let (parsed, end) = bu_opt::getopt_leading(OPTIONS, args);
    let mut wanted = Wanted { policy: RR, priority: 0, reset: false, runtime: 0, deadline: 0, period: 0 };
    let (mut all, mut verbose, mut process) = (false, false, None);
    let time = |value: &OsStr, what: &str| {
        let bad = |bad| message(&format!("invalid {what} argument"), value, bad);
        decimal(value, 0, i64::MAX).map(|n| n as u64).map_err(bad)
    };
    // The original acts on its options one after another.
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        match option.name {
            "help" => return Ok(Diagnostics("chrt").help(HELP, 0)),
            "version" => return Ok(Diagnostics("chrt").version(env!("CARGO_PKG_VERSION"), 0)),
            "max" => return limits(out).map(|()| ExitCode::SUCCESS),
            "pid" => {
                let last = args.last().map_or(OsStr::new(""), |word| word);
                let bad = |bad| message("invalid PID argument", last, bad);
                process = Some(int32(last).map_err(bad)?);
            }
            "all-tasks" => all = true,
            "verbose" => verbose = true,
            "reset-on-fork" => wanted.reset = true,
            "sched-runtime" => wanted.runtime = time(value, "runtime")?,
            "sched-deadline" => wanted.deadline = time(value, "deadline")?,
            "sched-period" => wanted.period = time(value, "period")?,
            name => match POLICIES.iter().find(|known| known.0 == name) {
                Some(known) => wanted.policy = known.1,
                None => return Err(format!("--{name} is not supported").into()),
            },
        }
    }
    end.map_err(Failure::Usage)?;
    let operands = parsed.operands;
    // The original takes the last word for the PID, and passes over one before it.
    if process.is_some() && operands.len() > 2 {
        return Err(Failure::Usage("only one PID can be given".into()));
    }
    let id = match process {
        Some(n) => u32::try_from(n).map_err(|_| format!("invalid PID argument: '{n}'"))?,
        None => 0,
    };
    let tids = || {
        bu_sched::threads(id, all).map_err(|e| format!("failed to get the threads of pid {id}: {}", e.to_string_lossy()))
    };
    if process.is_some() && operands.len() == 1 {
        for tid in tids()? {
            report(out, if all { tid } else { id }, tid, "current")?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    let Some(&first) = operands.first() else { return Err(Failure::Usage("bad usage".into())) };
    // The policies without priorities go without one, as in later releases of the original.
    let bare = process.is_none() && !matches!(wanted.policy, 1 | RR) && int32(first).is_err();
    if operands.len() < 2 && !bare {
        return Err(Failure::Usage("bad usage".into()));
    }
    if !bare {
        wanted.priority = int32(first).map_err(|bad| message("invalid priority argument", first, bad))?;
    }
    wanted.check()?;
    let tids = tids()?;
    let name = |tid| if all { tid } else { id };
    if verbose && process.is_some() {
        for &tid in &tids {
            report(out, name(tid), tid, "current")?;
        }
    }
    for &tid in &tids {
        let failed = |e| format!("failed to set pid {}'s policy: {}", name(tid), bu_diag::file_error(&e));
        wanted.set(tid).map_err(failed)?;
    }
    if verbose {
        for &tid in &tids {
            report(out, name(tid), tid, "new")?;
        }
    }
    if process.is_some() {
        return Ok(ExitCode::SUCCESS);
    }
    let command = &operands[usize::from(!bare)..];
    Ok(bu_sched::launch("chrt", command[0], &command[1..]).into())
}
