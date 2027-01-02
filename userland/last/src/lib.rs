//! last(1) and lastb(1). Pair records before applying display filters.
#![forbid(unsafe_code)]
use bu_opt::{Arg::*, Parsed, Spec};
use bu_time::moment;
use bu_utmp::{self as db, column, Record};
use std::{
    borrow::Cow,
    collections::HashMap,
    ffi::{OsStr, OsString},
    io::{self, Read, Seek, SeekFrom, Write},
    net::IpAddr,
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
    time::Duration,
};
mod logins;
const HELP: &str = "[OPTION]... [USER|TTY]...
Read login history backwards. Select sessions by login or terminal.
  -n, --limit N       Show at most N entries
  -f, --file FILE     Read this log (repeatable)
  -s, --since TIME    Show only entries from this time on
  -t, --until TIME    Read the log only up to this time
  -p, --present TIME  Show who was there at this time
  -F, --fulltimes     Include seconds and years
      --time-format F Show times as notime, short, full, or iso
  -x, --system        Include shutdowns and run level changes
  -w, --fullnames     Keep long login and host fields
  -a, --hostlast      Move the remote field to the end
  -d, --dns           Look the addresses up and print the names of the hosts
  -i, --ip            Print numeric addresses
  -R, --nohostname    Omit the remote field
  -S, --service       Show the service that began a session (wtmpdb only)
  -j, --json          Print JSON (wtmpdb only)";
const OPTIONS: [Spec; 27] = [
    Spec::new("limit", Some('n'), Required),
    Spec::new("file", Some('f'), Required),
    Spec::new("since", Some('s'), Required),
    Spec::new("until", Some('t'), Required),
    Spec::new("present", Some('p'), Required),
    Spec::new("fulltimes", Some('F'), Flag),
    Spec::new("time-format", None, Required),
    Spec::new("system", Some('x'), Flag),
    Spec::new("fullnames", Some('w'), Flag),
    Spec::new("hostlast", Some('a'), Flag),
    Spec::new("nohostname", Some('R'), Flag),
    Spec::new("dns", Some('d'), Flag),
    Spec::new("ip", Some('i'), Flag),
    Spec::new("service", Some('S'), Flag),
    Spec::new("json", Some('j'), Flag),
    Spec::new("help", Some('h'), Flag),
    Spec::new("version", Some('V'), Flag),
    Spec::short_only("0", '0'),
    Spec::short_only("1", '1'),
    Spec::short_only("2", '2'),
    Spec::short_only("3", '3'),
    Spec::short_only("4", '4'),
    Spec::short_only("5", '5'),
    Spec::short_only("6", '6'),
    Spec::short_only("7", '7'),
    Spec::short_only("8", '8'),
    Spec::short_only("9", '9'),
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    history(false, env!("CARGO_PKG_VERSION"), argv)
}
pub fn history(bad: bool, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args = argv.skip(1).collect::<Vec<_>>();
    db::cli::command_with_hint(
        if bad { "lastb" } else { "last" },
        version,
        &args,
        &OPTIONS,
        HELP,
        |p| {
            let mut files: Vec<_> = p
                .options
                .iter()
                .filter(|o| o.name == "file")
                .filter_map(|o| o.value)
                .collect();
            let none = files.is_empty();
            if none {
                if bad && cfg!(target_os = "freebsd") {
                    return Err(db::cli::fail("FreeBSD keeps no log of failed logins"));
                }
                files.push(OsStr::new(match bad {
                    true => db::FAILED,
                    false if Path::new(logins::DATABASE).exists() => logins::DATABASE,
                    false => db::LOG,
                }));
            }
            let mut view = View::new(&p)?;
            if none && cfg!(target_os = "macos") {
                return Err(db::cli::fail(match bad {
                    true => "macOS keeps no log of failed logins",
                    false => "not supported on macOS, where /usr/bin/last shows the logins",
                }));
            }
            let mut out = io::BufWriter::with_capacity(1 << 16, bu_sys::stdout());
            let mut shown = Ok(());
            for path in files {
                let done = if !bad && (path == logins::DATABASE || bu_sqlite::is_database(Path::new(path))) {
                    database(path, &p, &mut view, &mut out)
                } else {
                    report(path, &p, bad, &mut view, &mut out)
                };
                // What was written stands before the message of an error.
                shown = out.flush().and(done);
                if shown.is_err() {
                    break;
                }
            }
            let closed = view.close(&mut out).and_then(|()| out.flush());
            shown.and(closed)
        },
    )
}
/// Show the logins of wtmpdb's database.
fn database(path: &OsStr, p: &Parsed<'_>, view: &mut View, out: &mut impl Write) -> io::Result<()> {
    let has = |key| p.options.iter().any(|o| o.name == key);
    let how = logins::Shown {
        operands: &p.operands,
        limit: limit(p)?,
        json: has("json"),
        service: has("service"),
        system: has("system"),
        wide: has("fullnames"),
        hostlast: has("hostlast"),
        nohost: has("nohostname"),
        ip: has("ip"),
        dns: has("dns"),
    };
    if how.hostlast && how.nohost {
        return Err(db::cli::fail("-a and -R exclude each other"));
    }
    // The database of the system goes by the name of its program.
    let is_own = path == logins::DATABASE;
    let name = if is_own { b"wtmpdb" } else { Path::new(path).file_name().unwrap_or(path).as_bytes() };
    let done = view.database(Path::new(path), name, &how, out);
    done.map_err(|e| match e.kind() {
        io::ErrorKind::BrokenPipe => e,
        _ => db::cli::cannot_open(path, &e),
    })
}
/// The form of the times.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    None,
    Short,
    Full,
    Iso,
}
impl Form {
    fn long(self) -> &'static str {
        match self {
            Form::Iso => "%Y-%m-%dT%H:%M:%S%:z",
            _ => "%a %b %e %T %Y",
        }
    }
    fn start(self) -> &'static str {
        match self {
            Form::Short => "%a %b %e %H:%M",
            _ => self.long(),
        }
    }
    /// The form of an end, and its width.
    fn end(self) -> (&'static str, usize) {
        match self {
            Form::None => ("", 0),
            Form::Short => ("%H:%M", 5),
            Form::Full => (self.long(), 24),
            Form::Iso => (self.long(), 25),
        }
    }
    /// How far the remote field of -a is from the start of the time.
    fn remote(self) -> usize {
        match self {
            Form::None => 15,
            Form::Short => 38,
            Form::Full => 65,
            Form::Iso => 67,
        }
    }
}

