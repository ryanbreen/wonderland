//! Times and lengths of time in microseconds, and the fields of a hardware clock.
use bu_sys::klog::RtcTime;
use bu_time::{Timestamp, Zone};

const MICROS: i64 = 1_000_000;

/// Whole seconds, rounded down, and the microseconds after them, from 0 to 999999.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct Moment {
    pub sec: i64,
    pub micro: i64,
}

impl Moment {
    pub fn new(sec: i64, micro: i64) -> Self {
        Self {
            sec: sec.saturating_add(micro.div_euclid(MICROS)),
            micro: micro.rem_euclid(MICROS),
        }
    }
    pub fn seconds(sec: i64) -> Self {
        Self { sec, micro: 0 }
    }
    /// A length of time that a calculation gave, which `as` keeps in the range.
    pub fn length(seconds: f64) -> Self {
        let whole = seconds.floor();
        Self::new(whole as i64, ((seconds - whole) * 1e6) as i64)
    }
    pub fn as_seconds(self) -> f64 {
        self.sec as f64 + self.micro as f64 / 1e6
    }
    pub fn plus(self, seconds: f64) -> Self {
        let micro = self.micro + (seconds.fract() * 1e6) as i64;
        Self::new(self.sec.saturating_add(seconds as i64), micro)
    }
    pub fn and(self, length: Self) -> Self {
        Self::new(
            self.sec.saturating_add(length.sec),
            self.micro + length.micro,
        )
    }
    /// The seconds from `earlier` to this one.
    pub fn since(self, earlier: Self) -> f64 {
        self.sec.saturating_sub(earlier.sec) as f64 + (self.micro - earlier.micro) as f64 / 1e6
    }
}

impl std::fmt::Display for Moment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{:06}", self.sec, self.micro)
    }
}

/// The days from 1970-01-01 to one of the Gregorian calendar, whose month counts from 0.
pub fn days(year: i64, month: i64, day: i64) -> i64 {
    let (year, month) = (year + month.div_euclid(12), month.rem_euclid(12));
    // Years start in March, so that the day a leap year adds comes last.
    let year = if month < 2 { year - 1 } else { year };
    let start = (153 * ((month + 10) % 12) + 2) / 5;
    let leaps = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    // 719469 days are from 0000-03-01 to 1970-01-01, counted from a first day of 1.
    year * 365 + leaps + start + day - 719_469
}

/// The time that the fields of a clock in `zone` say. Fields out of range carry over,
/// as in mktime(3).
pub fn told(zone: &Zone, fields: &RtcTime) -> Option<i64> {
    zone.told(wall(fields), None, &mut 0).ok()
}

/// The seconds to a wall clock's time from the start of 1970 on it.
pub fn wall(fields: &RtcTime) -> i64 {
    let [second, minute, hour, day, month, year, ..] = fields.map(i64::from);
    days(year + 1900, month, day) * 86400 + hour * 3600 + minute * 60 + second
}

/// The fields for a clock in `zone` (localtime(3)).
pub fn fields(zone: &Zone, time: i64) -> Option<RtcTime> {
    let stamp = Timestamp::new(time, 0).ok()?;
    let text = zone.format(stamp, "%S %M %H %d %m %Y %w %j").ok()?;
    let mut fields = [0; 9];
    for (field, part) in fields.iter_mut().zip(text.split_whitespace()) {
        *field = part.parse().ok()?;
    }
    fields[4] -= 1;
    fields[5] -= 1900;
    fields[7] -= 1;
    Some(fields)
}
