//! The time of a network server, by RFC 868 or by SNTP.
#![forbid(unsafe_code)]
mod fetch;
mod leap;
mod sntp;

use bu_opt::{Arg, Spec};
use bu_time::{Timestamp, Zone};
use fetch::{wall, NS};
pub use sntp::Sample;
use std::{
    ffi::{OsStr, OsString},
    io::Write,
    process::ExitCode,
    time::Instant,
};

const HELP: &str = "\
Usage: rdate [-46acnpsuv] [-b SEC] [-o PORT] [-t MSEC] HOST
Set the system clock to the time of a server, and print it.

  -4       use IPv4 only
  -6       use IPv6 only
  -a       move the clock there gradually, with adjtime
  -b SEC   do that when the clocks are at most SEC seconds apart, and
           set the clock at once when they are further apart
  -c       add the leap seconds that Unix time leaves out
  -n       ask with SNTP, not with the time protocol of RFC 868
  -o PORT  the port to ask, 37 unless -n makes it 123
  -p       print the time, and leave the clock alone
  -s       set the clock, and print nothing
  -t MSEC  leave the clock alone when the answer took longer than MSEC
  -u       ask over UDP, not TCP, as -n always does
  -v       also print how far the clock has to move, as -a always does
      --help     show this help
      --version  show the version
";

const fn flag(name: &'static str, short: char) -> Spec {
    Spec::short_only(name, short)
}
const OPTIONS: &[Spec] = &[
    flag("4", '4'),
    flag("6", '6'),
    flag("a", 'a'),
    Spec::short_value("b", 'b'),
    flag("c", 'c'),
    flag("n", 'n'),
    Spec::short_value("o", 'o'),
    flag("p", 'p'),
    flag("s", 's'),
    Spec::short_value("t", 't'),
    flag("u", 'u'),
    flag("v", 'v'),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

#[derive(Default)]
struct Settings {
    six: Option<bool>,
    slew: bool,
    /// The most seconds that -b moves the clock gradually over. 0 is no -b.
    near: i64,
    leap: bool,
    sntp: bool,
    port: Option<u16>,
    print_only: bool,
    silent: bool,
    /// The milliseconds of -t. 0 is no limit.
    limit: u64,
    datagram: bool,
    verbose: bool,
}

/// What to say, and the status to end with.
struct Failure(String, u8);
impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self(text, 1)
    }
}

fn number<T: std::str::FromStr>(value: Option<&OsStr>, what: &str) -> Result<T, Failure> {
    let value = value.unwrap_or_default();
    let parsed = value.to_str().and_then(|v| v.parse().ok());
    parsed.ok_or_else(|| Failure::from(format!("invalid {what}: {}", value.to_string_lossy())))
}

/// The time in the zone of TZ.
fn date(time: i128) -> Result<String, String> {
    let zone = std::env::var_os("TZ");
    let name = zone.as_ref().map(|v| v.to_str().ok_or("invalid time zone"));
    let zone = Zone::load(name.transpose()?).map_err(|_| "invalid time zone")?;
    i64::try_from(time.div_euclid(NS))
        .ok()
        .and_then(|s| Timestamp::new(s, 0).ok())
        .and_then(|t| zone.format(t, "%a %b %e %T %Z %Y").ok())
        .ok_or_else(|| "the time is out of range".into())
}

/// Move the clock to `target`, which is `change` nanoseconds away.
fn apply(target: i128, change: i128, slew: bool) -> Result<(), String> {
    let range = |_| "the time is out of range".to_string();
    if slew {
        let change = i64::try_from(change).map_err(range)?;
        return bu_sys::klog::slew(change)
            .map_err(|e| format!("Could not adjust time of day: {}", bu_inet::reason(&e)));
    }
    let time = bu_sys::Timespec {
        tv_sec: i64::try_from(target.div_euclid(NS)).map_err(range)?,
        tv_nsec: target.rem_euclid(NS) as _,
    };
    bu_sys::set_clock_time(0, &time)
        .map_err(|e| format!("Could not set time of day: {}", bu_inet::reason(&e)))
}

fn estimate(addresses: &[std::net::SocketAddr], program: &str) -> Result<Sample, String> {
    sntp::offset(addresses, &mut |text| bu_sys::eprintln!("{program}: {text}"))
        .ok_or_else(|| "Unable to get a reasonable time estimate".into())
}