/// What to show, and how.
struct View {
    form: Form,
    /// Whether --time-format named the form.
    chosen: bool,
    zone: bu_time::Zone,
    since: Option<i64>,
    until: Option<i64>,
    present: Option<i64>,
    /// The names of hosts, for -d.
    names: HashMap<IpAddr, Option<Vec<u8>>>,
    /// The JSON that was begun, which is one object for all databases.
    object: Option<logins::Object>,
}
impl View {
    fn new(p: &Parsed<'_>) -> io::Result<Self> {
        let zone = db::zone();
        let now = bu_time::Timestamp::new(db::now(), 0)
            .map_err(|_| db::cli::fail("invalid system time"))?;
        let value = |key| {
            let last = p.options.iter().rev().find(|o| o.name == key);
            last.and_then(|o| o.value)
        };
        let time = |key| {
            let read = |text: &OsStr| {
                let time = text.to_str().and_then(|text| moment::parse(text, &zone, now));
                time.map(|time| time.seconds()).ok_or_else(|| {
                    let parts = [&b"invalid time value \""[..], text.as_bytes(), b"\""];
                    db::cli::fail(parts.concat())
                })
            };
            value(key).map(read).transpose()
        };
        // The last of --time-format and -F counts.
        let mut form = Form::Short;
        for o in &p.options {
            form = match (o.name, o.value.map(OsStrExt::as_bytes)) {
                ("fulltimes", _) | ("time-format", Some(b"full")) => Form::Full,
                ("time-format", Some(b"notime")) => Form::None,
                ("time-format", Some(b"short")) => Form::Short,
                ("time-format", Some(b"iso")) => Form::Iso,
                ("time-format", Some(name)) => {
                    let parts = [&b"unknown time format: "[..], name];
                    return Err(db::cli::fail(parts.concat()));
                }
                _ => form,
            };
        }
        let (since, until, present) = (time("since")?, time("until")?, time("present")?);
        Ok(Self {
            form,
            chosen: value("time-format").is_some(),
            zone,
            since,
            until,
            present,
            names: HashMap::new(),
            object: None,
        })
    }

