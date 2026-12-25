//! What a log says of the errors of both clocks.
use crate::{
    digits,
    log::{Reference, Row},
    speed, Adjtimex, Outcome,
};

/// The uncertainty of the length of an interval between two readings of both clocks, in
/// seconds, which the reference uses.
const READING: f64 = 17.68e-6;
/// An error over this, in parts per million, comes from a clock that was set.
const MOST: f64 = 10_000.0;
/// What is known of an error without any reading: it is 0, give or take this.
const UNKNOWN: f64 = 100_000.0;
/// A suggestion needs an error that is known better than this.
const VAGUE: f64 = 100.0;

/// How much a clock gains in parts per million of its own time, and the uncertainty of it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rate {
    value: f64,
    error: f64,
}

/// What one interval of the log tells.
#[derive(Default)]
struct Interval {
    /// The system clock against the hardware clock, and each against the reference.
    difference: Option<Rate>,
    system: Option<Rate>,
    cmos: Option<Rate>,
}

impl Interval {
    /// The rates are those of a system clock with the usual tick and no frequency.
    fn new(old: &Row, new: &Row) -> Self {
        let speed = speed(new.tick, new.frequency);
        let rate = |value: f64, error: f64| {
            Some(Rate { value, error }).filter(|r| r.value.abs() <= MOST && error.is_finite())
        };
        let system = new.system - old.system;
        let cmos = new.cmos - old.cmos;
        let mut found = Self::default();
        if new.system_good && new.cmos_good && system > 0.0 && cmos > 0.0 {
            let value = (system - cmos) / system * 1e6 - speed;
            found.difference = rate(value, READING / system * 1e6);
        }
        if let (Some(from), Some(to)) = (old.reference, new.reference) {
            let passed = to.time - from.time;
            let error = from.error.hypot(to.error) / passed * 1e6;
            let wrong = |ran: f64| (ran - passed) / ran * 1e6;
            if passed > 0.0 && system > 0.0 && new.system_good {
                found.system = rate(wrong(system) - speed, error);
            }
            if passed > 0.0 && cmos > 0.0 && new.cmos_good {
                found.cmos = rate(wrong(cmos), error);
            }
        }
        found
    }
}

/// The least-squares errors of the hardware clock and the system clock.
fn solve(intervals: &[Interval]) -> [Rate; 2] {
    // The sums of weights, and of values times weights, over each kind of rate.
    let unknown = UNKNOWN.powi(-2);
    let (mut cmos, mut system, mut both) = ((unknown, 0.0), (unknown, 0.0), (0.0, 0.0));
    for interval in intervals {
        // Of three rates that one interval gives, the third says nothing new.
        let all = interval.difference.and(interval.system).and(interval.cmos);
        let share = if all.is_some() { 0.5 } else { 1.0 };
        for (sum, rate, share) in [
            (&mut cmos, interval.cmos, share),
            (&mut system, interval.system, share),
            (&mut both, interval.difference, 1.0),
        ] {
            if let Some(rate) = rate {
                let weight = share * rate.error.max(1e-9).powi(-2);
                sum.0 += weight;
                sum.1 += weight * rate.value;
            }
        }
    }
    // The weights of the difference are many powers of ten larger than the others, so the
    // solution of the two equations is written without subtracting them from each other.
    let determinant = cmos.0 * system.0 + both.0 * (cmos.0 + system.0);
    let shared = both.0 * (cmos.1 + system.1);
    let solution = |own: (f64, f64), other: f64, both_value: f64| Rate {
        value: (other * (own.1 + both_value) + shared) / determinant,
        error: ((other + both.0) / determinant).sqrt(),
    };
    [
        solution(cmos, system.0, -both.1),
        solution(system, cmos.0, both.1),
    ]
}

/// The tick and the frequency that correct an error.
fn correct(error: f64, hz: i64) -> (i64, i64) {
    let needed = -error;
    let ticks = if needed.abs() < hz as f64 {
        0
    } else {
        (needed / hz as f64).round() as i64
    };
    let fine = (needed - (ticks * hz) as f64) * 65536.0;
    (1_000_000 / hz + ticks, fine.round() as i64)
}

