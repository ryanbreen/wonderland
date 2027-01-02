//! adjtimex(8): show, set, and estimate the rate of the system clock.
//!
//! The order of the checks, the messages, and the arithmetic follow the reference as
//! observed with a stand-in clock.
#![forbid(unsafe_code)]
mod compare;
mod log;
mod options;
mod review;
#[cfg(test)]
mod tests;

use bu_sys::klog::{self, Timex};
use bu_time::{Timestamp, Zone};
use hwclock::{
    clocks::{Clocks, Machine},
    number,
};
use options::{Asked, Options};
use std::{
    ffi::{OsStr, OsString},
    fmt::Display,
    io::{self, BufRead, Write},
    os::fd::AsFd,
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

const HELP: &str = "\
Usage: adjtimex [OPTION]...
Show, set, or estimate the rate of the system clock. Only root can change it.

Values to set and show:
  -p, --print              show the kernel's values, after any change
  -t, --tick USEC          the microseconds that a tick of the clock adds
  -f, --frequency N        a finer change of the rate: 65536 is one part per
                           million
  -s, --singleshot USEC    move the clock gradually by this much, once
  -o, --offset N           the offset for the kernel's phase-locked loop
  -S, --status N           the bits of the status
  -m, --maxerror USEC      the maximum error
  -e, --esterror USEC      the estimated error
  -T, --timeconstant N     the time constant of the loop
  -R, --reset              also set the clock to its own time after a change

Comparing with the hardware clock:
  -c, --compare[=COUNT]    compare the clocks, 8 times
  -a, --adjust[=COUNT]     also set the tick and the frequency that it suggests
      --force-adjust       even when they change the rate by over 1 percent
  -i, --interval SEC       the seconds from one comparison to the next, 10
  -u, --utc                the hardware clock has UTC, not local time
  -n, --nointerrupt        look at that clock until its second changes

Comparing with a right clock over days:
  -l, --log[=FILE]         add the time of both clocks to /var/log/clocks.log
  -h, --host SERVER        and the time of this NTP server
  -w, --watch              and a time that you type
  -r, --review[=FILE]      estimate the errors of both clocks from the log
                           (with --adjust, also correct the system clock)

  -V, --verbose            say more
      --help               show this help
  -v, --version            show the version
";

/// What adjtimex asks of a machine, besides its clocks.
trait Host: Clocks {
    /// adjtimex(2).
    fn adjust(&mut self, t: &mut Timex) -> io::Result<i32>;
    /// How far a server's clock is ahead, and at most how wrong that is, in seconds.
    fn ask(&mut self, server: &OsStr) -> Result<(f64, f64), String>;
    fn append(&mut self, path: &Path, text: &str) -> io::Result<()>;
}

/// How long another adjtimex may take to write to the log.
const PATIENCE: Duration = Duration::from_secs(10);

impl Host for Machine {
    fn adjust(&mut self, t: &mut Timex) -> io::Result<i32> {
        klog::adjtimex(t)
    }
    fn ask(&mut self, server: &OsStr) -> Result<(f64, f64), String> {
        let sample = rdate::ask(server, "adjtimex")?;
        // RFC 5905, section 4: the offset is within half of the round trip. A reply can count
        // a round trip of nothing, but the log has only milliseconds.
        let delay = sample.delay.max(1_000_000);
        Ok((sample.offset as f64 / 1e9, delay as f64 / 2e9))
    }
    fn append(&mut self, path: &Path, text: &str) -> io::Result<()> {
        use std::os::unix::fs::{FileExt, MetadataExt};
        let start = Instant::now();
        let mut seen = false;
        let (mut file, end) = loop {
            if seen {
                std::thread::sleep(Duration::from_millis(20));
            }
            // A pipe that is opened for reading too would not wait for its reader.
            let plain = std::fs::metadata(path).map_or(true, |named| named.is_file());
            let mut options = std::fs::File::options();
            let mut file = match options.read(plain).append(true).create(true).open(path) {
                // A rotation takes the log away before it makes the new one, and only then lets
                // others write to it. This user may have no right to make a file there.
                Err(e)
                    if seen
                        && e.kind() == io::ErrorKind::PermissionDenied
                        && start.elapsed() <= PATIENCE =>
                {
                    continue
                }
                opened => opened?,
            };
            seen = true;
            if text.is_empty() || !file.metadata()?.is_file() {
                return file.write_all(text.as_bytes());
            }
            // Until this entry is there or gone again, no other one may follow it.
            match bu_sys::lock_exclusive(file.as_fd()) {
                Ok(()) => {
                    // A rotation of the logs can have given the name to another file meanwhile.
                    let open = file.metadata()?;
                    let place = (open.dev(), open.ino());
                    if std::fs::metadata(path).is_ok_and(|now| (now.dev(), now.ino()) == place) {
                        break (file, open.len());
                    }
                }
                Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Err(e),
                Err(_) => {}
            }
            if start.elapsed() > PATIENCE {
                let text = "another program has it locked";
                return Err(io::Error::new(io::ErrorKind::WouldBlock, text));
            }
        };
        // A line that a crash cut short would take this one with it.
        let mut last = [b'\n'];
        if let Some(at) = end.checked_sub(1) {
            file.read_exact_at(&mut last, at)?;
        }
        let start = if last == [b'\n'] { "" } else { "\n" };
        file.write_all(format!("{start}{text}").as_bytes())
            .inspect_err(|_| {
                let _ = file.set_len(end);
            })
    }
}

/// How often the clock ticks, 100 times a second on most kernels. One tick more or less
/// changes the rate by as many parts per million.
fn ticks_per_second(tick: i64) -> i64 {
    // A kernel lets the tick differ from its usual length by a tenth.
    if (500..5000).contains(&tick) {
        1000
    } else {
        100
    }
}

/// How much faster than usual a clock with these settings runs, in parts per million.
fn speed(tick: i64, frequency: i64) -> f64 {
    let hz = ticks_per_second(tick);
    (tick as f64 - 1e6 / hz as f64) * hz as f64 + frequency as f64 / 65536.0
}

/// The digits after the point that show two digits of an error.
fn digits(error: f64) -> usize {
    (1.3 - error.log10()).min(12.0) as usize
}

/// The first line of /etc/adjtime: the seconds a day that hwclock adds to the hardware
/// clock, and the last time that it did.
#[derive(Default)]
struct Drift {
    daily: f64,
    adjusted: i64,
    left: f64,
}

impl Drift {
    fn parse(data: &[u8]) -> Self {
        let data = String::from_utf8_lossy(data);
        let line = data.lines().next().unwrap_or("");
        let (daily, at) = number::leading(line).unwrap_or_default();
        let (adjusted, end) = number::integer(&line[at..]).unwrap_or_default();
        let left = number::leading(&line[at + end..]).unwrap_or_default().0;
        Self {
            daily,
            adjusted,
            left,
        }
    }
    /// What the clock lost since then. Without the time of a correction nobody knows.
    fn lost(&self, time: f64) -> f64 {
        if self.adjusted == 0 {
            return 0.0;
        }
        self.left + self.daily * ((time - self.adjusted as f64) / 86400.0)
    }
}

struct Adjtimex<'a> {
    options: Options,
    host: &'a mut dyn Host,
    zone: Zone,
    drift: Drift,
    /// Whether the hardware clock's interrupt is no use.
    busy: bool,
    /// The hours to add to the hardware clock's time, once known.
    shift: Option<i64>,
    input: &'a mut dyn BufRead,
    out: &'a mut dyn Write,
}

