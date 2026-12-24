//! w(1), proc_pid_stat(5), and proc_loadavg(5).
#![forbid(unsafe_code)]
use bu_opt::{Arg::Flag, Parsed, Spec};
use bu_proc::{Proc, Stat};
use bu_utmp::{self as db, column};
use std::{
    ffi::OsString,
    io::{self, Write},
    os::unix::fs::MetadataExt,
    process::ExitCode,
};

fn ticks(r: &Stat) -> Option<u64> {
    u64::try_from(r.field(14)?.checked_add(r.field(15)?)?).ok()
}
fn command(proc: &Proc, r: &Stat) -> Vec<u8> {
    let args = proc.cmdline(r.pid).unwrap_or_default().join(&b' ');
    if args.is_empty() {
        [b"[".as_slice(), &r.comm, b"]"].concat()
    } else {
        args
    }
}
/// The same three values for a session of logind: Debian 13's w shows the process that
/// registered the session, on the terminal or not, and no row once it has ended.
fn registered(proc: &Proc, rows: &[Stat], login: &db::Record) -> Option<(u64, u64, Vec<u8>)> {
    let leader = proc.stat(u32::try_from(login.pid).ok().filter(|&pid| pid > 0)?).ok()?;
    let total = rows
        .iter()
        .filter(|r| r.tty != 0 && bu_proc::terminal(r.tty).as_bytes() == login.line)
        .filter_map(ticks)
        .fold(0, u64::saturating_add);
    Some((total, ticks(&leader)?, command(proc, &leader)))
}
/// USER_HZ ticks on the tty, ticks of the current process, and its argv.
pub fn activity(proc: &Proc, rows: &[Stat], line: &[u8]) -> Option<(u64, u64, Vec<u8>)> {
    let mut total = 0u64;
    let mut current = None;
    for r in rows
        .iter()
        .filter(|r| r.tty != 0 && bu_proc::terminal(r.tty).as_bytes() == line)
    {
        total = total.saturating_add(ticks(r)?);
        let group = r.field(8)?;
        if group > 0 && r.field(5) == Some(group) && r.state != b'Z' {
            let key = (r.field(22).unwrap_or(0), r.pid);
            if current.is_none_or(|(old, _)| key > old) {
                current = Some((key, r));
            }
        }
    }
    let (_, r) = current?;
    Some((total, ticks(r)?, command(proc, r)))
}
fn elapsed(ticks: u64) -> String {
    let s = ticks / 100;
    if s < 60 {
        format!("{}.{:02}s", s, ticks % 100)
    } else if s < 3600 {
        // The space stands where the other forms have their unit.
        format!("{}:{:02} ", s / 60, s % 60)
    } else if s < 86400 {
        format!("{}:{:02}m", s / 3600, s / 60 % 60)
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
fn run(p: Parsed<'_>) -> io::Result<()> {
    if p.operands.len() > 1 {
        return Err(db::cli::extra());
    }
    let has = |key| p.options.iter().any(|o| o.name == key);
    let from = p.options.iter().filter(|o| o.name == "from").count() % 2 == 0;
    let short = has("short");
    let logins = db::logins()?;
    let sessions: Vec<_> = logins.records.iter().collect();
    let proc = Proc::new("/");
    let mut out = io::stdout().lock();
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
        write!(out, "USER     TTY      ")?;
        if from {
            write!(out, "FROM             ")?;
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
    // Read the process table only for sessions that the user operand keeps.
    let sessions: Vec<_> = sessions
        .into_iter()
        .filter(|r| {
            p.operands
                .first()
                .is_none_or(|s| s.as_encoded_bytes() == r.user)
        })
        .collect();
    let rows = if sessions.is_empty() {
        Vec::new()
    } else {
        proc.select(|s| s.tty != 0)?
    };
    for r in sessions {
        let job = if logins.registered {
            let Some(job) = registered(&proc, &rows, r) else {
                continue;
            };
            Some(job)
        } else {
            activity(&proc, &rows, &r.line)
        };
        let mut line = Vec::new();
        column(&mut line, &r.user[..r.user.len().min(8)], 8);
        line.push(b' ');
        column(&mut line, &r.line[..r.line.len().min(8)], 8);
        line.push(b' ');
        if from {
            let remote = if has("ip-addr") && r.address != [0; 16] {
                r.ip().to_string().into_bytes()
            } else if r.host.is_empty() {
                b"-".to_vec()
            } else {
                r.host.clone()
            };
            column(&mut line, &remote[..remote.len().min(16)], 16);
            line.push(b' ');
        } else {
            line.push(b' ');
        }
        if !short {
            let fmt = match now.saturating_sub(r.seconds) {
                0..86400 => "%H:%M",
                86400..604800 => "%a%H",
                _ => "%d%b%y",
            };
            write!(line, "{:<7}", date(r.seconds, fmt))?;
        }
        let idle = r
            .tty()
            .map(|m| elapsed((now.saturating_sub(m.atime()).max(0) as u64).saturating_mul(100)))
            .unwrap_or_else(|| if r.line.is_empty() { "" } else { "?" }.into());
        write!(line, "{idle:>width$}", width = if short { 6 } else { 7 })?;
        let (job, cpu, what) = match job {
            Some((all, fg, argv)) => (
                elapsed(all),
                if fg == 0 { "?".into() } else { elapsed(fg) },
                argv,
            ),
            None => ("?".into(), "?".into(), b"-".to_vec()),
        };
        if !short {
            write!(line, " {job:>6}")?;
            if cpu == "?" {
                line.extend_from_slice(b"   ?   ");
            } else {
                write!(line, " {cpu:>6}")?;
            }
        }
        line.push(b' ');
        line.extend(what);
        line.push(b'\n');
        out.write_all(&line)?;
    }
    Ok(())
}
const HELP: &str = "[-hsfi] [USER]
Show session activity and system load.
  -h, --no-header   Omit the summary and headings
  -s, --short       Hide login and CPU times
  -f, --from        Toggle the remote column
  -i, --ip-addr     Prefer numeric remote addresses";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    db::cli::command(
        "w",
        env!("CARGO_PKG_VERSION"),
        &argv.skip(1).collect::<Vec<_>>(),
        &[
            Spec::new("no-header", Some('h'), Flag),
            Spec::new("short", Some('s'), Flag),
            Spec::new("from", Some('f'), Flag),
            Spec::new("ip-addr", Some('i'), Flag),
            Spec::new("help", None, Flag),
            Spec::new("version", Some('V'), Flag),
        ],
        HELP,
        run,
    )
}
