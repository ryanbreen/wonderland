//! hwclock(8), "The Adjtime File" and "The Adjust Function".
//!
//! The first line has the drift in seconds per day that a correction adds, the time of
//! the last correction, and seconds that it left out, which are 0 today. The second has the
//! time of the last calibration, and the third the scale of the clock.
use crate::{
    moment::Moment,
    number::{integer, leading},
};

const DAY: f64 = 86400.0;
/// A greater drift, in seconds per day, comes from a broken clock or a wrong file.
pub const MOST: f64 = 2145.0;
/// hwclock(8): a calibration takes at least four hours.
const SHORTEST: f64 = 4.0 * 3600.0;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Scale {
    #[default]
    Utc,
    Local,
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Adj {
    pub drift: f64,
    pub adjusted: i64,
    pub left: f64,
    pub calibrated: i64,
    pub scale: Scale,
}

/// The number, integer, and number of the first line, as far as they are there.
fn first(line: &str) -> (f64, i64, Option<f64>) {
    let Some((drift, at)) = leading(line) else {
        return (0.0, 0, None);
    };
    let Some((adjusted, end)) = integer(&line[at..]) else {
        return (drift, 0, None);
    };
    (
        drift,
        adjusted,
        leading(&line[at + end..]).map(|(left, _)| left),
    )
}

impl Adj {
    /// The file's data, and the warnings about what it lacks.
    pub fn parse(data: &[u8]) -> (Self, Vec<String>) {
        let data = String::from_utf8_lossy(data);
        let mut lines = data.split_inclusive('\n');
        let mut warnings = Vec::new();
        let mut unread = |line: &str| {
            warnings.push(format!(
                "Warning: unrecognized line in adjtime file: {line}"
            ))
        };
        let line = lines.next().unwrap_or("");
        let (drift, adjusted, left) = first(line);
        if left.is_none() {
            unread(line);
        }
        let line = lines.next().unwrap_or("");
        let calibrated = integer(line).map(|(seconds, _)| seconds);
        if calibrated.is_none() {
            unread(line);
        }
        let scale = match lines.next() {
            Some("UTC\n") => Scale::Utc,
            Some("LOCAL\n") => Scale::Local,
            None => Scale::Unknown,
            Some(_) => {
                warnings.push(
                    "Warning: unrecognized third line in adjtime file\n\
                     (Expected: `UTC' or `LOCAL' or nothing.)"
                        .into(),
                );
                Scale::Unknown
            }
        };
        let adj = Self {
            drift,
            // The time in a line that was cut short may be cut short too. The reference
            // believes it, and corrects the drift of 55 years.
            adjusted: if left.is_some() { adjusted } else { 0 },
            left: left.unwrap_or(0.0),
            calibrated: calibrated.unwrap_or(0),
            scale,
        };
        (adj, warnings)
    }

    pub fn text(&self) -> String {
        let scale = if self.scale == Scale::Local {
            "LOCAL"
        } else {
            "UTC"
        };
        let Self {
            drift,
            adjusted,
            calibrated,
            ..
        } = self;
        format!("{drift:.6} {adjusted} 0.000000\n{calibrated}\n{scale}\n")
    }

    /// What the clock has lost since the last correction, when it shows `time`.
    pub fn lost(&self, time: i64) -> Moment {
        let days = time.saturating_sub(self.adjusted) as f64 / DAY;
        Moment::length(self.drift * days + self.left)
    }

    /// Learn the drift from the difference of the time and the corrected clock, and say
    /// what came of it.
    pub fn calibrate(&mut self, now: Moment, clock: Moment) -> String {
        if self.calibrated == 0 {
            return "Not adjusting drift factor because last calibration time is zero,\n\
                    so history is bad and calibration startover is necessary."
                .into();
        }
        let elapsed = now.since(Moment::seconds(self.calibrated));
        if elapsed < SHORTEST {
            return "Not adjusting drift factor because it has been less than four hours \
                    since the last calibration."
                .into();
        }
        // Without the time of a correction, the clock was compared uncorrected.
        let old = if self.adjusted == 0 { 0.0 } else { self.drift };
        let wrong = now.since(clock);
        let more = wrong / (elapsed / DAY);
        self.drift = old + more;
        if self.drift.abs() > MOST {
            let text = format!(
                "Clock drift factor was calculated as {:.6} seconds/day.\n\
                 It is far too much. Resetting to zero.",
                self.drift
            );
            self.drift = 0.0;
            return text;
        }
        format!(
            "Clock drifted {wrong:.6} seconds in the past {elapsed:.6} seconds\n\
             in spite of a drift factor of {old:.6} seconds/day.\n\
             Adjusting drift factor by {more:.6} seconds/day"
        )
    }
}
