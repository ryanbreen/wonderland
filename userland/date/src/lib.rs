#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_quote::Style;
use bu_time::{Times, Timestamp, Zone};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

const DIAG: Diagnostics<'static> = Diagnostics("date");
const HELP: &str = "Usage: date [OPTION]... [+FORMAT]
       date [-u] MMDDhhmm[[CC]YY][.ss]
Show the clock or another instant. Only root may change the clock.
  -d, --date=WHEN       Parse a calendar date, relative time or @SECONDS
  -r, --reference=FILE  Show the modification time
  -f, --file=FILE       Parse one date per line, using - for stdin
  -s, --set=WHEN        Change the clock, then show the requested time
  -u, --utc, --universal  Use UTC
  -I, --iso-8601[=UNIT]   ISO date through date, hours, minutes, seconds or ns
  -R, --rfc-email       Format an email timestamp
      --rfc-3339=UNIT   RFC timestamp through date, seconds or ns
      --resolution      Show the clock tick length
      --debug           Report how each input resolves
      --help            Display this guide
      --version         Display the release
FORMAT accepts %F for date, %T for time, %N for nanoseconds, %:z for
zone offset, %s for epoch seconds and other strftime conversions.
";
const OPTIONS: &[Spec] = &[
    Spec::new("date", Some('d'), Arg::Required),
    Spec::new("file", Some('f'), Arg::Required),
    Spec::new("iso-8601", Some('I'), Arg::Optional),
    Spec::new("reference", Some('r'), Arg::Required),
    Spec::new("rfc-2822", None, Arg::Flag),
    Spec::new("rfc-822", None, Arg::Flag),
    Spec::new("uct", None, Arg::Flag),
    Spec::new("rfc-email", Some('R'), Arg::Flag),
    Spec::new("rfc-3339", None, Arg::Required),
    Spec::new("resolution", None, Arg::Flag),
    Spec::new("set", Some('s'), Arg::Required),
    Spec::new("utc", Some('u'), Arg::Flag),
    Spec::new("universal", None, Arg::Flag),
    Spec::new("debug", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

/// The format that an option stands for. The error is the whole message.
fn preset(name: &str, unit: Option<&OsStr>) -> Result<&'static str, String> {
    let iso = name == "iso-8601";
    let choices: bu_choice::Choices = match name {
        "iso-8601" => &[&["hours"], &["minutes"], &["date"], &["seconds"], &["ns"]],
        "rfc-3339" => &[&["date"], &["seconds"], &["ns"]],
        _ => return Ok("%a, %d %b %Y %T %z"),
    };
    let unit = unit.unwrap_or(OsStr::new("date"));
    Ok(
        match bu_choice::choose(&format!("--{name}"), unit, choices)? {
            "date" => "%F",
            "hours" => "%FT%H%:z",
            "minutes" => "%FT%R%:z",
            "seconds" if iso => "%FT%T%:z",
            "seconds" => "%F %T%:z",
            _ if iso => "%FT%T,%N%:z",
            _ => "%F %T.%N%:z",
        },
    )
}

fn invalid(input: &[u8]) -> ExitCode {
    let text = std::str::from_utf8(input).unwrap_or("").trim_start();
    let seconds = text
        .strip_prefix('@')
        .and_then(|s| s.split(['.', ',']).next());
    if let Some(seconds) = seconds.and_then(|s| s.trim_start().parse::<i64>().ok()) {
        if Timestamp::new(seconds, 0).is_err() {
            // The original has already ended the line of the date by then.
            bu_sys::println!();
            let seconds = bu_quote::locale(seconds.to_string());
            return DIAG.error(format!("time {seconds} is out of range"), 1);
        }
    }
    DIAG.error(
        format!(
            "invalid date {}",
            String::from_utf8(Style::Locale.quote_bytes(input))
                .expect("locale quoting escapes invalid bytes")
        ),
        1,
    )
}
fn file_error(name: &OsStr, error: io::Error) -> ExitCode {
    DIAG.error(
        format!(
            "{}: {}",
            bu_diag::input_name(name),
            bu_diag::file_error(&error)
        ),
        1,
    )
}

struct DisplayDate<'a> {
    zone: Zone,
    now: Timestamp,
    debug: bool,
    utc: bool,
    format: &'a [u8],
    times: &'a Times,
}