    /// The name of the host that a record names by its address.
    fn name(&mut self, r: &Record) -> Vec<u8> {
        let ip = r.ip().to_canonical();
        if ip.is_unspecified() {
            return r.host.clone();
        }
        let look_up = || bu_dns::name_of(ip, Duration::from_secs(5));
        let name = self.names.entry(ip).or_insert_with(look_up);
        name.clone().unwrap_or_else(|| r.host.clone())
    }
}
fn clipped(data: &[u8], wide: bool, width: usize) -> &[u8] {
    if wide {
        data
    } else {
        &data[..data.len().min(width)]
    }
}
fn terminal(out: &mut impl Write, data: &[u8]) -> io::Result<()> {
    let is_plain = |&b: &u8| matches!(b, b'\n' | b' '..=b'~');
    if data.iter().all(is_plain) {
        return out.write_all(data);
    }
    for &byte in data {
        match byte {
            128.. => write!(out, "\\{byte:03o}")?,
            0..=8 | 11..=31 | 127 => out.write_all(&[b'*', byte ^ 64])?,
            _ => out.write_all(&[byte])?,
        }
    }
    Ok(())
}
/// How many entries to show, or 0 for all. The digits of -12 are options that each add
/// one to the number.
fn limit(p: &Parsed<'_>) -> io::Result<i64> {
    let mut limit = 0_i64;
    for o in &p.options {
        match (o.name, o.value) {
            ("limit", Some(value)) => {
                limit = db::cli::number(value).map_err(|_| {
                    let parts = [&b"failed to parse number: '"[..], value.as_bytes(), b"'"];
                    db::cli::fail(parts.concat())
                })?;
            }
            (name, _) => {
                if let Ok(digit) = name.parse::<i64>() {
                    limit = limit.saturating_mul(10).saturating_add(digit);
                }
            }
        }
    }
    Ok(limit)
}

