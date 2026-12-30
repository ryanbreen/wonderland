//! Times as they are shown.
use bu_time::{Timestamp, Zone};
use std::{
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |passed| passed.as_secs() as i64)
}
fn zone() -> &'static Zone {
    static ZONE: OnceLock<Zone> = OnceLock::new();
    ZONE.get_or_init(|| Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc()))
}
/// A time of this computer's zone, as `2026/12/31`, a mark, and `23:59:59`.
pub fn local(time: i64, between: char) -> String {
    let zone = zone();
    let format = format!("%Y/%m/%d{between}%H:%M:%S");
    Timestamp::new(time, 0).ok().and_then(|t| zone.format(t, &format).ok()).unwrap_or_else(|| time.to_string())
}
/// The next time that --stop-at tells of: `[[Y-]M-]D`, `THH:MM`, or both, or nothing if it says no time. What
/// is left out is what comes next.
pub fn next(text: &str, now: i64) -> Option<i64> {
    let number = |text: &str| text.bytes().all(|b| b.is_ascii_digit()).then(|| text.parse::<i64>().ok()).flatten();
    let two = |text: &str| number(text).filter(|_| text.len() < 3);
    let (day, clock) = match text.split_once('T') {
        Some((day, clock)) => (day, clock),
        None if text.contains(':') => ("", text),
        None => (text, ""),
    };
    let clock = match clock.split_once(':') {
        None if clock.is_empty() => None,
        None => return None,
        Some((hour, minute)) => {
            let hour = if hour.is_empty() { None } else { Some(two(hour)?) };
            Some((hour, two(minute)?))
        }
    };
    if clock.is_some_and(|(hour, minute)| hour.unwrap_or(0) > 23 || minute > 59) {
        return None;
    }
    let mut date = Vec::new();
    for part in day.split(['-', '/']).filter(|_| !day.is_empty()) {
        date.push(number(part)?);
    }
    let zone = zone();
    let stamp = |time: i64| Timestamp::new(time, 0).ok();
    let part = |time: i64, format: &str| stamp(time).and_then(|t| zone.format(t, format).ok()).and_then(|text| text.parse::<i64>().ok());
    let (this_year, this_month, this_hour) = (part(now, "%Y")?, part(now, "%m")?, part(now, "%H")?);
    let (hour, minute) = clock.map_or((Some(0), 0), |(hour, minute)| (hour, minute));
    // The first of the month, and then the day. One that the month has not is in the next one.
    let time = |year: i64, month: i64, day: i64, hour: i64| {
        let first = bu_time::moment::parse(&format!("{year:04}-{month:02}-01 00:00:00"), zone, stamp(now)?)?;
        let start = zone.midnight(first, day - 1).ok()?.seconds();
        Some((start + hour * 3600 + minute * 60, part(start, "%d")? == day))
    };
    let right = |month: i64, day: i64| (1..=12).contains(&month) && (1..=31).contains(&day);
    match date[..] {
        [] if clock.is_none() => None,
        [] => {
            let day = part(now, "%d")?;
            match hour {
                Some(hour) => {
                    let (at, _) = time(this_year, this_month, day, hour)?;
                    Some(if at > now { at } else { time(this_year, this_month, day + 1, hour)?.0 })
                }
                None => {
                    let (at, _) = time(this_year, this_month, day, this_hour)?;
                    Some(if at > now { at } else { at + 3600 })
                }
            }
        }
        [day] => {
            let hour = hour.unwrap_or(0);
            let months = (0..24).map(|n| (this_year + (this_month - 1 + n) / 12, (this_month - 1 + n) % 12 + 1));
            let mut times = months.filter(|_| right(1, day)).filter_map(|(year, month)| time(year, month, day, hour));
            times.find(|(at, exact)| *exact && *at > now).map(|(at, _)| at)
        }
        [month, day] => {
            let mut times = (0..9).filter(|_| right(month, day)).filter_map(|n| time(this_year + n, month, day, hour.unwrap_or(0)));
            times.find(|(at, exact)| *exact && *at > now).map(|(at, _)| at)
        }
        [year, month, day] => {
            let year = if year < 100 { year + 2000 } else { year };
            right(month, day).then(|| time(year.min(9999), month, day, hour.unwrap_or(0))).flatten().map(|(at, _)| at)
        }
        _ => None,
    }
}
/// The time in a line for the log of the system.
pub fn system_stamp() -> String {
    let time = Timestamp::new(now(), 0).ok().and_then(|t| zone().format(t, "%b %e %T").ok());
    time.unwrap_or_default()
}
/// What stands ahead of each line of the log file.
pub fn log_stamp() -> String {
    format!("{} [{}] ", local(now(), ' '), std::process::id())
}

#[cfg(test)]
mod tests {
    use super::{local, next};

    #[test]
    fn a_time_to_stop_is_the_next_one() {
        // A Tuesday, in the zone that the test runs in.
        let zone = super::zone();
        let now = bu_time::moment::parse("2026-12-29 14:30:20", zone, bu_time::Timestamp::new(0, 0).unwrap()).unwrap().seconds();
        let at = |text: &str| next(text, now).map(|time| local(time, ' '));
        for (text, time) in [
            ("23:59", "2026/12/29 23:59:00"),
            ("14:30", "2026/12/30 14:30:00"),
            (":45", "2026/12/29 14:45:00"),
            (":5", "2026/12/29 15:05:00"),
            ("30", "2026/12/30 00:00:00"),
            ("29", "2027/01/29 00:00:00"),
            ("2-29", "2028/02/29 00:00:00"),
            ("30T5:10", "2026/12/30 05:10:00"),
            ("31-1-2", "2031/01/02 00:00:00"),
            ("2030/2/30", "2030/03/02 00:00:00"),
            ("2000-1-1T1:00", "2000/01/01 01:00:00"),
        ] {
            assert_eq!(at(text).as_deref(), Some(time), "{text}");
        }
        for text in ["", "x", "24:00", "1:60", "1:2:3", "2030-1", "2030-13-1", "32", "-1", " 1:00", "2030-01-01T5"] {
            assert_eq!(at(text), None, "{text}");
        }
    }
}
