#![forbid(unsafe_code)]
mod dates;

use bu_opt::{Arg, Parsed, Spec};
use dates::Dates;
use std::{
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};

const HELP: &str = "Usage: ts [OPTION]... [FORMAT]
Prefix each input line with a timestamp, or say how old its dates are.
  -r                        Turn the dates in the input into ages, or into FORMAT.
  -s, --since               Measure time from startup.
  -i, --increment           Measure time since the preceding line.
  -m, --monotonic           Use the monotonic clock.
  --help                    Show this summary.
  --version                 Print the release.
";

const OPTIONS: &[Spec] = &[
    Spec::short_only("relative", 'r'),
    Spec::short_only("relative", 'R'),
    Spec::short_only("since", 'S'),
    Spec::short_only("increment", 'I'),
    Spec::short_only("monotonic", 'M'),
    Spec::new("since", Some('s'), Arg::Flag),
    Spec::new("increment", Some('i'), Arg::Flag),
    Spec::new("monotonic", Some('m'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = bu_diag::Diagnostics("ts");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 255),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    match run(parsed) {
        Ok(status) => ExitCode::from(status),
        // The reference names the stream without the program (case closed-stdout).
        Err(e) if e.get_ref().is_some_and(|x| x.is::<Flush>()) => {
            let _ = writeln!(io::stderr(), "{}", bu_diag::file_error(&e));
            ExitCode::FAILURE
        }
        Err(e) => diag.error(e, 1),
    }
}

/// A failed write or flush of standard output.
#[derive(Debug)]
struct Flush(io::Error);
impl std::fmt::Display for Flush {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Unable to flush stdout: {}",
            bu_diag::file_error(&self.0)
        )
    }
}
impl std::error::Error for Flush {}

/// Standard output that reports EBADF, which std's handle hides. Its write
/// and flush errors are tagged so they are not reported as input errors.
struct Output(io::BufWriter<bu_sys::Stdout>);
impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .write(bytes)
            .map_err(|e| io::Error::new(e.kind(), Flush(e)))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0
            .flush()
            .map_err(|e| io::Error::new(e.kind(), Flush(e)))
    }
}

use bu_time::{Times, Timestamp, Zone};
use std::{
    io::BufRead,
    os::unix::ffi::OsStrExt,
    time::{Instant, SystemTime},
};

fn stamp(
    out: &mut impl Write,
    zone: &Zone,
    times: &Times,
    t: Timestamp,
    format: &[u8],
) -> io::Result<()> {
    // A point before these three asks for microseconds.
    let mut plain = Vec::new();
    let mut rest = format;
    while let Some(at) = rest.iter().position(|&b| b == b'%') {
        plain.extend(&rest[..at]);
        let after = &rest[at + 1..];
        rest = match after {
            [b'.', code @ (b'S' | b'T' | b's'), after @ ..] => {
                plain.extend([b'%', *code]);
                plain.extend(format!(".{:06}", t.nanoseconds() / 1000).as_bytes());
                after
            }
            _ => {
                let (conversion, after) = rest[at..].split_at(2.min(rest.len() - at));
                plain.extend(conversion);
                after
            }
        };
    }
    plain.extend(rest);
    let text = zone.strftime(t, &plain, times);
    out.write_all(&text.map_err(|_| io::Error::other("invalid time format"))?)
}

fn run(p: Parsed) -> io::Result<u8> {
    let start = Instant::now();
    let epoch = SystemTime::now();
    let monotonic = p.options.iter().any(|o| o.name == "monotonic");
    let out = Output(io::BufWriter::new(bu_sys::Stdout));
    timestamp_lines(p, bu_sys::stdin()?, out, epoch, || {
        if monotonic {
            epoch + start.elapsed()
        } else {
            SystemTime::now()
        }
    })
}

fn timestamp(t: SystemTime) -> io::Result<Timestamp> {
    let t = t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    Timestamp::new(t.as_secs() as i64, t.subsec_nanos())
        .map_err(|_| io::Error::other("time out of range"))
}

/// Write each line with its dates in `format`, or as the time that has passed since.
fn date_lines(
    format: Option<&[u8]>,
    zone: &Zone,
    mut input: impl BufRead,
    mut out: impl Write,
    mut clock: impl FnMut() -> SystemTime,
) -> io::Result<u8> {
    let times = Times::current();
    let (mut line, mut done) = (Vec::new(), Vec::new());
    while input.read_until(b'\n', &mut line)? > 0 {
        let dates = Dates::new(zone, timestamp(clock())?)
            .ok_or_else(|| io::Error::other("time out of range"))?;
        dates.replace(&line, &mut done, |t, done| match format {
            Some(format) => stamp(done, zone, &times, t, format),
            None => done.write_all(dates.ago(t).as_bytes()),
        })?;
        out.write_all(&done)?;
        out.flush()?;
        line.clear();
        done.clear();
    }
    Ok(0)
}

