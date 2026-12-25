//! The hardware clock, and what a comparison with it suggests.
use crate::{failed, log::Row, speed, ticks_per_second, Adjtimex, Outcome};
use hwclock::moment::{wall, Moment};
use std::{ffi::OsStr, io, time::Duration};

const DEVICES: [&str; 3] = ["/dev/rtc", "/dev/rtc0", "/dev/misc/rtc"];
/// How long to wait for an interrupt that comes each second, and for a second to change.
const PATIENCE: Duration = Duration::from_secs(2);

/// Both clocks as a second of the hardware clock started. That one is shifted by whole
/// hours, and not corrected for its drift.
#[derive(Clone, Copy)]
pub struct Pair {
    pub system: Moment,
    pub cmos: i64,
}

/// The tick and frequency that end an error in parts per million, which was observed with
/// these. The frequency stays from 0 to the worth of a tick.
fn suggest(error: f64, tick: i64, frequency: i64) -> (i64, i64) {
    let hz = ticks_per_second(tick);
    let one = hz * 65536;
    let (tick, rest) = (tick + frequency / one, frequency % one);
    let more = error - (rest / 65536) as f64;
    let ticks = (more / hz as f64).floor() as i64 + 1;
    let fine = ((ticks * hz) as f64 - more) * 65536.0;
    (tick - ticks, fine as i64 + rest % 65536)
}

