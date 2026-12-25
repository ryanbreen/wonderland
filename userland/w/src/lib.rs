//! w(1), proc_pid_stat(5), and proc_loadavg(5).
#![forbid(unsafe_code)]
use bu_opt::{Arg::Flag, Parsed, Spec};
use bu_proc::{Proc, Stat};
use bu_utmp::{self as db, column};
use std::{
    cmp::Reverse,
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs::Metadata,
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::Path,
    process::ExitCode,
};

fn ticks(r: &Stat) -> Option<u64> {
    u64::try_from(r.field(14)?.checked_add(r.field(15)?)?).ok()
}
fn command(proc: &Proc, r: &Stat) -> Vec<u8> {
    let args = proc.cmdline(r.pid).unwrap_or_default().join(&b' ');
    if !args.is_empty() {
        return args;
    }
    let ended: &[u8] = if r.state == b'Z' { b" <defunct>" } else { b"" };
    [b"[".as_slice(), &r.comm, b"]", ended].concat()
}
/// What the processes of a session do.
#[derive(Debug, PartialEq, Eq)]
pub struct Job {
    /// USER_HZ ticks of every process on the terminal.
    pub all: u64,
    /// The ticks of the process that `what` names, when they are known.
    pub own: Option<u64>,
    /// The process that the session began with, and the one that `what` names.
    pub pids: (u32, u32),
    pub what: Vec<u8>,
}
impl Job {
    /// The process `r` of a session that began with `leader`.
    fn new(proc: &Proc, all: u64, leader: u32, r: &Stat) -> Option<Self> {
        Some(Self {
            all,
            own: Some(ticks(r)?).filter(|&t| t != 0),
            pids: (leader, r.pid),
            what: command(proc, r),
        })
    }
}
/// The newest of some processes, and the lowest process ID of those as new.
fn newest<'a>(list: impl IntoIterator<Item = &'a Stat>) -> Option<&'a Stat> {
    list.into_iter()
        .max_by_key(|r| (r.field(22).unwrap_or(0), Reverse(r.pid)))
}
/// The processes on a terminal, and what they used together.
fn on<'a>(rows: &'a [Stat], line: &[u8]) -> (Vec<&'a Stat>, u64) {
    let list: Vec<_> = rows
        .iter()
        .filter(|r| r.tty != 0 && bu_proc::terminal(r.tty).as_bytes() == line)
        .collect();
    let all = list.iter().filter_map(|r| ticks(r));
    let all = all.fold(0, u64::saturating_add);
    (list, all)
}
/// What runs in the foreground of a terminal: the newest process there, and of
/// the user `owner` if any of that user's is. `leader` is the process that
/// began the session.
pub fn activity(
    proc: &Proc,
    rows: &[Stat],
    line: &[u8],
    owner: Option<u32>,
    leader: u32,
) -> Option<Job> {
    let (list, all) = on(rows, line);
    let front = foreground(&list);
    let mine = front.iter().filter(|r| owned(proc, r, owner)).copied();
    Job::new(proc, all, leader, newest(mine).or_else(|| newest(front))?)
}
fn foreground<'a>(list: &[&'a Stat]) -> Vec<&'a Stat> {
    let front = |r: &&&Stat| r.field(8).is_some_and(|g| g > 0 && r.field(5) == Some(g));
    list.iter().filter(front).copied().collect()
}
fn owned(proc: &Proc, r: &Stat, owner: Option<u32>) -> bool {
    // The real user and the effective one.
    let runs = |uid: u32| {
        let status = proc.status(r.pid).ok()?;
        let ids = String::from_utf8_lossy(status.get(b"Uid".as_slice())?).into_owned();
        let mut ids = ids.split_whitespace().take(2);
        Some(ids.any(|id| id.parse() == Ok(uid)))
    };
    owner.is_none_or(|uid| runs(uid) == Some(true))
}
/// The same for a session of logind, as Debian 13's w has it: when nothing of
/// the user's is in the foreground, the process that registered the session is
/// named, and a session has no row once that process has ended.
fn registered(
    proc: &Proc,
    rows: &[Stat],
    line: &[u8],
    owner: Option<u32>,
    leader: u32,
) -> Option<Job> {
    let first = proc.stat(leader).ok()?;
    let (list, all) = on(rows, line);
    let mine = foreground(&list);
    let mine = mine.into_iter().filter(|r| owned(proc, r, owner));
    Job::new(proc, all, leader, newest(mine).unwrap_or(&first))
}
/// A terminal that processes run on, whoever logged in there.
struct Terminal {
    line: Vec<u8>,
    /// When its first process began, in ticks since the system did.
    start: i128,
    job: Job,
}
/// The terminals, in the order of their numbers. The newest process of each is
/// the one to name, and the lowest process ID when several are as new.
fn terminals(proc: &Proc, rows: &[Stat]) -> Vec<Terminal> {
    let numbers: BTreeSet<_> = rows.iter().map(|r| r.tty).filter(|&t| t != 0).collect();
    let terminal = |tty| {
        let line = bu_proc::terminal(tty);
        let (list, all) = on(rows, line.as_bytes());
        let start = |r: &&Stat| (r.field(22).unwrap_or(0), r.pid);
        let (start, first) = list.iter().map(start).min()?;
        Some(Terminal {
            job: Job::new(proc, all, first, newest(list)?)?,
            line: line.into(),
            start,
        })
    };
    numbers.into_iter().filter_map(terminal).collect()
}
/// A time as the columns have it. The old style leaves out one of less than a
/// minute, and has its m after minutes and not after hours.
fn elapsed(ticks: u64, old: bool) -> String {
    let s = ticks / 100;
    let (minutes, hours) = if old { ("m", " ") } else { (" ", "m") };
    if s <= 60 {
        if old {
            String::new()
        } else {
            format!("{}.{:02}s", s, ticks % 100)
        }
    } else if s < 3600 {
        format!("{}:{:02}{minutes}", s / 60, s % 60)
    } else if s < 2 * 86400 {
        format!("{}:{:02}{hours}", s / 3600, s / 60 % 60)
    } else {
        format!("{}days", s / 86400)
    }
}
/// Minutes since boot and the load averages: proc_uptime(5) and
/// proc_loadavg(5), or kern.boottime and getloadavg(3) on macOS.
#[cfg(not(target_os = "macos"))]
fn clock(proc: &Proc, _now: i64) -> io::Result<(u64, [f64; 3])> {
    let up = proc.read("uptime")?;
    let minutes = String::from_utf8_lossy(&up)
        .split('.')
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| io::Error::other("invalid uptime"))?
        / 60;
    Ok((minutes, proc.loadavg()?.averages))
}
#[cfg(target_os = "macos")]
fn clock(_proc: &Proc, now: i64) -> io::Result<(u64, [f64; 3])> {
    let up = u64::try_from(now - bu_sys::sysinfo::boot_time()?.0)
        .map_err(|_| io::Error::other("invalid uptime"))?;
    Ok((up / 60, bu_sys::load_averages()?))
}
/// The width of a column that a variable may set.
fn width(variable: &str, (what, end): (&str, &str), usual: usize, most: usize) -> usize {
    let Some(value) = std::env::var_os(variable) else {
        return usual;
    };
    let value = value.to_str().and_then(|v| v.parse().ok());
    value.filter(|n| (8..=most).contains(n)).unwrap_or_else(|| {
        bu_sys::eprintln!(
            "w: {what} length environment {variable} must be between 8 and {most}, ignoring{end}"
        );
        usual
    })
}
/// The columns of the screen: COLUMNS, or those of the terminal that standard
/// output is. Any other output has no end of a line.
fn screen() -> Option<usize> {
    if let Some(value) = std::env::var_os("COLUMNS") {
        return Some(value.to_str().and_then(|v| v.parse().ok()).unwrap_or(0));
    }
    let size = bu_sys::terminal::window_size(io::stdout().as_fd()).ok()?;
    Some(size.ws_col.into()).filter(|&n| n != 0)
}
/// The start of a command line that has at most `room` bytes, with a question
/// mark for each control character and each byte that is not UTF-8. A process
/// chooses its own arguments, which must not reach the terminal as they are.
fn shown(what: &[u8], room: usize) -> Vec<u8> {
    let mut text = Vec::new();
    for chunk in what.utf8_chunks() {
        let valid = chunk.valid().chars();
        let bad = chunk.invalid().iter().map(|_| '?');
        for c in valid
            .map(|c| if c.is_control() { '?' } else { c })
            .chain(bad)
        {
            if text.len() + c.len_utf8() > room {
                return text;
            }
            text.extend(c.encode_utf8(&mut [0; 4]).as_bytes())
        }
    }
    text
}
/// One line of the list.
struct Line {
    user: Vec<u8>,
    line: Vec<u8>,
    from: Vec<u8>,
    seconds: i64,
    idle: Option<i64>,
    job: Option<Job>,
    leader: u32,
}
fn run(p: Parsed<'_>) -> io::Result<()> {
    if p.operands.len() > 1 {
        return Err(db::cli::extra());
    }
    let has = |key| p.options.iter().any(|o| o.name == key);
    let from = p.options.iter().filter(|o| o.name == "from").count() % 2 == 0;
    let (short, old) = (has("short"), has("old-style"));
    let user_width = width("PROCPS_USERLEN", ("User", "."), 8, 32);
    let from_width = width("PROCPS_FROMLEN", ("from", ""), 16, 256);
    let logins = db::logins()?;
    let sessions: Vec<_> = logins.records.iter().collect();
    let proc = Proc::new("/");
    let mut out = bu_sys::stdout();
    let now = db::now();
    let zone = db::zone();
    let date = |s, fmt| db::date(&zone, s, fmt);
    if !has("no-header") {
        let (minutes, [a, b, c]) = clock(&proc, now)?;
        let numbers = bu_nls::Numbers::current();
        let average = |load: f64| numbers.text(&format!("{load:.2}"));
        write!(out, " {} up ", date(now, "%T"))?;
        if minutes >= 1440 {
            write!(
                out,
                "{} day{}, ",
                minutes / 1440,
                if minutes / 1440 == 1 { "" } else { "s" }
            )?;
        }
        if minutes / 60 % 24 == 0 {
            write!(out, "{} min", minutes % 60)?;
        } else {
            write!(out, "{:2}:{:02}", minutes / 60 % 24, minutes % 60)?;
        }
        writeln!(
            out,
            ",  {} user{},  load average: {}, {}, {}",
            sessions.len(),
            if sessions.len() == 1 { "" } else { "s" },
            average(a),
            average(b),
            average(c)
        )?;
        write!(out, "{:user_width$} TTY      ", "USER")?;
        if from {
            write!(out, "{:from_width$} ", "FROM")?;
        } else {
            write!(out, " ")?;
        }
        writeln!(
            out,
            "{}",
            if short {
                "  IDLE WHAT"
            } else {
                "LOGIN@   IDLE   JCPU   PCPU  WHAT"
            }
        )?;
    }
    let wanted = |user: &[u8]| {
        let operand = p.operands.first();
        operand.is_none_or(|s| s.as_encoded_bytes() == user)
    };
    // Read the process table only for sessions that the user operand keeps.
    let sessions: Vec<_> = sessions.into_iter().filter(|r| wanted(&r.user)).collect();
    let rows = if sessions.is_empty() && !has("terminal") {
        Vec::new()
    } else {
        proc.select(|s| s.tty != 0)?
    };
    let idle = |tty: Option<&Metadata>| tty.map(|m| now.saturating_sub(m.atime()).max(0));
    let mut lines = Vec::new();
    if has("terminal") {
        let began = began(&proc, now)?;
        for t in terminals(&proc, &rows) {
            let device = Path::new("/dev").join(OsStr::from_bytes(&t.line));
            let device = device.metadata().ok();
            let uid = device.as_ref().map(|m| m.uid());
            let user = match uid {
                Some(uid) => proc.user(uid).unwrap_or_else(|_| uid.to_string().into()),
                None => b"?".into(),
            };
            if wanted(&user) {
                lines.push(Line {
                    user,
                    line: t.line,
                    from: b"-".into(),
                    seconds: began + (t.start / 100) as i64,
                    idle: idle(device.as_ref()),
                    leader: t.job.pids.0,
                    job: Some(t.job),
                })
            }
        }
    } else {
        for r in sessions {
            let leader = u32::try_from(r.pid).unwrap_or(0);
            // Without -u, what another user runs there, as after su(1),
            // gives way to what the user of the session runs.
            let owner = if has("no-current") {
                None
            } else {
                proc.user_id(&r.user).ok().flatten().or(Some(u32::MAX))
            };
            let job = if logins.registered {
                registered(&proc, &rows, &r.line, owner, leader)
            } else {
                activity(&proc, &rows, &r.line, owner, leader)
            };
            if logins.registered && job.is_none() {
                continue;
            }
            let remote = if has("ip-addr") && r.address != [0; 16] {
                r.ip().to_string().into_bytes()
            } else if r.host.is_empty() {
                b"-".to_vec()
            } else {
                r.host.clone()
            };
            lines.push(Line {
                user: r.user.clone(),
                line: r.line.clone(),
                from: remote,
                seconds: r.seconds,
                idle: idle(r.tty().as_ref()),
                job,
                leader,
            })
        }
    }
    // What the columns before WHAT leave of the screen.
    let used = 21 + user_width + if from { from_width } else { 0 } + if short { 0 } else { 20 };
    let room = screen().map_or(usize::MAX, |n| n.saturating_sub(used).max(7));
    for l in lines {
        let mut line = Vec::new();
        column(
            &mut line,
            &l.user[..l.user.len().min(user_width)],
            user_width,
        );
        line.push(b' ');
        column(&mut line, &l.line[..l.line.len().min(8)], 8);
        line.push(b' ');
        if from {
            column(
                &mut line,
                &l.from[..l.from.len().min(from_width)],
                from_width,
            );
        }
        line.push(b' ');
        if !short {
            let fmt = match now.saturating_sub(l.seconds) {
                0..86400 => "%H:%M",
                86400..604800 => "%a%H",
                _ => "%d%b%y",
            };
            write!(line, "{:<7}", date(l.seconds, fmt))?;
        }
        let idle = match l.idle {
            Some(s) => elapsed((s as u64).saturating_mul(100), old),
            None if l.line.is_empty() => String::new(),
            None => "?".into(),
        };
        write!(line, "{idle:>width$}", width = if short { 6 } else { 7 })?;
        if !short {
            let all = l.job.as_ref().map(|j| elapsed(j.all, old));
            write!(line, " {:>6}", all.unwrap_or("?".into()))?;
            match l.job.as_ref().and_then(|j| j.own) {
                Some(own) => write!(line, " {:>6}", elapsed(own, old))?,
                None => line.extend_from_slice(b"   ?   "),
            }
        }
        line.push(b' ');
        let mut what = Vec::new();
        if has("pids") {
            match &l.job {
                Some(j) => write!(what, "{}/{} ", j.pids.0, j.pids.1)?,
                None => write!(what, "{}/? ", l.leader)?,
            }
        }
        what.extend(l.job.map_or(b"-".to_vec(), |j| j.what));
        line.extend(shown(&what, room));
        line.push(b'\n');
        out.write_all(&line)?;
    }
    Ok(())
}
/// When the system started, in seconds since the Epoch.
#[cfg(not(target_os = "macos"))]
fn began(proc: &Proc, now: i64) -> io::Result<i64> {
    let up = proc.read("uptime")?;
    let up = String::from_utf8_lossy(&up);
    let up: f64 = up
        .split_whitespace()
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| io::Error::other("invalid uptime"))?;
    Ok(now - up as i64)
}
#[cfg(target_os = "macos")]
fn began(_proc: &Proc, _now: i64) -> io::Result<i64> {
    Ok(bu_sys::sysinfo::boot_time()?.0)
}
const HELP: &str = "[-hustfoip] [USER]
Show session activity and system load.
  -h, --no-header   Omit the summary and headings
  -u, --no-current  Name what runs on a terminal whoever runs it
  -s, --short       Hide login and CPU times
  -t, --terminal    List terminals in place of sessions
  -f, --from        Toggle the remote column
  -o, --old-style   Leave out times of up to a minute
  -i, --ip-addr     Prefer numeric remote addresses
  -p, --pids        Print the process IDs before WHAT";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    db::cli::command(
        "w",
        env!("CARGO_PKG_VERSION"),
        &argv.skip(1).collect::<Vec<_>>(),
        &[
            Spec::new("no-header", Some('h'), Flag),
            Spec::new("no-current", Some('u'), Flag),
            Spec::new("short", Some('s'), Flag),
            Spec::new("terminal", Some('t'), Flag),
            Spec::new("from", Some('f'), Flag),
            Spec::new("old-style", Some('o'), Flag),
            Spec::new("ip-addr", Some('i'), Flag),
            Spec::new("pids", Some('p'), Flag),
            Spec::new("help", None, Flag),
            Spec::new("version", Some('V'), Flag),
        ],
        HELP,
        run,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_change_their_form_at_a_minute_an_hour_and_two_days() {
        let both = |seconds: u64| {
            let ticks = seconds * 100 + 9;
            [elapsed(ticks, false), elapsed(ticks, true)]
        };
        assert_eq!(both(5), ["5.09s", ""]);
        assert_eq!(both(60), ["60.09s", ""]);
        assert_eq!(both(61), ["1:01 ", "1:01m"]);
        assert_eq!(both(3600), ["1:00m", "1:00 "]);
        assert_eq!(both(172_799), ["47:59m", "47:59 "]);
        assert_eq!(both(172_800), ["2days", "2days"]);
    }
    #[test]
    fn a_command_line_is_cut_between_characters_and_has_no_control_character() {
        assert_eq!(shown("vi wörd".as_bytes(), 5), b"vi w");
        assert_eq!(shown("vi wörd".as_bytes(), 6), "vi wö".as_bytes());
        assert_eq!(shown(b"\x1b[2J\xff\t.", 80), b"?[2J??.");
    }
}
