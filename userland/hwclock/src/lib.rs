//! hwclock(8): read and set the hardware clock, and set the system clock from it.
//!
//! The order of the checks, the messages, and the arithmetic follow the reference as
//! observed with stand-in clocks.
#![forbid(unsafe_code)]
mod adj;
pub mod clocks;
mod date;
pub mod moment;
pub mod number;
mod options;
#[cfg(test)]
mod tests;

use adj::{Adj, Scale};
use bu_time::{Timestamp, Zone};
use clocks::{Clocks, Machine};
use moment::Moment;
use options::{Function, Options};
use std::{
    ffi::{OsStr, OsString},
    fmt::{Arguments, Display},
    io::{self, Write},
    path::Path,
    process::ExitCode,
    time::Duration,
};

const NAME: &str = "hwclock";
const DEVICES: [&str; 3] = ["/dev/rtc0", "/dev/rtc", "/dev/misc/rtc"];
/// How often to look at a clock that does not interrupt, and how close to a time to
/// stop sleeping: a sleep may end late.
const GLANCE: Duration = Duration::from_micros(250);
const CLOSE: f64 = 0.002;

/// A failure whose message is written.
struct Failed;
type Outcome<T = ()> = Result<T, Failed>;
/// What the clock said as a second of it started, and the steady time then.
type Tick = (io::Result<bu_sys::klog::RtcTime>, Moment);

struct Hwclock<'a> {
    options: Options<'a>,
    clocks: &'a mut dyn Clocks,
    zone: Zone,
    /// The device in use, and its descriptor's number.
    device: &'a OsStr,
    number: i32,
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
    unwritten: Option<io::Error>,
}

fn complain(err: &mut dyn Write, reason: impl Display) -> Failed {
    let _ = writeln!(err, "{NAME}: {reason}");
    Failed
}

fn reason(e: &io::Error) -> String {
    bu_diag::file_error(e)
}

/// Whether the clock has no such request. Then there is another way to do it.
fn lacks(e: &io::Error) -> bool {
    const EINVAL: i32 = 22;
    const ENOTTY: i32 = 25;
    matches!(e.raw_os_error(), Some(EINVAL | ENOTTY)) || e.kind() == io::ErrorKind::Unsupported
}

