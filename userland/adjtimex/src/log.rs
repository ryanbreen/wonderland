//! The log of comparisons, and what a new line of it asks a person.
use crate::{compare::Pair, digits, failed, Adjtimex, Outcome};
use bu_sys::klog::Timex;
use hwclock::{moment::Moment, number};
use std::{ffi::OsStr, fmt::Display, io, path::Path};

const SYSTEM: &str = "  the system clock has run continuously,
  it has not been reset with `date' or `/sbin/hwclock`,
  the kernel time variables have not been changed, and
  the computer has not been suspended";
const CMOS: &str = "  the real time clock (cmos clock) has run continuously,
  it has not been reset with `/sbin/hwclock',
  no operating system other than Linux has been running, and
  ntpd has not been running";
const WTMP: &str = "/var/log/wtmp";
/// The uncertainty of a time that a person gives, in seconds: the usual, and the least.
const USUAL: f64 = 0.5;
const LEAST: f64 = 0.02;

/// A right time, and at most how wrong it is, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reference {
    pub time: f64,
    pub error: f64,
}

/// A line of the log. The flags say that a clock ran undisturbed since the line before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub reference: Option<Reference>,
    pub system: f64,
    pub tick: i64,
    pub frequency: i64,
    pub system_good: bool,
    pub cmos: f64,
    pub cmos_good: bool,
}

impl Row {
    /// The fields after the date and the time, which are for people. A line that lacks some
    /// is none, and what follows them does not count.
    fn parse(line: &str) -> Option<Self> {
        let fields: Vec<_> = line.split_ascii_whitespace().collect();
        let [_, _, time, error, system, tick, frequency, system_good, cmos, cmos_good, ..] =
            fields[..]
        else {
            return None;
        };
        let real = |text: &str| text.parse().ok().filter(|n: &f64| n.is_finite());
        let (time, error) = (real(time)?, real(error)?);
        Some(Self {
            // A line without a reference has 0 for both.
            reference: (time != 0.0 && error > 0.0).then_some(Reference { time, error }),
            system: real(system)?,
            tick: tick.parse().ok()?,
            frequency: frequency.parse().ok()?,
            system_good: system_good == "y",
            cmos: real(cmos)?,
            cmos_good: cmos_good == "y",
        })
    }
    /// Both clocks at a moment before they were read, and the reference then.
    pub fn new(pair: Pair, (start, reference): (Moment, Option<Reference>), state: &Timex) -> Self {
        Self {
            reference,
            system: start.as_seconds(),
            tick: state.tick,
            frequency: state.frequency,
            system_good: false,
            cmos: pair.cmos as f64 - pair.system.since(start),
            cmos_good: false,
        }
    }
    /// The best time that the line has.
    fn time(&self) -> i64 {
        self.reference.map_or(self.system, |r| r.time) as i64
    }
}

impl Display for Row {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let date = bu_time::Timestamp::new(self.time(), 0)
            .and_then(|t| bu_time::Zone::utc().format(t, "%Y-%m-%d %H:%M"))
            .map_err(|_| std::fmt::Error)?;
        write!(f, "{date} ")?;
        match self.reference {
            Some(Reference { time, error }) => {
                let digits = digits(error);
                write!(f, "{time:.digits$} {error:.digits$}")?;
            }
            None => write!(f, "0 0")?,
        }
        let flag = |good| if good { 'y' } else { 'n' };
        write!(
            f,
            " {:.3} {:5} {:7} {} {:.3} {}",
            self.system,
            self.tick,
            self.frequency,
            flag(self.system_good),
            self.cmos,
            flag(self.cmos_good)
        )
    }
}

/// The seconds of a day at hh:mm:ss, where a day may have a leap second.
fn clock_time(text: &str) -> Option<f64> {
    let mut parts = text.split(':');
    let mut whole = |limit: i64| {
        let part = parts.next()?;
        let good = part.bytes().all(|b| b.is_ascii_digit());
        part.parse::<i64>().ok().filter(|&n| good && n < limit)
    };
    let (hour, minute) = (whole(24)?, whole(60)?);
    let second = parts.next()?;
    let good = second.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let second = second.parse::<f64>().ok().filter(|&s| good && s < 61.0)?;
    let time = (hour * 3600 + minute * 60) as f64 + second;
    parts.next().is_none().then_some(time)
}

