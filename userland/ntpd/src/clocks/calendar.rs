//! What receivers say of a date, and the time that is meant.

pub(super) const NS: i64 = 1_000_000_000;
const DAY: i64 = 86_400;

#[derive(Clone, Copy)]
pub(super) enum Year {
    Full(i64),
    /// The last two digits. The century is the one that is closest to now.
    Two(i64),
    Unsaid,
}
#[derive(Clone, Copy)]
pub(super) enum Date {
    Day(i64),
    Month(i64, i64),
    Unsaid,
}
/// A time as a receiver gives it, `east` seconds before that of UTC.
#[derive(Clone, Copy)]
pub(super) struct Civil {
    pub year: Year,
    pub date: Date,
    pub time: [i64; 3],
    pub nanos: i64,
    pub east: i64,
}

/// A number of digits alone.
pub(super) fn number(text: &[u8]) -> Option<i64> {
    let good = (1..10).contains(&text.len()) && text.iter().all(u8::is_ascii_digit);
    good.then(|| text.iter().fold(0, |sum, digit| sum * 10 + i64::from(digit - b'0')))
}
/// The numbers of so many digits each, one after the other: hhmmss.
pub(super) fn numbers<const N: usize>(text: &[u8], digits: usize) -> Option<[i64; N]> {
    let mut found = [0; N];
    for (at, value) in found.iter_mut().enumerate() {
        *value = number(text.get(at * digits..(at + 1) * digits)?)?;
    }
    Some(found)
}
/// The three numbers of 12:34:56, of two digits each with one byte between them.
pub(super) fn clock(text: &[u8], between: u8) -> Option<[i64; 3]> {
    let bytes: &[u8; 8] = text.get(..8)?.try_into().ok()?;
    let good = bytes[2] == between && bytes[5] == between;
    let two = |at: usize| number(&bytes[at..at + 2]);
    good.then_some([two(0)?, two(3)?, two(6)?])
}

fn leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}
/// The days from 1970 to the start of a year.
fn start(year: i64) -> i64 {
    let before = year - 1;
    365 * (year - 1970) + before.div_euclid(4) - before.div_euclid(100) + before.div_euclid(400) - 477
}
fn year_of(seconds: i64) -> i64 {
    let day = seconds.div_euclid(DAY);
    let guess = 1970 + day.div_euclid(366);
    (guess..).take_while(|year| start(*year) <= day).last().unwrap_or(guess)
}

impl Civil {
    /// A time of UTC with no part of a second.
    pub fn new(year: Year, date: Date, time: [i64; 3]) -> Self {
        Self { year, date, time, nanos: 0, east: 0 }
    }
    /// The nanoseconds since 1970, where `now` is what this host takes them
    /// for. It only decides what the receiver leaves out.
    pub fn resolve(&self, now: i64) -> Option<i64> {
        let [hour, minute, second] = self.time;
        if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..61).contains(&second) {
            return None;
        }
        let day = hour * 3600 + minute * 60 + second - self.east;
        let now = now.div_euclid(NS);
        let years = match self.year {
            Year::Full(year) => vec![year],
            Year::Two(year) => (-1..=1).map(|c| (year_of(now) / 100 + c) * 100 + year).collect(),
            Year::Unsaid => (-1..=1).map(|more| year_of(now) + more).collect::<Vec<_>>(),
        };
        let days: Vec<i64> = match self.date {
            Date::Unsaid => (-1..=1).map(|more| now.div_euclid(DAY) + more).collect(),
            date => years.into_iter().filter_map(|year| place(year, date)).collect(),
        };
        let found = days.into_iter().map(|start| start * DAY + day).min_by_key(|t| (t - now).abs())?;
        found.checked_mul(NS)?.checked_add(self.nanos)
    }
}
/// The day since 1970, if there is such a one.
fn place(year: i64, date: Date) -> Option<i64> {
    if !(1970..2100).contains(&year) {
        return None;
    }
    let february = if leap(year) { 29 } else { 28 };
    let months = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let day = match date {
        Date::Day(day) if (1..=months.iter().sum()).contains(&day) => day - 1,
        Date::Month(month @ 1..=12, day) if (1..=months[month as usize - 1]).contains(&day) => {
            months[..month as usize - 1].iter().sum::<i64>() + day - 1
        }
        _ => return None,
    };
    Some(start(year) + day)
}

/// The first week of GPS began on January 6 of 1980.
const GPS: i64 = 315_964_800;
/// The seconds in the 1024 weeks after which old receivers count from 0 again.
pub(super) const ERA: i64 = 1024 * 7 * DAY;
/// This program is not older than December of 2026, so a date of GPS before
/// that is one of a receiver whose weeks began again.
const RECENT: i64 = 1_796_083_200;

pub(super) fn unrolled(time: i64) -> i64 {
    let short = (RECENT * NS).saturating_sub(time).max(0);
    let eras = (short + ERA * NS - 1) / (ERA * NS);
    time + eras * ERA * NS
}
/// The time of a week and a number of seconds in it, still in the scale of GPS.
pub(super) fn week(week: i64, seconds: f64) -> Option<i64> {
    let good = (0..8192).contains(&week) && (0.0..604_801.0).contains(&seconds);
    good.then(|| (GPS + week * 7 * DAY) * NS + (seconds * NS as f64) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-31 23:59:58 UTC.
    const NOW: i64 = 1_798_761_598 * NS;

    #[test]
    fn what_a_receiver_leaves_out_is_the_closest_to_now() {
        let of = |year, date, time| Civil::new(year, date, time).resolve(NOW).map(|t| (t - NOW) / NS);
        for (year, date, time, wanted) in [
            (Year::Full(2026), Date::Month(12, 31), [23, 59, 59], Some(1)),
            (Year::Two(26), Date::Day(365), [23, 59, 58], Some(0)),
            (Year::Two(27), Date::Day(1), [0, 0, 0], Some(2)),
            (Year::Unsaid, Date::Day(1), [0, 0, 1], Some(3)),
            (Year::Unsaid, Date::Unsaid, [0, 0, 1], Some(3)),
            (Year::Unsaid, Date::Unsaid, [23, 59, 57], Some(-1)),
            // The second that is added has the time of the one after it.
            (Year::Full(2026), Date::Month(12, 31), [23, 59, 60], Some(2)),
            (Year::Full(2026), Date::Day(366), [0, 0, 0], None),
            (Year::Full(2026), Date::Month(2, 29), [0, 0, 0], None),
            (Year::Full(2026), Date::Month(13, 1), [0, 0, 0], None),
            (Year::Full(2026), Date::Month(1, 1), [24, 0, 0], None),
        ] {
            assert_eq!(of(year, date, time), wanted);
        }
        let leap = Civil::new(Year::Full(2024), Date::Month(2, 29), [12, 0, 0]);
        assert_eq!(leap.resolve(NOW), Some(1_709_208_000 * NS));
        let day = Civil::new(Year::Full(2024), Date::Day(60), [13, 0, 0]);
        assert_eq!(Civil { east: 3600, ..day }.resolve(NOW), Some(1_709_208_000 * NS));
        assert_eq!(Civil::new(Year::Full(1970), Date::Day(1), [0; 3]).resolve(NOW), Some(0));
    }

    #[test]
    fn weeks_that_began_again() {
        assert_eq!(unrolled(NOW), NOW);
        for eras in 1..3 {
            assert_eq!(unrolled(NOW - eras * ERA * NS), NOW);
        }
        assert_eq!(week(0, 1.5), Some(GPS * NS + 3 * NS / 2));
        assert_eq!((week(-1, 0.0), week(0, f64::NAN)), (None, None));
    }
}