impl Hwclock<'_> {
    fn say(&mut self, text: impl Display) {
        if self.unwritten.is_none() {
            self.unwritten = writeln!(self.out, "{text}").err();
        }
    }
    fn explain(&mut self, text: Arguments<'_>) {
        if self.options.verbose {
            self.say(text);
        }
    }
    fn fail<T>(&mut self, reason: impl Display) -> Outcome<T> {
        Err(complain(self.err, reason))
    }

    /// Open the clock that -f names, or the first one there is.
    fn open(&mut self) -> io::Result<()> {
        if self.options.device.is_some() {
            self.number = self.clocks.open(self.device)?;
            return Ok(());
        }
        let mut first = None;
        for device in DEVICES {
            self.explain(format_args!("Trying to open: {device}"));
            match self.clocks.open(OsStr::new(device)) {
                Ok(number) => {
                    (self.device, self.number) = (OsStr::new(device), number);
                    return Ok(());
                }
                Err(e) => {
                    const ENODEV: i32 = 19;
                    let absent =
                        e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(ENODEV);
                    if !absent {
                        if self.options.verbose {
                            complain(
                                self.err,
                                format_args!("cannot open {device}: {}", reason(&e)),
                            );
                        }
                        return Err(e);
                    }
                    first.get_or_insert(e);
                }
            }
        }
        Err(first.unwrap_or_else(|| io::ErrorKind::NotFound.into()))
    }

    fn device(&self) -> std::path::Display<'_> {
        Path::new(self.device).display()
    }

    fn print_parameter(&mut self, name: &OsStr) -> Outcome {
        let shown = name.to_string_lossy();
        let found = match parameter(&shown) {
            None => self.fail("could not convert parameter name to number"),
            Some(parameter) => self
                .read_parameter(parameter)
                .map(|value| (parameter, value)),
        };
        match found {
            Ok((parameter, value)) => {
                self.say(format_args!(
                    "The RTC parameter {parameter:#x} is set to {value:#x}."
                ));
                Ok(())
            }
            Err(Failed) => self.fail(format_args!("unable to read the RTC parameter {shown}")),
        }
    }

    fn read_parameter(&mut self, parameter: u64) -> Outcome<u64> {
        if let Err(e) = self.open() {
            let text = format!("cannot open {}: {}", self.device(), reason(&e));
            return self.fail(text);
        }
        let result = self.clocks.parameter(parameter, self.options.index);
        self.requested(
            format!("ioctl({}, RTC_PARAM_GET, param) to", self.number),
            result,
        )
    }

    /// Report a request of the clock.
    fn requested<T>(&mut self, call: String, result: io::Result<T>) -> Outcome<T> {
        let device = self.device().to_string();
        match result {
            Ok(value) => {
                self.explain(format_args!("{call} {device} succeeded."));
                Ok(value)
            }
            Err(e) => self.fail(format_args!("{call} {device} failed: {}", reason(&e))),
        }
    }

    fn set_parameter(&mut self, text: &OsStr) -> Outcome {
        let text = text.to_string_lossy();
        // Text after a second equals sign is ignored, as by the reference.
        let mut parts = text.split('=');
        let (name, value) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if name.is_empty() != value.is_empty() {
            return self.fail("expected <param>=<value>");
        }
        let Some(parameter) = parameter(name) else {
            return self.fail("could not convert parameter name to number");
        };
        let Some(value) = number::unsigned(value) else {
            return self.fail("could not convert parameter value to number");
        };
        if self.options.test {
            return Ok(());
        }
        self.open_plainly()?;
        let result = self
            .clocks
            .set_parameter(parameter, self.options.index, value);
        self.requested(
            format!("ioctl({}, RTC_PARAM_SET, param) to", self.number),
            result,
        )
    }

    fn open_plainly(&mut self) -> Outcome {
        self.open().or_else(|_| {
            let text = format!("cannot open {}", self.device());
            self.fail(text)
        })
    }

    fn print_voltage(&mut self) -> Outcome {
        let device = self.device().to_string();
        let call = format!("ioctl({}, RTC_VL_READ) on {device}", self.number);
        let bits = match self.clocks.voltage() {
            Ok(bits) => bits,
            Err(e) => return self.fail(format_args!("{call} failed: {}", reason(&e))),
        };
        self.explain(format_args!("{call} returned {bits:#x}"));
        // The RTC_VL_ bits of rtc(4).
        let known = [
            "Voltage too low, RTC data is invalid",
            "Backup voltage is low",
            "Backup empty or not present",
            "Voltage is low, RTC accuracy is reduced",
            "Backup switchover happened",
        ];
        for (n, meaning) in known.iter().enumerate() {
            if bits & 1 << n != 0 {
                self.say(format_args!("{:#04x} - {meaning}", 1 << n));
            }
        }
        let rest = bits >> known.len() << known.len();
        if rest != 0 {
            self.say(format_args!("{rest:#04x} - unknown bit(s)"));
        }
        Ok(())
    }

    fn clear_voltage(&mut self) -> Outcome {
        if self.options.test {
            self.say("Test mode: nothing was changed.");
            return Ok(());
        }
        let result = self.clocks.clear_voltage();
        self.requested(format!("ioctl({}, RTC_VL_CLEAR) on", self.number), result)
    }

    fn run(&mut self, start: Moment) -> Outcome {
        if let Some(name) = self.options.parameter {
            return self.print_parameter(name);
        }
        if let Some(text) = self.options.assignment {
            return self.set_parameter(text);
        }
        if self.options.voltage || self.options.clear {
            // Once for both, because a clock can be open only once (rtc(4)).
            self.open_plainly()?;
            if self.options.voltage {
                self.print_voltage()?;
            }
            if self.options.clear {
                self.clear_voltage()?;
            }
            return Ok(());
        }
        let version = bu_diag::version_line(NAME, env!("CARGO_PKG_VERSION"));
        self.explain(format_args!("{version}\nSystem Time: {start}"));
        let function = self.options.function;
        if !matches!(function, Function::Predict | Function::Zone) {
            if self.open().is_err() {
                self.explain(format_args!("No usable clock interface found."));
                self.fail("Cannot access the Hardware Clock via any known method.")
                    .or_else(|Failed| match self.options.verbose {
                        true => Err(Failed),
                        false => self.fail(
                            "Use the --verbose option to see the details of our search for an \
                             access method.",
                        ),
                    })?;
            }
            self.explain(format_args!("Using the rtc interface to the clock."));
        }
        // Only the scale matters to --systz.
        let mut adj = if function == Function::Zone && self.options.scale.is_some() {
            Adj::default()
        } else {
            self.load()?
        };
        let kept = adj.scale;
        adj.scale = match self.options.scale.unwrap_or(kept) {
            Scale::Local => Scale::Local,
            _ => Scale::Utc,
        };
        let scale = if adj.scale == Scale::Local {
            "local time"
        } else {
            "UTC time"
        };
        self.explain(format_args!("Assuming hardware clock is kept in {scale}."));
        match function {
            Function::Predict => {
                let date = self.options.date.unwrap_or_default();
                let lost = self.lost(&adj, date);
                let time = Moment::seconds(date).plus(-lost.as_seconds());
                self.explain(format_args!(
                    "Target date:   {date}\nPredicted RTC: {}",
                    time.sec
                ));
                self.show(time)?;
            }
            Function::Zone => self.set_zone(&adj)?,
            Function::Show | Function::Get => {
                let (clock, at) = self.read(&adj)?;
                let lost = self.lost(&adj, clock);
                let time = Moment::seconds(clock).plus(-at.since(start));
                self.show(if function == Function::Get {
                    time.and(lost)
                } else {
                    time
                })?;
            }
            Function::ToSystem => {
                let (clock, _) = self.read(&adj)?;
                let time = Moment::seconds(clock).and(self.lost(&adj, clock));
                self.set_system(&adj, time)?;
            }
            Function::FromSystem | Function::Set => self.set(&mut adj, start)?,
            Function::Adjust => self.adjust(&mut adj, kept)?,
        }
        if self.options.test {
            self.say("Test mode: nothing was changed.");
        }
        Ok(())
    }

    fn load(&mut self) -> Outcome<Adj> {
        let Some(path) = self.options.adjfile else {
            return Ok(Adj::default());
        };
        let data = match self.clocks.load(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Adj::default()),
            Err(e) => {
                let text = format!("cannot open {}: {}", path.display(), reason(&e));
                return self.fail(text);
            }
            Ok(data) => data,
        };
        let (adj, warnings) = Adj::parse(&data);
        for warning in warnings {
            complain(self.err, warning);
        }
        self.explain(format_args!(
            "Last drift adjustment done at {} seconds after 1969\n\
             Last calibration done at {} seconds after 1969\n\
             Hardware clock is on {} time",
            adj.adjusted,
            adj.calibrated,
            match adj.scale {
                Scale::Utc => "UTC",
                Scale::Local => "local",
                Scale::Unknown => "unknown",
            }
        ));
        Ok(adj)
    }

    fn save(&mut self, adj: &Adj) -> Outcome {
        let Some(path) = self.options.adjfile else {
            return Ok(());
        };
        let data = adj.text();
        self.explain(format_args!(
            "New {} data:\n{}",
            path.display(),
            data.trim_end()
        ));
        if self.options.test {
            return Ok(());
        }
        self.clocks
            .store(path, data.as_bytes())
            .or_else(|(what, e)| {
                self.fail(format_args!(
                    "cannot {what} {}: {}",
                    path.display(),
                    reason(&e)
                ))
            })
    }

    fn lost(&mut self, adj: &Adj, time: i64) -> Moment {
        let since = time.saturating_sub(adj.adjusted);
        let seconds = if since == 1 { "second" } else { "seconds" };
        let lost = adj.lost(time);
        self.explain(format_args!(
            "Time since last adjustment is {since} {seconds}\n\
             Calculated Hardware Clock drift is {lost} seconds"
        ));
        // --adjust has its own words for this, and sets nothing.
        if adj.adjusted == 0 && adj.drift != 0.0 && self.options.function != Function::Adjust {
            self.explain(format_args!(
                "Not correcting the drift because last adjustment time is zero, so history is bad."
            ));
            return Moment::length(adj.left);
        }
        lost
    }

    fn show(&mut self, time: Moment) -> Outcome {
        let text = Timestamp::new(time.sec, time.micro as u32 * 1000)
            .and_then(|stamp| self.zone.format(stamp, "%Y-%m-%d %T.%6N%:z"));
        match text {
            Ok(text) => {
                self.say(text);
                Ok(())
            }
            Err(_) => self.fail(format_args!("time {} is out of range.", time.sec)),
        }
    }

    /// The time of the hardware clock as a second of it starts, and the steady time then.
    fn read(&mut self, adj: &Adj) -> Outcome<(i64, Moment)> {
        self.explain(format_args!("Waiting for clock tick..."));
        let (fields, at) = match self.tick() {
            Ok(read) => read,
            Err(Failed) => {
                self.explain(format_args!("...synchronization failed"));
                return Err(Failed);
            }
        };
        self.explain(format_args!("...got clock tick"));
        let fields = match fields {
            Ok(fields) => fields,
            Err(e) => {
                self.unread::<()>(e).ok();
                return self.fail("RTC read returned an invalid value.");
            }
        };
        let [second, minute, hour, day, month, year, ..] = fields.map(i64::from);
        let shown = |year: i64, month: i64, day: i64| {
            format!("{year:4}/{month:02}/{day:02} {hour:02}:{minute:02}:{second:02}")
        };
        let raw = shown(year + 1900, month + 1, day);
        self.explain(format_args!("Time read from Hardware Clock: {raw}"));
        let local = adj.scale == Scale::Local;
        let utc = Zone::utc();
        let zone = if local { &self.zone } else { &utc };
        let Some(time) = moment::told(zone, &fields) else {
            return self.fail("RTC read returned an invalid value.");
        };
        let normal = Timestamp::new(time, 0).and_then(|t| zone.format(t, "%Y/%m/%d %T"));
        let normal = normal.unwrap_or(raw);
        self.explain(format_args!(
            "Hw clock time : {normal} = {time} seconds since 1969"
        ));
        Ok((time, at))
    }

    fn unread<T>(&mut self, e: io::Error) -> Outcome<T> {
        let text = format!(
            "ioctl(RTC_RD_NAME) to {} to read the time failed: {}",
            self.device(),
            reason(&e)
        );
        self.fail(text)
    }

    /// Wait for a second to start, and read the clock.
    fn tick(&mut self) -> Outcome<Tick> {
        let device = self.device().to_string();
        if let Err(e) = self.clocks.ticks(true) {
            let call = format!("ioctl({}, RTC_UIE_ON, 0)", self.number);
            if !lacks(&e) {
                return self.fail(format_args!("{call} to {device} failed: {}", reason(&e)));
            }
            self.explain(format_args!(
                "{call}: {}\nWaiting in loop for time from {device} to change",
                reason(&e)
            ));
            return self.glance();
        }
        let ticked = self.clocks.tick(Duration::from_secs(10));
        let at = self.clocks.steady();
        // The device closes when hwclock ends, which stops the interrupts too.
        let _ = self.clocks.ticks(false);
        let call = format!("select() to {device} to wait for clock tick");
        match ticked {
            Ok(true) => Ok((self.clocks.read(), at)),
            Ok(false) => self.fail(format_args!("{call} timed out")),
            Err(e) => self.fail(format_args!("{call} failed: {}", reason(&e))),
        }
    }

    /// Read the clock until its second changes.
    fn glance(&mut self) -> Outcome<Tick> {
        let start = self.clocks.steady();
        let first = match self.clocks.read() {
            Ok(fields) => fields[0],
            Err(e) => return self.unread(e),
        };
        loop {
            let fields = match self.clocks.read() {
                Ok(fields) => fields,
                Err(e) => return self.unread(e),
            };
            let at = self.clocks.steady();
            if fields[0] != first {
                return Ok((Ok(fields), at));
            }
            if at.since(start) > 1.5 {
                return self.fail("Timed out waiting for time change.");
            }
            self.clocks.sleep(GLANCE);
        }
    }

    /// The zone's offset now, in minutes west of UTC.
    fn west(&mut self) -> i32 {
        let now = self.clocks.now().sec;
        let wall = moment::fields(&self.zone, now)
            .and_then(|fields| moment::told(&Zone::utc(), &fields))
            .unwrap_or(now);
        ((now - wall) / 60) as i32
    }

    fn set_zone(&mut self, adj: &Adj) -> Outcome {
        let west = self.west();
        if adj.scale == Scale::Local {
            self.explain(format_args!(
                "Calling settimeofday(NULL, {west}) to warp System time, set PCIL and the \
                 kernel tz."
            ));
            return self.tell_zone(west);
        }
        // The first call after a boot moves the clock by its zone, which must be 0 here.
        self.explain(format_args!(
            "Calling settimeofday(NULL, 0) to lock the warp_clock function."
        ));
        self.tell_zone(0)?;
        if west != 0 {
            self.explain(format_args!(
                "Calling settimeofday(NULL, {west}) to set the kernel timezone."
            ));
            self.tell_zone(west)?;
        }
        Ok(())
    }

    fn tell_zone(&mut self, west: i32) -> Outcome {
        if self.options.test {
            return Ok(());
        }
        match self.clocks.set_zone(west) {
            // A kernel that keeps no zone still has a clock to set.
            Err(e)
                if e.kind() == io::ErrorKind::Unsupported
                    && self.options.function == Function::ToSystem =>
            {
                Ok(())
            }
            result => self.set_day(result),
        }
    }

    fn set_day(&mut self, result: io::Result<()>) -> Outcome {
        result.or_else(|e| self.fail(format_args!("settimeofday() failed: {}", reason(&e))))
    }

    fn set_system(&mut self, adj: &Adj, time: Moment) -> Outcome {
        self.set_zone(adj)?;
        self.explain(format_args!(
            "Calling settimeofday({time}, NULL) to set the System time."
        ));
        if self.options.test {
            return Ok(());
        }
        let result = self.clocks.set_system(time);
        self.set_day(result)
    }

    fn set(&mut self, adj: &mut Adj, start: Moment) -> Outcome {
        let date = self
            .options
            .date
            .filter(|_| self.options.function == Function::Set);
        let read = if self.options.learn {
            let (clock, at) = self.read(adj)?;
            Some((Moment::seconds(clock).and(self.lost(adj, clock)), at))
        } else {
            None
        };
        // The clock gets the time that the system clock had at `reference`.
        let (time, reference) = match date {
            Some(date) => (date, start),
            None => (start.sec, Moment::seconds(start.sec)),
        };
        self.set_at(adj, time, reference)?;
        if self.options.adjfile.is_none() {
            return Ok(());
        }
        // A step of the system clock meanwhile corrects the times that it gave before.
        let steady = self.clocks.steady();
        let step = match date {
            Some(_) => 0.0,
            None => self.clocks.now().since(steady),
        };
        let time = time.saturating_add(step.round() as i64);
        let text = match (read, date) {
            (None, _) => {
                "Not adjusting drift factor because the --update-drift option was not used.".into()
            }
            (Some((clock, at)), None) => adj.calibrate(at.plus(step), clock),
            (Some((clock, at)), Some(date)) => {
                adj.calibrate(Moment::seconds(date), clock.plus(-at.since(start)))
            }
        };
        self.explain(format_args!("{text}"));
        (adj.adjusted, adj.calibrated) = (time, time);
        self.save(adj)
    }

    fn adjust(&mut self, adj: &mut Adj, kept: Scale) -> Outcome {
        let (clock, at) = self.read(adj)?;
        let lost = self.lost(adj, clock);
        if (-1.0..1.0).contains(&lost.as_seconds()) {
            self.say("Needed adjustment is less than one second, so not setting clock.");
        } else if adj.adjusted == 0 {
            self.explain(format_args!(
                "Not setting clock because last adjustment time is zero, so history is bad."
            ));
        } else if adj.drift.abs() > adj::MOST {
            self.explain(format_args!(
                "Not setting clock because drift factor {:.6} is far too high.",
                adj.drift
            ));
        } else {
            let time = Moment::seconds(clock).and(lost);
            self.set_at(adj, time.sec, at.plus(-(time.micro as f64 / 1e6)))?;
            adj.adjusted = time.sec;
            return self.save(adj);
        }
        if adj.scale == kept {
            return Ok(());
        }
        self.save(adj)
    }

    /// Set the hardware clock to `time`, which it was at `reference`. Setting the clock
    /// starts a second of it, so wait for one to start, as far into it as --delay says.
    /// --systohc follows the system clock through a step. The others only measure how long
    /// they wait.
    fn set_at(&mut self, adj: &Adj, time: i64, reference: Moment) -> Outcome {
        let name = self.clocks.name(self.device);
        if let Some(name) = &name {
            self.explain(format_args!("RTC type: '{name}'"));
        }
        // The clock of a PC ticks half a second after it is set.
        let usual = if name.is_none_or(|name| name == "rtc_cmos") {
            0.5
        } else {
            0.0
        };
        let delay = self.options.delay.unwrap_or(usual);
        self.explain(format_args!("Using delay: {delay:.6} seconds"));
        let first = reference.plus(delay);
        // After a step back, this is before `first`.
        let after = |now: Moment| {
            let steps = now.since(first).floor() + 1.0;
            Moment::new(first.sec.saturating_add(steps as i64), first.micro)
        };
        let (mut target, mut tolerance) = (first, 0.001);
        let mut before = reference;
        loop {
            let now = if self.options.function == Function::FromSystem {
                self.clocks.now()
            } else {
                self.clocks.steady()
            };
            if now < before {
                let back = now.since(before);
                target = after(now);
                self.explain(format_args!(
                    "time jumped backward {back:.6} seconds to {now} - retargeting"
                ));
            }
            before = now;
            let past = now.since(target);
            if past < -CLOSE {
                // Look at the clock at times, because something else may set it.
                let sleep = Duration::from_secs_f64((-past - CLOSE).min(0.1));
                self.clocks.sleep(sleep);
            } else if past < 0.0 {
                std::hint::spin_loop();
            } else if past <= tolerance {
                self.explain(format_args!(
                    "{now} is close enough to {target} ({past:.6} < {tolerance:.6})"
                ));
                break;
            } else {
                self.explain(format_args!(
                    "missed it - {now} is too far past {target} ({past:.6} > {tolerance:.6})"
                ));
                target = after(now);
                tolerance *= 2.0;
            }
        }
        let steps = target.sec.saturating_sub(first.sec);
        let new = time.saturating_add(steps);
        self.explain(format_args!(
            "Set RTC to {new} ({time} + {steps}; refsystime = {reference})"
        ));
        let utc = Zone::utc();
        let zone = if adj.scale == Scale::Local {
            &self.zone
        } else {
            &utc
        };
        let Some(fields) = moment::fields(zone, new) else {
            return self.fail(format_args!("time {new} is out of range."));
        };
        let [second, minute, hour, ..] = fields;
        self.explain(format_args!(
            "Setting Hardware Clock to {hour:02}:{minute:02}:{second:02} = {new} seconds \
             since 1969"
        ));
        if self.options.test {
            return Ok(());
        }
        if let Err(e) = self.clocks.write(&fields) {
            let text = format!(
                "ioctl(RTC_SET_TIME) to {} to set the time failed: {}",
                self.device(),
                reason(&e)
            );
            return self.fail(text);
        }
        self.explain(format_args!("ioctl(RTC_SET_TIME) was successful."));
        Ok(())
    }
}