impl Adjtimex<'_> {
    /// Open the first clock there is, and give its name.
    fn open_clock(&mut self) -> Outcome<&'static str> {
        let mut first = None;
        for device in DEVICES {
            match self.host.open(OsStr::new(device)) {
                Ok(_) => {
                    self.explain(format_args!("opened {device} for reading"))?;
                    return Ok(device);
                }
                Err(e) => {
                    let text = format!("cannot open {device}: {}", bu_diag::file_error(&e));
                    self.explain(&text)?;
                    // One that is there says more than one that is not.
                    if e.kind() != io::ErrorKind::NotFound || first.is_none() {
                        first = Some(text);
                    }
                }
            }
        }
        Err(failed(first.unwrap_or_default()))
    }

    /// Wait for the clock's interrupt, and say whether it came.
    fn interrupted(&mut self, device: &str) -> Outcome<bool> {
        if self.busy {
            return Ok(false);
        }
        let mut problem = format!("{device} doesn't allow user access to update interrupts");
        if self.host.ticks(true).is_ok() {
            self.explain("waiting for CMOS update-ended interrupt")?;
            if self.host.tick(PATIENCE).is_ok_and(|came| came) {
                return Ok(true);
            }
            let _ = self.host.ticks(false);
            problem = format!("timeout waiting for a CMOS update interrupt from {device}");
        }
        self.explain(format_args!("{problem}\n - using busy wait instead"))?;
        self.busy = true;
        Ok(false)
    }

    /// Wait for a second of the hardware clock to start.
    pub fn read(&mut self) -> Outcome<Pair> {
        let device = self.open_clock()?;
        let unread = |e: io::Error| {
            let reason = bu_diag::file_error(&e);
            failed(format_args!(
                "ioctl({device}, RTC_RD_TIME) to read the CMOS clock failed: {reason}"
            ))
        };
        let (system, fields) = if self.interrupted(device)? {
            let system = self.host.now();
            let _ = self.host.ticks(false);
            (system, self.host.read().map_err(unread)?)
        } else {
            self.explain("waiting for CMOS time change")?;
            let start = self.host.steady();
            // Looking without a pause, because a late look counts as an error of the clock.
            let old = self.host.read().map_err(unread)?;
            loop {
                let new = self.host.read().map_err(unread)?;
                if new != old {
                    break (self.host.now(), new);
                }
                if self.host.steady().since(start) > PATIENCE.as_secs_f64() {
                    return Err(failed(format_args!("the time of {device} does not change")));
                }
            }
        };
        self.host.close();
        let utc = self.options.utc;
        let time = if utc {
            Some(wall(&fields))
        } else {
            // A clock that follows summer time is off by an hour, which the shift ends.
            self.zone.told(wall(&fields), Some(false), &mut 0).ok()
        };
        let Some(time) = time else {
            return Err(failed(format_args!("the time of {device} is not valid")));
        };
        let kind = if utc {
            "UTC"
        } else {
            "local time without summer time adjustment"
        };
        let date = bu_time::Timestamp::new(wall(&fields), 0)
            .and_then(|t| bu_time::Zone::utc().format(t, "%a %b %e %H:%M:%S %Y"))
            .unwrap_or_default();
        self.explain(format_args!(
            "CMOS time {date}\n (assuming {kind}) = {time}"
        ))?;
        let shift = match self.shift {
            Some(shift) => shift,
            None => self.find_shift(system.sec, time)?,
        };
        let cmos = time + shift * 3600;
        Ok(Pair { system, cmos })
    }

    /// The whole hours to add to the hardware clock's time, where a few minutes less than
    /// an hour are one too. The first reading decides, and says what is odd.
    fn find_shift(&mut self, system: i64, time: i64) -> Outcome<i64> {
        const NEAR: i64 = 360;
        let behind = system.saturating_sub(time);
        let hours = (behind.saturating_abs().saturating_add(NEAR)) / 3600 * behind.signum();
        self.shift = Some(hours);
        if hours.abs() > 13 {
            self.say(format_args!(
                "WARNING: CMOS time {time} differs from system time {system} by {hours}.00 hours\n"
            ))?;
        }
        if hours != 0 {
            self.explain(format_args!("adjusting CMOS times by {hours} hour"))?;
        }
        let behind = behind - hours * 3600;
        if behind.abs() > NEAR {
            let way = if behind < 0 { "ahead of" } else { "behind" };
            let minutes = behind.abs() as f64 / 60.0;
            self.say(format_args!(
                "WARNING: CMOS time is {minutes:.2} min {way} system clock\n"
            ))?;
        }
        Ok(hours)
    }

    /// Compare the clocks a number of times, and with --adjust follow the suggestions.
    pub fn compare(&mut self) -> Outcome {
        let mut last: Option<(f64, f64)> = None;
        for turn in 1..=self.options.count {
            if turn > 1 {
                // The next second to start is the one to wait for.
                let pause = self.options.interval as f64 - 0.5;
                self.host.sleep(Duration::from_secs_f64(pause));
            }
            let pair = self.read()?;
            if turn == 1 {
                self.say(
                    "                                      --- current ---   -- suggested --\n\
                     cmos time     system-cmos  error_ppm   tick      freq    tick      freq\n",
                )?;
            }
            let state = self.state()?;
            let cmos = pair.cmos as f64;
            let cmos = cmos + self.drift.lost(cmos);
            let ahead = pair.system.as_seconds() - cmos;
            let mut row = format!("{:10}{ahead:15.6}", cmos as i64);
            let error = last.map(|(time, before)| (ahead - before) / (cmos - time) * 1e6);
            row += &error.map_or(format!("{:11}", ""), |error| format!("{error:11.1}"));
            row += &format!("{:7}{:10}", state.tick, state.frequency);
            let better = error
                .filter(|_| turn > 2)
                .map(|error| suggest(error, state.tick, state.frequency));
            if let Some((tick, frequency)) = better {
                row += &format!("{tick:8}{frequency:10}");
            }
            self.say(row + "\n")?;
            last = Some((cmos, ahead));
            // The comparisons between the first and the last say little more, unless the rate
            // changed there.
            let telling = turn == 1 || turn == self.options.count || self.options.adjust;
            if self.options.logging() && telling {
                let good = turn > 1;
                self.write(&Row {
                    system_good: good,
                    cmos_good: good,
                    ..Row::new(pair, (pair.system, None), &state)
                })?;
            }
            // Each suggestion that is followed comes from three comparisons at one rate.
            let (true, Some((tick, frequency))) =
                (self.options.adjust && turn > 4 && turn % 3 == 2, better)
            else {
                continue;
            };
            let change = speed(tick, frequency) - speed(state.tick, state.frequency);
            if change.abs() > 10_000.0 && !self.options.force {
                return Err("\nERROR: required correction is greater than plus/minus 1 percent \
                            (10000 \nparts per million), quitting (use --force-adjust to override)."
                    .into());
            }
            self.set_rate(tick, frequency)?;
        }
        Ok(())
    }
}