impl Adjtimex<'_> {
    /// Say at the start if the log cannot be written.
    pub fn open_log(&mut self) -> Outcome {
        self.append("")
    }

    fn append(&mut self, text: &str) -> Outcome {
        let path = Path::new(&self.options.file);
        self.host.append(path, text).map_err(|e| {
            let name = path.display();
            if e.kind() == io::ErrorKind::NotFound {
                format!("{name} does not exist, and could not be created").into()
            } else {
                failed(format_args!("{name}: {}", bu_diag::file_error(&e)))
            }
        })
    }

    /// The lines of the log. One that is missing has none.
    pub fn rows(&mut self) -> Outcome<Vec<Row>> {
        let path = Path::new(&self.options.file);
        match self.host.load(path) {
            Ok(data) => {
                let text = String::from_utf8_lossy(&data);
                Ok(text.lines().filter_map(Row::parse).collect())
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(failed(format_args!(
                "{}: {}",
                path.display(),
                bu_diag::file_error(&e)
            ))),
        }
    }

    /// A line of a person's answer.
    fn answer(&mut self) -> Outcome<String> {
        let mut line = Vec::new();
        match self.input.read_until(b'\n', &mut line) {
            Ok(0) => Err(failed("the input ended before an answer")),
            Ok(_) => Ok(String::from_utf8_lossy(&line).trim().to_owned()),
            Err(e) => Err(failed(bu_diag::file_error(&e))),
        }
    }

    fn sure(&mut self, since: &str, what: &str, usual: bool) -> Outcome<bool> {
        let shown = if usual { 'y' } else { 'n' };
        loop {
            self.say(format_args!(
                "\nAre you sure that, since {since},\n{what}? (y/n) [{shown}] "
            ))?;
            match self.answer()?.as_bytes().first() {
                None => return Ok(usual),
                Some(b'y' | b'Y') => return Ok(true),
                Some(b'n' | b'N') => return Ok(false),
                Some(_) => (),
            }
        }
    }

    /// Whether the machine knows of no change to the system clock since a line of the log,
    /// and of none to the hardware clock.
    fn undisturbed(&mut self, last: &Row, new: &Row, free: bool) -> Outcome<[bool; 2]> {
        let time = last.time();
        let since = self.date(time);
        self.say(format_args!("Last clock comparison was at {since}\n"))?;
        let same = (last.tick, last.frequency) == (new.tick, new.frequency);
        self.say(if same {
            "Kernel time variables are unchanged - good.\n"
        } else {
            "Kernel time variables have changed - bad.\n"
        })?;
        self.say(if free {
            "System clock is currently not disciplined - good.\n"
        } else {
            "System clock is synchronized (by ntpd?) - bad.\n"
        })?;
        self.say("Checking wtmp file...\n")?;
        let records = self
            .host
            .load(Path::new(WTMP))
            .and_then(|data| bu_utmp::read(&data));
        let mut quiet = true;
        match records {
            Ok(records) => {
                for (kind, good, bad) in [
                    (bu_utmp::BOOT, "has not booted", "was booted"),
                    (
                        bu_utmp::NEW_TIME,
                        "time has not been changed",
                        "time was reset",
                    ),
                ] {
                    let new = |r: &&bu_utmp::Record| r.kind == kind && r.seconds > time;
                    match records.iter().rfind(new) {
                        Some(record) => {
                            quiet = false;
                            let at = self.date(record.seconds);
                            self.say(format_args!("System {bad} at {at} - bad.\n"))?;
                        }
                        None => self.say(format_args!("System {good} since {since} - good.\n"))?,
                    }
                }
            }
            Err(e) => {
                quiet = false;
                let reason = bu_diag::file_error(&e);
                self.say(format_args!("cannot read {WTMP}: {reason} - bad.\n"))?;
            }
        }
        self.say("Checking /etc/adjtime...\n/sbin/hwclock ")?;
        let adjusted = self.drift.adjusted;
        let kept = adjusted <= time;
        let (what, when, verdict) = if kept {
            ("has not set", format!("since {since}"), "good")
        } else {
            ("set", format!("at {}", self.date(adjusted)), "bad")
        };
        self.say(format_args!(
            "{what} system time and adjusted the cmos clock \n{when} - {verdict}.\n"
        ))?;
        Ok([same && free && quiet && kept, kept])
    }

    pub fn write(&mut self, row: &Row) -> Outcome {
        self.append(&format!("{row}\n"))
    }

    fn show_reference(&mut self, system: f64, time: f64) -> Outcome {
        let date = self.date(time as i64);
        self.say(format_args!(
            "      reference time is {date}\n\
             reference time - system time = {time:.3} - {system:.3} = {:.3} sec\n",
            time - system
        ))
    }

    /// Ask a person for the time. Nothing is a person who quits.
    fn watch(&mut self) -> Outcome<Option<(Moment, Reference)>> {
        'again: loop {
            self.say("Please press <enter> when you know the time of day: ")?;
            self.answer()?;
            let system = self.host.now();
            let zone = self.format(system.sec, "%Z");
            let date = self.date(system.sec);
            self.say(format_args!("  system time then was {date} {zone}\n"))?;
            let time = loop {
                self.say(format_args!(
                    "What time was that according to your reference ({zone})?\n\
                     (hh:mm:ss, or `r' to retry, or `q' to quit): "
                ))?;
                let answer = self.answer()?;
                match answer.as_bytes().first() {
                    Some(b'r') => continue 'again,
                    Some(b'q') => return Ok(None),
                    _ => (),
                }
                if let Some(time) = clock_time(&answer) {
                    break self.nearest(system, time);
                }
            };
            self.show_reference(system.as_seconds(), time)?;
            self.say(format_args!(
                "How big could the error be in this, in seconds?\n\
                 (or `r' to retry, or `q' to quit) [.5] : "
            ))?;
            let answer = self.answer()?;
            match answer.as_bytes().first() {
                Some(b'r') => continue,
                Some(b'q') => return Ok(None),
                _ => (),
            }
            let mut error = number::leading(&answer).map_or(USUAL, |(error, _)| error);
            if error < LEAST {
                self.say("You get credit for .02 sec.\n")?;
                error = LEAST;
            }
            return Ok(Some((system, Reference { time, error })));
        }
    }

    /// The moment closest to `system` at which a clock in the zone shows a time of day.
    fn nearest(&self, system: Moment, time: f64) -> f64 {
        let day = |days: i64| {
            let part = |format| self.format(system.sec, format).parse::<i64>().ok();
            let (year, month) = (part("%Y")?, part("%m")?);
            let day = hwclock::moment::days(year, month - 1, part("%d")? + days);
            let told = self
                .zone
                .told(day * 86400 + time as i64, None, &mut 0)
                .ok()?;
            Some(told as f64 + time.fract())
        };
        let far = |t: &f64| (t - system.as_seconds()).abs();
        [-1, 0, 1]
            .into_iter()
            .filter_map(day)
            .min_by(|a, b| far(a).total_cmp(&far(b)))
            .unwrap_or(system.as_seconds())
    }

    fn ask(&mut self, server: &OsStr) -> Outcome<(Moment, Reference)> {
        let (offset, error) = self.host.ask(server).map_err(failed)?;
        let system = self.host.now();
        let time = system.as_seconds() + offset;
        self.show_reference(system.as_seconds(), time)?;
        Ok((system, Reference { time, error }))
    }

    /// Say how wrong a clock was that ran for some seconds, when both lines have a reference.
    fn estimate(&mut self, clock: &str, ran: f64, lines: [&Row; 2]) -> Outcome {
        let [Some(old), Some(new)] = lines.map(|row| row.reference) else {
            return Ok(());
        };
        let passed = new.time - old.time;
        if passed <= 0.0 {
            return Ok(());
        }
        let error = (old.error + new.error) / passed * 1e6;
        let wrong = (ran - passed) / passed * 1e6;
        let digits = digits(error);
        self.say(format_args!(
            "The estimated error in {clock} is {wrong:.digits$} +- {error:.digits$} ppm\n"
        ))
    }

    /// Add a line to the log, with a person's word on what happened since the last one.
    pub fn record(&mut self) -> Outcome {
        let reference = if let Some(server) = self.options.host.clone() {
            let (at, reference) = self.ask(&server)?;
            (at, Some(reference))
        } else if self.options.watch {
            match self.watch()? {
                Some((at, reference)) => (at, Some(reference)),
                None => return Ok(()),
            }
        } else {
            (self.host.now(), None)
        };
        let pair = self.read()?;
        let state = self.state()?;
        let mut row = Row::new(pair, reference, &state);
        if let Some(last) = self.rows()?.pop() {
            let since = self.date(last.time());
            let free = state.status & Timex::UNSYNCHRONIZED != 0;
            let usual = self.undisturbed(&last, &row, free)?;
            row.system_good = self.sure(&since, SYSTEM, usual[0])?;
            if row.system_good {
                self.estimate("system time", row.system - last.system, [&last, &row])?;
            }
            row.cmos_good = self.sure(&since, CMOS, usual[1])?;
            if row.cmos_good {
                self.estimate("the cmos clock", row.cmos - last.cmos, [&last, &row])?;
            }
        } else {
            self.say("No previous clock comparison in log file\n")?;
            let since = self.date(0);
            row.cmos_good = self.sure(&since, CMOS, false)?;
        }
        self.write(&row)?;
        let file = Path::new(&self.options.file).display().to_string();
        self.explain(format_args!("\nlog entry:\n{row}\nwritten to {file}"))
    }
}