type Outcome<T = ()> = Result<T, OsString>;

fn failed(e: impl Display) -> OsString {
    format!("adjtimex: {e}").into()
}
fn trouble(e: io::Error) -> OsString {
    if cfg!(target_os = "macos") && e.kind() == io::ErrorKind::Unsupported {
        return failed("not supported on macOS");
    }
    failed(bu_diag::file_error(&e))
}

impl Adjtimex<'_> {
    /// Write text, and flush it: the next step may wait for a clock or a person.
    fn say(&mut self, text: impl Display) -> Outcome {
        let written = write!(self.out, "{text}").and_then(|()| self.out.flush());
        written.map_err(|e| failed(bu_diag::write_error(&e)))
    }
    fn explain(&mut self, text: impl Display) -> Outcome {
        if self.options.verbose {
            self.say(format_args!("{text}\n"))?;
        }
        Ok(())
    }

    /// A time in the zone of TZ, as ctime(3) writes it.
    fn date(&self, time: i64) -> String {
        self.format(time, "%a %b %e %H:%M:%S %Y")
    }
    fn format(&self, time: i64, format: &str) -> String {
        let stamp = Timestamp::new(time, 0).ok();
        let text = stamp.and_then(|t| self.zone.format(t, format).ok());
        text.unwrap_or_else(|| time.to_string())
    }

    fn state(&mut self) -> Outcome<Timex> {
        let mut t = Timex::default();
        self.host.adjust(&mut t).map_err(trouble)?;
        Ok(t)
    }

    /// Set the rate for --adjust. The kernel may refuse the tick.
    fn set_rate(&mut self, old: &Timex, tick: i64, frequency: i64) -> Outcome {
        let change = speed(tick, frequency) - speed(old.tick, old.frequency);
        if change.abs() > 10_000.0 && !self.options.force {
            return Err(
                "\nERROR: required correction is greater than plus/minus 1 percent \
                        (10000 \nparts per million), quitting (use --force-adjust to override)."
                    .into(),
            );
        }
        let mut t = Timex {
            modes: Timex::TICK | Timex::FREQUENCY,
            tick,
            frequency,
            ..Default::default()
        };
        self.host.adjust(&mut t).map(drop).map_err(trouble)
    }

    fn print(&mut self, t: &Timex) -> Outcome {
        let (unit, width) = if t.status & Timex::NANO != 0 {
            ("ns", 9)
        } else {
            ("us", 6)
        };
        self.say(format_args!(
            "         mode: {}\n       offset: {}\n    frequency: {}\n     maxerror: {}\n     \
             esterror: {}\n       status: {}\ntime_constant: {}\n    precision: {}\n    \
             tolerance: {}\n         tick: {}\n     raw time:  {}s {}{unit} = {}.{:0width$}\n",
            t.modes,
            t.offset,
            t.frequency,
            t.max_error,
            t.estimated_error,
            t.status,
            t.constant,
            t.precision,
            t.tolerance,
            t.tick,
            t.seconds,
            t.part,
            t.seconds,
            t.part,
        ))
    }

    /// Set and show the kernel's values in one call.
    fn values(&mut self) -> Outcome {
        const EINVAL: i32 = 22;
        let mut t = self.options.timex;
        let done = self.host.adjust(&mut t);
        // A kernel without the call has filled in nothing.
        let known = !matches!(&done, Err(e) if e.kind() == io::ErrorKind::Unsupported);
        if self.options.print && known {
            self.print(&t)?;
        }
        match done {
            // TIME_OK, 0, is not worth a line.
            Ok(state) if self.options.print && state != 0 => {
                self.say(format_args!(" return value = {state}\n"))
            }
            Ok(_) => Ok(()),
            Err(e) => {
                if e.raw_os_error() == Some(EINVAL) {
                    let hz = ticks_per_second(self.state()?.tick);
                    self.say(format_args!(
                        "for this kernel:\n   USER_HZ = {hz} (nominally {hz} ticks per second)\n   \
                         {} <= tick <= {}\n   -32768000 <= frequency <= 32768000\n",
                        900_000 / hz,
                        1_100_000 / hz
                    ))?;
                }
                Err(trouble(e))
            }
        }?;
        if self.options.reset && self.options.timex.modes != 0 {
            let now = self.host.now();
            self.host.set_system(now).map_err(trouble)?;
        }
        Ok(())
    }

    fn run(&mut self) -> Outcome {
        let (compare, log) = (self.options.compare, self.options.logging());
        let review = self.options.review;
        if (review || log) && self.options.timex.modes != 0 {
            // The original ignores them without a word.
            self.say(
                "WARNING: options that set values are ignored with --log, --host, --watch, \
                 and --review\n",
            )?;
        }
        if review {
            return self.review();
        }
        if !compare && !log {
            return self.values();
        }
        if self.options.direct {
            let text = "--directisa is not supported: the clock is read through its device";
            return Err(failed(text));
        }
        if log {
            self.open_log()?;
        }
        if compare {
            self.compare()?;
        }
        if log {
            self.record()?;
        }
        Ok(())
    }
}

