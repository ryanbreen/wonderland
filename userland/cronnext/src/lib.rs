#![forbid(unsafe_code)]
use bu_cron::spool;
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, IsTerminal, Write},
    process::ExitCode,
};
use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
const NAME: &str = "cronnext";
const HELP:&str="Usage: cronnext [-sa] [-i USERS] [-e USERS] [-t START] [-q END] [-j TEXT] [-lcf] [TABLE ...]\nFind the earliest matching minute. -l lists tied jobs, -c lists each table and its next runs, and -f lists runs through END.";
const OPTIONS: &[Spec] = &[
    Spec::new("i", Some('i'), Arg::Required),
    Spec::new("e", Some('e'), Arg::Required),
    Spec::new("s", Some('s'), Arg::Flag),
    Spec::new("a", Some('a'), Arg::Flag),
    Spec::new("t", Some('t'), Arg::Required),
    Spec::new("q", Some('q'), Arg::Required),
    Spec::new("j", Some('j'), Arg::Required),
    Spec::new("l", Some('l'), Arg::Flag),
    Spec::new("c", Some('c'), Arg::Flag),
    Spec::new("f", Some('f'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let p = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => {
            let mut err = io::stderr().lock();
            let _ = write!(err, "{NAME}: ");
            let _ = err.write_all(e.as_encoded_bytes());
            let _ = writeln!(err);
            return ExitCode::FAILURE;
        }
    };
    for o in &p.options {
        match o.name {
            "help" | "usage" => return bu_sys::finish(NAME, writeln!(bu_sys::stdout(), "{HELP}")),
            "version" => return bu_diag::Diagnostics(NAME).version(env!("CARGO_PKG_VERSION"), 0),
            _ => (),
        }
    }
    match run(p) {
        Ok(n) => ExitCode::from(n),
        Err(e) => bu_sys::finish(NAME, Err(e)),
    }
}
/// One run of a job, as the listings show it.
#[derive(Clone)]
struct Run {
    time: i64,
    user: Vec<u8>,
    command: Vec<u8>,
    stars: u8,
}
/// Text of a table, or its name. A user's own control characters must not reach the
/// terminal of whoever lists the tables.
fn put(out: &mut impl Write, text: &[u8], terminal: bool) -> io::Result<()> {
    if !terminal {
        return out.write_all(text);
    }
    let octal = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("\\{b:03o}")).collect() };
    let mut shown = String::new();
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c.is_control() {
                true => shown += &octal(c.encode_utf8(&mut [0; 4]).as_bytes()),
                false => shown.push(c),
            }
        }
        shown += &octal(chunk.invalid());
    }
    out.write_all(shown.as_bytes())
}
impl Run {
    fn list(
        &self,
        out: &mut impl Write,
        indent: &str,
        zone: &bu_time::Zone,
        terminal: bool,
    ) -> io::Result<()> {
        let date = bu_time::Timestamp::new(self.time, 0)
            .and_then(|t| zone.format(t, "%a %b %e %H:%M:%S %Y"))
            .map_err(|_| io::Error::other("invalid date"))?;
        let names: Vec<_> = [
            (1, "MIN_STAR"),
            (2, "HR_STAR"),
            (4, "DOM_STAR"),
            (8, "DOW_STAR"),
            (32, "DONT_LOG"),
        ]
        .into_iter()
        .filter(|(bit, _)| self.stars & bit != 0)
        .map(|(_, name)| name)
        .collect();
        write!(out, "{indent}- user: ")?;
        put(out, &self.user, terminal)?;
        write!(out, "\n{indent}  cmd: \"")?;
        put(out, &self.command, terminal)?;
        write!(
            out,
            "\"\n{indent}  flags: 0x{:02X}\n{indent}  flagnames:",
            self.stars
        )?;
        for (i, name) in names.iter().enumerate() {
            write!(out, "{}{name}", if i == 0 { " " } else { "|" })?;
        }
        writeln!(
            out,
            "\n{indent}  delay: 0\n{indent}  next: {}\n{indent}  nextstring: {date}",
            self.time
        )
    }
}
/// Where a table came from.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    System,
    /// A table of the spool, and the user ID of its account.
    Personal(u32),
    Named,
}
/// The tables of a folder by name, without the copies that editors and packages leave.
fn folder(root: &str) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(found),
        Err(e) => {
            bu_sys::eprintln!("{root}: {}", bu_diag::file_error(&e));
            return Ok(found);
        }
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.as_encoded_bytes();
        let copy = [&b"~"[..], b".rpmsave", b".rpmorig", b".rpmnew"];
        if !matches!(name[0], b'.' | b'#')
            && !copy.iter().any(|end| name.ends_with(end))
            && entry.path().is_file()
        {
            found.push(entry.path())
        }
    }
    found.sort();
    Ok(found)
}
fn run(p: Parsed<'_>) -> io::Result<u8> {
    let has = |key| p.options.iter().any(|o| o.name == key);
    let value = |key| {
        p.options
            .iter()
            .rev()
            .find(|o| o.name == key)
            .and_then(|o| o.value)
    };

    // A time is the number that its text starts with, or 0.
    let epoch = |k| {
        value(k).map(|s| {
            let text = s.to_string_lossy();
            let text = text.trim_ascii_start();
            let (sign, digits) = match text.strip_prefix('-') {
                Some(digits) => (-1, digits),
                None => (1, text.strip_prefix('+').unwrap_or(text)),
            };
            let count = digits.bytes().take_while(u8::is_ascii_digit).count();
            sign * digits[..count]
                .parse::<i64>()
                .unwrap_or(0)
                .min(253402300799)
        })
    };
    let start = epoch("t").unwrap_or(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_secs() as i64,
    );
    // The first whole minute that is not before the start.
    let start = (start + 59).div_euclid(60) * 60;
    let end = epoch("q");
    if has("f") && end.is_none() {
        bu_sys::eprintln!("no ending time specified: -f requires -q\n{HELP}");
        return Ok(1);
    }
    let mut tables = Vec::new();
    if has("a") || p.operands.is_empty() {
        if !has("s") {
            let system = PathBuf::from("/etc/crontab");
            if system.try_exists()? {
                tables.push((system, Kind::System))
            }
            tables.extend(folder("/etc/cron.d")?.into_iter().map(|p| (p, Kind::System)));
        }
        for path in folder(spool::ROOT)? {
            let name = path.file_name().unwrap_or_default().as_encoded_bytes();
            if let Some(user) = bu_sys::accounts::user(name) {
                tables.push((path, Kind::Personal(user.uid)))
            }
        }
    }
    tables.extend(p.operands.iter().map(|s| (PathBuf::from(*s), Kind::Named)));
    let zone = bu_time::Zone::load(std::env::var("TZ").ok().as_deref())
        .map_err(|_| io::Error::other("invalid time zone"))?;
    let mut out = bu_sys::stdout();
    let terminal = io::stdout().is_terminal();
    if has("c") {
        writeln!(out, "spool: {}\ncrontabs:", spool::ROOT)?;
    }
    let mut runs = Vec::new();
    let mut nearest: Vec<Run> = Vec::new();
    for (path, kind) in tables {
        let system = kind == Kind::System;
        let owner = match kind {
            Kind::System => OsStr::new("*system*"),
            Kind::Personal(_) => path.file_name().unwrap_or_default(),
            Kind::Named => path.as_os_str(),
        };
        let listed = |s: &OsStr| {
            s.as_encoded_bytes()
                .split(|c| *c == b',')
                .any(|x| x == owner.as_encoded_bytes())
        };
        if value("i").is_some_and(|s| !listed(s)) || value("e").is_some_and(listed) {
            continue;
        }
        let complain = |reason: &str| {
            let mut err = io::stderr().lock();
            let _ = err.write_all(path.as_os_str().as_encoded_bytes());
            let _ = writeln!(err, "{reason}");
        };
        let data = match kind {
            Kind::System => spool::read_system(&path),
            Kind::Personal(uid) => spool::read_personal(&path, uid),
            Kind::Named if path.is_dir() => {
                complain(" is a directory - skipping");
                continue;
            }
            Kind::Named => std::fs::File::open(&path).and_then(spool::bounded),
        };
        let data = match data {
            Ok(data) => data,
            Err(e) => {
                complain(&format!(": {}", bu_diag::file_error(&e)));
                continue;
            }
        };
        if has("c") {
            for (key, text) in [
                ("  - user: \"", owner),
                ("\"\n    crontab: ", path.as_os_str()),
            ] {
                out.write_all(key.as_bytes())?;
                put(&mut out, text.as_encoded_bytes(), terminal)?;
            }
            writeln!(out, "\n    system: {}\n    entries:", u8::from(system))?;
        }
        // The listings give a table's last line first.
        for line in bu_cron::warnings(&data, false) {
            bu_sys::eprintln!("{line}");
        }
        // Only root's own table may keep a job out of the log.
        let quiet = !matches!(kind, Kind::Personal(1..));
        for job in bu_cron::valid(&data, system, quiet)?.iter().rev() {
            let command = job.text.as_slice();
            let user = if system {
                job.user.clone()
            } else {
                owner.as_encoded_bytes().to_vec()
            };
            if let Some(pattern) = value("j").filter(|s| !s.is_empty()) {
                if !command
                    .windows(pattern.len())
                    .any(|w| w == pattern.as_encoded_bytes())
                {
                    continue;
                }
            }
            let mut after = start - 60;
            let limit = end.unwrap_or(start + 8 * 366 * 86400);
            while after < limit {
                let minutes = ((limit - after) / 60).min(8 * 366 * 1440) as u32;
                let Some(time) = job.next_after(after, minutes)? else {
                    break;
                };
                let run = Run {
                    time,
                    user: user.clone(),
                    command: command.to_vec(),
                    stars: job.stars,
                };
                if has("c") {
                    run.list(&mut out, "      ", &zone, terminal)?;
                }
                if after < start {
                    match nearest.first().map_or(time, |r| r.time) {
                        first if first > time => nearest = vec![run.clone()],
                        first if first == time => nearest.push(run.clone()),
                        _ => (),
                    }
                }
                if !has("f") {
                    break;
                }
                // -c has printed them, and there can be one for each minute of years.
                if !has("c") {
                    runs.push(run);
                }
                after = time;
            }
        }
    }
    if has("f") && !has("c") {
        writeln!(out, "jobs:")?;
        for run in &runs {
            run.list(&mut out, "  ", &zone, terminal)?;
        }
    }
    let Some(first) = nearest.first() else {
        return Ok(1);
    };
    writeln!(out, "next: {}", first.time)?;
    if has("l") {
        writeln!(out, "nextjobs:")?;
        for run in &nearest {
            run.list(&mut out, "  ", &zone, terminal)?;
        }
    }
    Ok(0)
}

#[test]
fn a_table_sends_no_control_characters_to_a_terminal() {
    let text = b"echo caf\xc3\xa9\x1b]0;x\x07\xc2\x9b\x9b\t%";
    let shown = |terminal| {
        let mut out = Vec::new();
        put(&mut out, text, terminal).unwrap();
        out
    };
    assert_eq!(shown(false), text);
    let escaped = r"echo café\033]0;x\007\302\233\233\011%";
    assert_eq!(shown(true), escaped.as_bytes());
}