impl DisplayDate<'_> {
    fn parse(&self, input: &[u8], numeric: bool) -> Result<Timestamp, ()> {
        let input = std::str::from_utf8(input).map_err(|_| ())?;
        let mut calendar = None;
        let result = if numeric {
            self.zone.parse_numeric(input, self.now, false)
        } else if self.debug {
            self.zone
                .parse_with_calendar(input, self.now, |fields| calendar = Some(fields))
        } else {
            self.zone.parse(input, self.now)
        };
        if self.debug {
            let seconds = input.strip_prefix('@').and_then(|s| s.parse::<i64>().ok());
            if let Some(fields) = calendar {
                self.trace(fields, result.ok());
            } else if let (Some(n), Ok(time)) = (seconds, result) {
                bu_sys::eprintln!("date: parsed number of seconds part: number of seconds: {n}");
                bu_sys::eprintln!("date: input timezone: '@timespec' - always UTC");
                self.trace_result(time);
            } else {
                bu_sys::eprintln!("date: parsing {}", bu_quote::locale(input));
                if let Ok(time) = result {
                    if let Ok(resolved) = self.zone.format(time, "%F %T.%N %:z (%Z)") {
                        bu_sys::eprintln!(
                            "date: {resolved} = {} epoch seconds and {} ns",
                            time.seconds(),
                            time.nanoseconds()
                        );
                    }
                }
            }
        }
        result.map_err(|_| ())
    }

    fn trace(&self, fields: bu_time::CalendarInput, time: Option<Timestamp>) {
        let (y, m, d) = fields.date;
        let date = format!("(Y-M-D) {y:04}-{m:02}-{d:02}");
        let seconds = fields.clock.unwrap_or(0);
        let clock = format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        );
        let zone = if self.utc {
            "TZ=\"UTC0\" environment value or -u".to_owned()
        } else {
            self.zone_source()
        };
        bu_sys::eprintln!("date: parsed date part: {date}");
        if fields.clock.is_some() {
            bu_sys::eprintln!("date: parsed time part: {clock}");
        }
        bu_sys::eprintln!("date: input timezone: {zone}");
        if fields.clock.is_some() {
            bu_sys::eprintln!("date: using specified time as starting value: '{clock}'");
        } else {
            bu_sys::eprintln!("date: warning: using midnight as starting time: {clock}");
        }
        if let Some(t) = time {
            let start = format!("{date} {clock}");
            bu_sys::eprintln!("date: starting date/time: '{start}'");
            // Relative words and a zone in the text move the date from there.
            let found = self
                .zone
                .format(t, "(Y-M-D) %Y-%m-%d %H:%M:%S")
                .unwrap_or_default();
            if found != start {
                bu_sys::eprintln!("date: after date adjustment,");
                bu_sys::eprintln!("date:     new date/time = '{found}'");
            }
            bu_sys::eprintln!("date: '{found}' = {} epoch-seconds", t.seconds());
            self.trace_result(t);
        } else if let Some((year, month, day)) = fields.normalized() {
            bu_sys::eprintln!("date: error: invalid date/time value:");
            bu_sys::eprintln!("date:     user provided time: '{date} {clock}'");
            bu_sys::eprintln!(
                "date:        normalized time: '(Y-M-D) {year:04}-{month:02}-{day:02} {clock}'"
            );
            let marks = format!(
                "{} {} {}",
                if y == year { "    " } else { "----" },
                if m == month { "  " } else { "--" },
                if d == day { "  " } else { "--" }
            );
            bu_sys::eprintln!("date: {:33}{}", "", marks.trim_end());
            bu_sys::eprintln!("date:      possible reasons:");
            if (1..=12).contains(&m) && d != day {
                bu_sys::eprintln!("date:        invalid day/month combination;");
            }
            bu_sys::eprintln!("date:        numeric values overflow;");
            bu_sys::eprintln!("date:        missing timezone");
        }
    }
    /// Where the time zone comes from, in the reference's words.
    fn zone_source(&self) -> String {
        if self.utc {
            return "Universal Time".to_owned();
        }
        std::env::var("TZ")
            .map(|tz| format!("TZ=\"{tz}\" environment value"))
            .unwrap_or_else(|_| "system default".into())
    }

    /// The end of every trace that resolves to a time.
    fn trace_result(&self, t: Timestamp) {
        bu_sys::eprintln!("date: timezone: {}", self.zone_source());
        bu_sys::eprintln!(
            "date: final: {}.{:09} (epoch-seconds)",
            t.seconds(),
            t.nanoseconds()
        );
        if let Ok(value) = Zone::utc().format(t, "%F %T") {
            bu_sys::eprintln!("date: final: (Y-M-D) {value} (UTC)");
        }
        if let Ok(value) = self.zone.format(t, "%F %T (UTC%:z)") {
            bu_sys::eprintln!("date: final: (Y-M-D) {}", value.replace(":00)", ")"));
        }
        self.trace_format();
    }

    fn trace_format(&self) {
        bu_sys::eprintln!(
            "date: output format: {}",
            bu_quote::locale(OsStr::from_bytes(self.format))
        );
    }

    fn show(&self, time: Timestamp, out: &mut impl Write) -> io::Result<()> {
        let text = self.zone.format_in(time, self.format, self.times);
        out.write_all(&text.map_err(|_| io::Error::other("time format out of range"))?)?;
        writeln!(out)
    }
    fn batch(&self, name: &OsStr) -> ExitCode {
        let reader: Box<dyn BufRead> = if name == "-" {
            Box::new(io::stdin().lock())
        } else {
            match File::open(name) {
                Ok(file) => Box::new(BufReader::new(file)),
                Err(e) => return file_error(name, e),
            }
        };
        let mut status = 0;
        let result = bu_diag::stdout(|out| {
            for line in reader.split(b'\n') {
                let line = line.map_err(|e| {
                    let problem = bu_diag::file_error(&e);
                    io::Error::other(format!(
                        "{}: read error: {problem}",
                        bu_diag::input_name(name)
                    ))
                })?;
                match self.parse(&line, false) {
                    Ok(time) => self.show(time, out)?,
                    Err(()) => {
                        // What was written so far comes before the message.
                        out.flush()?;
                        invalid(&line);
                        status = 1
                    }
                }
            }
            Ok(())
        });
        DIAG.finish(result, status)
    }
}