fn start(
    args: &[OsString],
    host: &mut dyn Host,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Outcome {
    let printed = |done: io::Result<()>| done.map_err(|e| failed(bu_diag::write_error(&e)));
    let options = match options::parse(args)? {
        Asked::Help => return printed(out.write_all(HELP.as_bytes())),
        Asked::Version => {
            let version = env!("CARGO_PKG_VERSION");
            return printed(writeln!(out, "adjtimex (Wonderland) {version}"));
        }
        Asked::Work(options) => options,
    };
    let drift = match host.load(Path::new("/etc/adjtime")) {
        Ok(data) => Drift::parse(&data),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Drift::default(),
        Err(e) if options.compare || options.review || options.logging() => {
            return Err(failed(format_args!(
                "/etc/adjtime: {}",
                bu_diag::file_error(&e)
            )))
        }
        Err(_) => Drift::default(),
    };
    Adjtimex {
        zone: host.zone(),
        drift,
        busy: options.no_interrupt,
        options,
        host,
        shift: None,
        input,
        out,
    }
    .run()
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let (mut host, stdin) = (Machine::default(), io::stdin());
    let done = start(&args, &mut host, &mut stdin.lock(), &mut bu_sys::stdout());
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let text = [error.as_encoded_bytes(), b"\n"].concat();
            let _ = io::stderr().lock().write_all(&text);
            ExitCode::FAILURE
        }
    }
}