fn timestamp_lines(
    p: Parsed,
    mut input: impl BufRead,
    mut out: impl Write,
    epoch: SystemTime,
    mut clock: impl FnMut() -> SystemTime,
) -> io::Result<u8> {
    let has = |name| p.options.iter().any(|o| o.name == name);
    let incremental = has("increment");
    let relative = incremental || has("since");
    if let Some(extra) = p.operands.get(1) {
        let extra = bu_diag::option_value(extra);
        return Err(io::Error::other(format!("extra operand '{extra}'")));
    }
    // Elapsed time is told in GMT, which -r has with -i and -s too, as in the original.
    let tz = std::env::var_os("TZ").filter(|_| !relative);
    let tz = tz.as_deref().and_then(|s| s.to_str());
    let zone = Zone::load(if relative { Some("GMT0") } else { tz })
        .map_err(|_| io::Error::other("invalid time zone"))?;
    if has("relative") {
        let format = p.operands.first().map(|v| v.as_bytes());
        return date_lines(format, &zone, input, out, clock);
    }
    let fmt = p
        .operands
        .first()
        .map(|v| v.as_bytes())
        .unwrap_or(if relative {
            b"%H:%M:%S"
        } else {
            b"%b %d %H:%M:%S"
        });

    let times = Times::current();
    let mut prior = epoch;
    let mut buf = Vec::new();
    while input.read_until(b'\n', &mut buf)? > 0 {
        let now = clock();
        let origin = if relative {
            prior
        } else {
            SystemTime::UNIX_EPOCH
        };
        // The clock counted from another start, as if that were 1970.
        let delta = now.duration_since(origin).unwrap_or_default();
        if incremental {
            prior = now
        }
        let t = timestamp(SystemTime::UNIX_EPOCH + delta)?;
        stamp(&mut out, &zone, &times, t, fmt)?;
        out.write_all(b" ")?;
        out.write_all(&buf)?;
        out.flush()?;
        buf.clear();
    }
    Ok(0)
}

#[test]
fn increment_uses_the_previous_line_as_origin() {
    let epoch = SystemTime::UNIX_EPOCH;
    for (flag, second) in [("-i", "03"), ("-s", "05")] {
        let args = [OsString::from(flag), OsString::from("%S")];
        let parsed = bu_opt::getopt_native(OPTIONS, &args).unwrap();
        let mut times = [2, 5].into_iter();
        let mut out = Vec::new();
        timestamp_lines(parsed, &b"a\nb\n"[..], &mut out, epoch, || {
            epoch + std::time::Duration::from_secs(times.next().unwrap())
        })
        .unwrap();
        assert_eq!(out, format!("02 a\n{second} b\n").as_bytes());
    }
}

#[test]
fn dates_are_found_and_read_as_the_original_does() {
    use dates::span;
    let zone = Zone::utc();
    // 2026-03-10 12:00 UTC
    let now = Timestamp::new(1_773_144_000, 0).unwrap();
    let dates = Dates::new(&zone, now).unwrap();
    let times = Times::current();
    // str2time of Date::Parse gave these times, with its clock at that moment.
    for (text, expected) in [
        ("Mar 31 10:00:00", "<1774951200>"),
        ("Apr 1 10:00:00", "<1743501600>"),
        ("26 Dec 10:00:00", "<1766743200>"),
        ("26 Dec 70 10:00:00", "<3186813600>"),
        ("26 Dec 99 10:00:00", "<946202400>"),
        ("26 Dec 05 10:00:00", "<1135591200>"),
        ("Sat Dec 26 10:00", "<1766743200>"),
        ("Fri, 26 Dec 2025 10:00:00 PST", "<1766772000>"),
        ("Mon, 26 Dec 2025 10:00:00 -0330", "<1766755800>"),
        ("2026-01-02T10:00:00-0530", "<1767367800>"),
        ("2026:01:02T10:00:00.1Z", "<1767348000>"),
        ("26/Dec/2025:10:00:00 -0500", "<1766761200>"),
        // The original writes 1970 for a date that is none.
        ("Feb 29 10:00:00", "Feb 29 10:00:00"),
        ("Dec 26 23:59:60", "Dec 26 23:59:60"),
        // It leaves the minutes of the offset in the text.
        ("2026-01-02T10:00:00+05:30", "<1767328200>"),
        // It takes any word of three letters for a zone.
        ("26 Dec 2025 10:00:00 the", "<1766743200> the"),
        ("26 Dec 10:00:00", "<1766743200>"),
        ("26 Dec", "26 Dec"),
        ("26 Dec ", "26 Dec "),
    ] {
        let mut out = Vec::new();
        let put = |t, out: &mut Vec<u8>| stamp(out, &zone, &times, t, b"<%s>");
        dates.replace(text.as_bytes(), &mut out, put).unwrap();
        assert_eq!(out, expected.as_bytes(), "{text}");
    }
    // concise(ago(N, 2)) of Time::Duration gave these.
    for (seconds, expected) in [
        (3599, "59m59s"),
        (3601, "1h1s"),
        (5399, "1h30m"),
        (7169, "1h59m"),
        (7170, "2h"),
        (86399, "1d"),
        (88199, "1d30m"),
        (170_999, "1d23h"),
        (171_000, "2d"),
        (31_535_999, "1y"),
        (31_579_199, "1y12h"),
        (345_600_000, "10y350d"),
    ] {
        assert_eq!(span(seconds), expected, "{seconds}");
    }
}