impl std::fmt::Display for Rate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let digits = digits(self.error);
        write!(f, "{:.digits$} +- {:.digits$}", self.value, self.error)
    }
}

impl Adjtimex<'_> {
    pub fn review(&mut self) -> Outcome {
        let rows = self.rows()?;
        let Some(last) = rows.last() else {
            return self.say("No previous clock comparison in log file\n");
        };
        let pairs: Vec<_> = rows.windows(2).collect();
        let found: Vec<_> = pairs.iter().map(|p| Interval::new(&p[0], &p[1])).collect();
        type Column = (&'static str, bool, fn(&Interval) -> Option<Rate>);
        let columns: [Column; 3] = [
            ("sys - cmos", false, |i| i.difference),
            ("cmos_error", true, |i| i.cmos),
            ("sys_error", true, |i| i.system),
        ];
        for (title, referred, rate) in columns {
            self.say(format_args!(
                "start                     finish                    days    {title} (ppm)\n"
            ))?;
            for (pair, interval) in pairs.iter().zip(&found) {
                let Some(rate) = rate(interval) else {
                    continue;
                };
                let time = |r: &Option<Reference>| r.map_or(0.0, |r| r.time);
                let seconds = if referred {
                    time(&pair[1].reference) - time(&pair[0].reference)
                } else {
                    pair[1].system - pair[0].system
                };
                let [start, finish] = [&pair[0], &pair[1]].map(|r| self.date(r.system as i64));
                let days = seconds / 86400.0;
                self.say(format_args!("{start}  {finish}  {days:.4}  {rate}\n"))?;
            }
        }
        let hz = crate::ticks_per_second(last.tick);
        let [cmos, system] = solve(&found);
        self.say(format_args!(
            "least-squares solution:\n   cmos_error = {cmos} ppm\n"
        ))?;
        self.say(if cmos.error < VAGUE {
            let daily = -cmos.value * 0.0864;
            format!("      suggested adjustment = {daily:.4} sec/day\n")
        } else {
            "      (no suggestion)\n".into()
        })?;
        let daily = self.drift.daily;
        self.say(format_args!(
            "        current adjustment = {daily:.4} sec/day\n   sys_error = {system} ppm\n"
        ))?;
        let better = (system.error < VAGUE).then(|| correct(system.value, hz));
        self.say(match better {
            Some((tick, frequency)) => {
                format!("      suggested tick = {tick:5}  freq = {frequency:9}\n")
            }
            None => "      (no suggestion)\n".into(),
        })?;
        let state = self.state()?;
        self.say(format_args!(
            "        current tick = {:5}  freq = {:9}\n\
             note: clock variations and unstated data errors may mean that the\n\
             least squares solution has a bigger error than estimated here\n",
            state.tick, state.frequency
        ))?;
        if let (true, Some((tick, frequency))) = (self.options.adjust, better) {
            self.say(format_args!("new tick = {tick:5}  freq = {frequency:7}\n"))?;
            self.set_rate(&state, tick, frequency)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sum_of_many_powers_of_ten_keeps_every_reading() {
        let rate = |value, error| Some(Rate { value, error });
        // Two readings of the difference alone. Half of their mean is in each clock.
        let difference = |value| Interval {
            difference: rate(value, 2e-4),
            ..Default::default()
        };
        let [cmos, system] = solve(&[difference(-100.0), difference(-1000.0)]);
        assert!((cmos.value - 275.0).abs() < 1e-6 && (system.value + 275.0).abs() < 1e-6);
        assert!((cmos.error - UNKNOWN / 2f64.sqrt()).abs() < 1e-3);
        // A reference for the system clock tells the hardware clock's error too.
        let interval = Interval {
            system: rate(10.0, 0.1),
            ..Default::default()
        };
        let [cmos, system] = solve(&[difference(-20.0), interval]);
        assert!((cmos.value - 30.0).abs() < 1e-6 && (system.value - 10.0).abs() < 1e-6);
        assert!((cmos.error - 0.1).abs() < 1e-4);
    }
}