fn set_clock(time: Timestamp) -> u8 {
    let stamp = bu_sys::Timespec {
        tv_sec: time.seconds(),
        tv_nsec: i64::from(time.nanoseconds()),
    };
    let reason = if bu_sys::user_ids().1 != 0 {
        "Operation not permitted".to_owned()
    } else if let Err(e) = bu_sys::set_clock_time(0, &stamp) {
        bu_diag::file_error(&e)
    } else {
        return 0;
    };
    DIAG.error(format!("cannot set date: {reason}"), 1);
    1
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    if let Err(e) = bu_sys::default_sigpipe() {
        return DIAG.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return DIAG.usage(e, 1),
    };
    let (mut utc, mut debug, mut english) = (false, false, false);
    let (mut source, mut format) = (None, None);
    for opt in parsed.options {
        let value = opt.value;
        match opt.name {
            "utc" | "uct" | "universal" => utc = true,
            "debug" => debug = true,
            "iso-8601" | "rfc-2822" | "rfc-822" | "rfc-email" | "rfc-3339" => {
                if format.is_some() {
                    return DIAG.error("multiple output formats specified", 1);
                }
                // Emails have English names in every locale.
                english = opt.name.starts_with("rfc-") && opt.name != "rfc-3339";
                format = match preset(opt.name, value) {
                    Ok(preset) => Some(preset.as_bytes()),
                    Err(e) => return DIAG.usage(e, 1),
                };
            }
            "help" => return DIAG.help(HELP, 0),
            "version" => return DIAG.version(env!("CARGO_PKG_VERSION"), 0),
            name => {
                if let Some((prior, _)) = source {
                    if prior != name {
                        let error = if prior == "set" || name == "set" {
                            "the options to print and set the time may not be used together"
                        } else {
                            "the options to specify dates for printing are mutually exclusive"
                        };
                        return DIAG.usage(error, 1);
                    }
                }
                source = Some((name, value.unwrap_or_default()));
            }
        }
    }
    if let Some(extra) = parsed.operands.get(1) {
        return DIAG.usage(
            format!(
                "extra operand {}",
                String::from_utf8(Style::Locale.quote_bytes(extra.as_encoded_bytes()))
                    .expect("locale quoting escapes invalid bytes")
            ),
            1,
        );
    }
    if let Some(arg) = parsed.operands.first() {
        let value = *arg;
        if let Some(fmt) = value.as_encoded_bytes().strip_prefix(b"+") {
            if format.replace(fmt).is_some() {
                return DIAG.error("multiple output formats specified", 1);
            }
        } else if source.is_some() {
            return DIAG.usage(
                format!(
                    "the argument {} lacks a leading '+';\nwhen using an option to specify date(s), any non-option\nargument must be a format string beginning with '+'",
                    String::from_utf8(Style::Locale.quote_bytes(value.as_encoded_bytes()))
                        .expect("locale quoting escapes invalid bytes")
                ),
                1,
            );
        } else {
            source = Some(("numeric", value));
        }
    }
    let zone = if utc {
        Zone::utc()
    } else {
        match Zone::load(std::env::var("TZ").ok().as_deref()) {
            Ok(z) => z,
            Err(_) => Zone::utc(),
        }
    };
    let Ok(elapsed) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return DIAG.error("clock out of range", 1);
    };
    let Ok(now) = Timestamp::new(elapsed.as_secs() as i64, elapsed.subsec_nanos()) else {
        return DIAG.error("clock out of range", 1);
    };
    let (mode, arg) = source.unwrap_or(("now", OsStr::new("")));
    let times = if english {
        bu_nls::times::C.clone()
    } else {
        Times::current()
    };
    let default = if mode == "resolution" {
        b"%s.%N"
    } else {
        &times.full[..]
    };
    let display = DisplayDate {
        zone,
        now,
        debug,
        utc,
        format: format.unwrap_or(default),
        times: &times,
    };
    let time = match mode {
        "file" => return display.batch(arg),
        "resolution" => match bu_sys::datetime::resolution() {
            Ok(ts) => Timestamp::new(ts.tv_sec, ts.tv_nsec as u32),
            Err(e) => return DIAG.error(e, 1),
        },
        "reference" => match fs::metadata(arg) {
            Ok(st) => Timestamp::new(st.mtime(), st.mtime_nsec() as u32),
            Err(e) => return file_error(arg, e),
        },
        "now" => Ok(now),
        _ => match display.parse(arg.as_encoded_bytes(), mode == "numeric") {
            Ok(t) => Ok(t),
            Err(()) => return invalid(arg.as_encoded_bytes()),
        },
    };
    let Ok(time) = time else {
        return DIAG.error("time out of range", 1);
    };
    if debug && matches!(mode, "now" | "reference" | "resolution") {
        display.trace_format();
    }
    let status = if matches!(mode, "set" | "numeric") {
        set_clock(time)
    } else {
        0
    };
    DIAG.finish(bu_diag::stdout(|out| display.show(time, out)), status)
}