/// Ask an NTP server how far its clock is ahead of ours, for another program.
pub fn ask(host: &OsStr, program: &str) -> Result<Sample, String> {
    estimate(&fetch::addresses(host, 123, None)?, program)
}

fn work(host: &OsStr, s: &Settings) -> Result<(), Failure> {
    let port = s.port.unwrap_or(if s.sntp { 123 } else { 37 });
    let addresses = fetch::addresses(host, port, s.six)?;
    let start = Instant::now();
    // RFC 868 has whole seconds, so the change that it asks for has them too.
    let (mut target, mut change) = if s.sntp {
        let change = estimate(&addresses, "rdate")?.offset;
        (wall() + change, change)
    } else {
        let seconds = i128::from(fetch::seconds(&addresses, s.datagram)?);
        (seconds * NS, (seconds - wall().div_euclid(NS)) * NS)
    };
    let elapsed = start.elapsed().as_millis();
    if s.limit != 0 && elapsed > u128::from(s.limit) {
        let text = format!("Network delay exceeded ({elapsed} msec)");
        return Err(Failure(text, 2));
    }
    if s.leap {
        match i64::try_from(target.div_euclid(NS))
            .ok()
            .and_then(leap::seconds)
        {
            Some(leaps) => {
                target += i128::from(leaps) * NS;
                change += i128::from(leaps) * NS;
            }
            None => bu_sys::eprintln!(
                "Warning: error reading tzfile. You will NOT be\n\
                 able to get legal time or posix compliance!"
            ),
        }
    }
    let slew = if s.near == 0 || s.print_only {
        s.slew
    } else {
        // Whole seconds downward, so half a second back is one second.
        change.div_euclid(NS).abs() <= i128::from(s.near)
    };
    let shown = if s.silent { None } else { Some(date(target)?) };
    if !s.print_only {
        apply(target, change, slew)?;
    }
    let Some(shown) = shown else { return Ok(()) };
    let mut text = shown + "\n";
    if s.verbose || slew {
        let sign = if change < 0 { "-" } else { "" };
        let micros = (change.abs() + 500) / 1000;
        let way = match (s.near, slew) {
            (0, _) => "",
            (_, true) => " (adjtime)",
            (_, false) => " (instant change)",
        };
        text += &format!("rdate: adjust local clock by {sign}");
        text += &if s.sntp {
            format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000)
        } else {
            (change.abs() / NS).to_string()
        };
        text += &format!(" seconds{way}\n");
    }
    bu_diag::stdout(|out| out.write_all(text.as_bytes()))
        .map_err(|e| Failure::from(format!("write error: {}", bu_inet::reason(&e))))
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let diag = bu_diag::Diagnostics("rdate");
    let usage = || {
        bu_sys::eprint!("{HELP}");
        ExitCode::FAILURE
    };
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(e) => {
            bu_sys::eprintln!("rdate: {}", e.to_string_lossy());
            return usage();
        }
    };
    let mut s = Settings::default();
    let mut read = || -> Result<Option<ExitCode>, Failure> {
        for option in &parsed.options {
            match option.name {
                "4" => s.six = Some(false),
                "6" => s.six = Some(true),
                "a" => s.slew = true,
                "b" => s.near = number(option.value, "number of seconds")?,
                "c" => s.leap = true,
                "n" => s.sntp = true,
                "o" => {
                    let port: std::num::NonZeroU16 = number(option.value, "port")?;
                    s.port = Some(port.get());
                }
                "p" => s.print_only = true,
                "s" => s.silent = true,
                "t" => s.limit = number(option.value, "number of milliseconds")?,
                "u" => s.datagram = true,
                "v" => s.verbose = true,
                "help" => return Ok(Some(diag.help(HELP, 0))),
                _ => return Ok(Some(diag.version(env!("CARGO_PKG_VERSION"), 0))),
            }
        }
        Ok(None)
    };
    let done = match read() {
        Ok(Some(status)) => return status,
        Ok(None) => match parsed.operands[..] {
            [host] => work(host, &s),
            _ => return usage(),
        },
        Err(failure) => Err(failure),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure(text, status)) => {
            bu_sys::eprintln!("rdate: {text}");
            status.into()
        }
    }
}

#[test]
fn help_lists_every_option() {
    assert_eq!(bu_opt::unlisted(OPTIONS, HELP), [""; 0]);
}