/// Whether the session of a record goes on. The ID of its process can be that of another
/// one now, so Linux compares the user who logged in there.
fn goes_on(r: &Record) -> bool {
    match std::fs::read_to_string(format!("/proc/{}/loginuid", r.pid)) {
        Ok(id) => {
            let user = bu_sys::accounts::user(&r.user);
            user.is_some_and(|user| id.trim().parse() == Ok(user.uid))
        }
        Err(_) => r.pid > 0 && !bu_sys::process_gone(r.pid),
    }
}
fn report(
    path: &OsStr,
    p: &Parsed<'_>,
    bad: bool,
    view: &mut View,
    mut out: &mut impl Write,
) -> io::Result<()> {
    let has = |key| p.options.iter().any(|o| o.name == key);
    let form = view.form;
    let wide = has("fullnames");
    let hostlast = has("hostlast");
    let limit = limit(p)?;
    let mut log = db::log(path, &mut db::Terminals::new()).map_err(|e| db::cli::cannot_open(path, &e))?;
    if has("service") || has("json") {
        return Err(db::cli::fail("-S and -j are for the database of wtmpdb only"));
    }
    let layout = db::Layout::of_log(&mut log.file)?;
    // A crash can cut the last entry short. The whole ones before it still count.
    let len = log.file.metadata()?.len();
    let mut remaining = len - len % layout.size() as u64;
    let mut block = [0; db::Layout::BLOCK];
    let mut ends = HashMap::<Vec<u8>, i64>::new();
    let mut boundary = None;
    let mut boot = None;
    // When the system next went down, and when its run level next changed. A boot that
    // ended without a shutdown has the end of the one after it.
    let mut down = None;
    let mut level = None;
    let mut shown = 0;
    let mut buf = Vec::new();
    'history: while remaining > 0 {
        let len = remaining.min(block.len() as u64) as usize;
        remaining -= len as u64;
        log.file.seek(SeekFrom::Start(remaining))?;
        log.file.read_exact(&mut block[..len])?;
        for bytes in block[..len].rchunks_exact(layout.size()) {
            let r = Record::decode(bytes, layout);
            let start = r.seconds;
            if view.until.is_some_and(|until| start > until) {
                continue;
            }
            let mut name = Cow::from(&r.user);
            let mut tty = Cow::from(&r.line);
            let mut state = "";
            let end = if bad {
                Some(start)
            } else if r.kind == db::BOOT || r.line == b"~" && r.user == b"reboot" {
                state = "still running";
                boundary = Some((start, "crash"));
                boot = Some(start);
                ends.clear();
                name = b"reboot"[..].into();
                tty = b"system boot"[..].into();
                down
            } else if r.user == b"shutdown" && (r.kind == db::RUN_LEVEL || r.line == b"~") {
                boundary = Some((start, "down"));
                (down, level) = (Some(start), Some(start));
                ends.clear();
                if !has("system") {
                    continue;
                }
                tty = b"system down"[..].into();
                boot
            } else if matches!(r.kind, db::OLD_TIME | db::NEW_TIME) {
                if !has("system") {
                    continue;
                }
                name = b"date"[..].into();
                tty = match r.kind {
                    db::NEW_TIME => b"new time"[..].into(),
                    _ => b"old time"[..].into(),
                };
                None
            } else if r.kind == db::RUN_LEVEL {
                let until = level.replace(start);
                if matches!(r.pid as u8, b'0' | b'6') {
                    boundary = Some((start, "down"));
                    down = Some(start);
                    ends.clear();
                }
                if !has("system") {
                    continue;
                }
                state = "still running";
                name = b"runlevel"[..].into();
                tty = [&b"(to lvl "[..], &[r.pid as u8, b')']].concat().into();
                until
            } else if r.kind == db::DEAD || r.kind == db::USER && r.user.is_empty() {
                ends.insert(log.key(&r), start);
                continue;
            } else if r.active() {
                let next = ends.insert(log.key(&r), start);
                if next.is_none() {
                    if let Some((time, reason)) = boundary {
                        state = reason;
                        Some(time)
                    } else {
                        state = if goes_on(&r) {
                            "still logged in"
                        } else {
                            match form {
                                Form::None => "no logout",
                                Form::Short => " gone - no logout",
                                _ => "gone - no logout",
                            }
                        };
                        None
                    }
                } else {
                    next
                }
            } else {
                continue;
            };
            let there = |at| start <= at && end.is_none_or(|end| at <= end);
            if view.since.is_some_and(|since| start < since)
                || view.present.is_some_and(|at| !there(at))
            {
                continue;
            }
            if !p.operands.is_empty()
                && !p.operands.iter().any(|s| {
                    s.as_bytes() == &*name
                        || s.as_bytes() == &*tty
                        || tty.strip_prefix(b"tty") == Some(s.as_bytes())
                })
            {
                continue;
            }
            buf.clear();
            column(&mut buf, clipped(&name, wide, 8), 8);
            buf.push(b' ');
            column(&mut buf, &tty, 12);
            buf.push(b' ');
            let remote = if has("nohostname") {
                Cow::default()
            } else if has("ip") {
                r.ip().to_string().into_bytes().into()
            } else if has("dns") {
                view.name(&r).into()
            } else {
                Cow::from(&r.host)
            };
            if !hostlast && !has("nohostname") {
                column(&mut buf, clipped(&remote, wide, 16), 16);
                buf.push(b' ');
            }
            let offset = buf.len();
            if form != Form::None {
                write!(buf, "{}", db::date(&view.zone, start, form.start()))?;
            }
            if let Some(t) = end {
                let (pattern, width) = form.end();
                if form == Form::None {
                    write!(buf, " ")?;
                } else if matches!(state, "down" | "crash") {
                    write!(buf, " - {state:<width$}")?;
                } else {
                    write!(buf, " - {:<width$}", db::date(&view.zone, t, pattern))?;
                }
                let minutes = t.saturating_sub(start).max(0) / 60;
                let days = if minutes >= 1440 {
                    format!("{}+", minutes / 1440)
                } else {
                    String::new()
                };
                write!(
                    buf,
                    "{}({days}{:02}:{:02})",
                    if days.is_empty() { "  " } else { " " },
                    minutes / 60 % 24,
                    minutes % 60,
                )?;
            } else if form == Form::None && !state.is_empty() {
                write!(buf, "  {}", state.strip_prefix("still ").unwrap_or(state))?;
            } else if !state.is_empty() {
                write!(buf, "   {state}")?;
            }
            if hostlast && !remote.is_empty() {
                buf.resize(buf.len().max(offset + form.remote()), b' ');
                buf.extend(&*remote);
            }
            buf.push(b'\n');
            terminal(&mut out, &buf)?;
            shown += 1;
            if limit != 0 && shown == limit {
                break 'history;
            }
        }
    }
    if form == Form::None {
        return Ok(());
    }
    let first = if len < layout.size() as u64 {
        use std::os::unix::fs::MetadataExt;
        log.file.metadata()?.ctime()
    } else {
        log.file.rewind()?;
        log.file.read_exact(&mut block[..layout.size()])?;
        Record::decode(&block[..layout.size()], layout).seconds
    };
    writeln!(out)?;
    terminal(
        &mut out,
        Path::new(path).file_name().unwrap_or(path).as_bytes(),
    )?;
    writeln!(out, " begins {}", db::date(&view.zone, first, form.long()))
}