/// The number of a parameter, as linux/rtc.h has them.
fn parameter(name: &str) -> Option<u64> {
    match name {
        "features" => Some(0),
        "correction" => Some(1),
        "bsm" => Some(2),
        _ => number::unsigned(name),
    }
}

/// Run with these clocks. An error of `out` is given back, and the status is that of
/// everything else.
fn hwclock(
    args: &[OsString],
    clocks: &mut dyn Clocks,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> (u8, io::Result<()>) {
    let (zone, start) = (clocks.zone(), clocks.steady());
    let options = match options::read(args, &zone, start.sec, out, err) {
        Ok(Some(options)) => options,
        Ok(None) => return (0, out.flush()),
        Err(Failed) => return (1, Ok(())),
    };
    let device = options.device.unwrap_or(OsStr::new(DEVICES[0]));
    let mut hwclock = Hwclock {
        options,
        clocks,
        zone,
        device,
        number: 0,
        out,
        err,
        unwritten: None,
    };
    let result = hwclock.run(start);
    let written = hwclock.unwritten.map_or_else(|| hwclock.out.flush(), Err);
    (u8::from(result.is_err()), written)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let mut out = bu_diag::Output::new(bu_sys::stdout());
    let err = &mut io::stderr().lock();
    let (status, written) = hwclock(&args, &mut Machine::default(), &mut out, err);
    match written {
        Ok(()) => out.finish(NAME, status, 1),
        Err(e) => {
            complain(err, bu_diag::write_error(&e));
            ExitCode::FAILURE
        }
    }
}
