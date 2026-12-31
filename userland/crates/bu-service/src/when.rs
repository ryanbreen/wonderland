//! The times that --since and --until take, as systemd.time(7) describes them. What it leaves open
//! is as `systemd-analyze timestamp` of systemd 257 answers.
use bu_time::{Timestamp, Zone};

const SECOND: i64 = 1_000_000;
const DAY: i64 = 86_400 * SECOND;

/// The microseconds since 1970 that a text means, where it is `now`.
pub fn parse(text: &str, zone: &Zone, now: i64) -> Option<i64> {
    if let Some(number) = text.strip_prefix('@') {
        return amount(number, SECOND).filter(|_| !number.is_empty());
    }
    match text {
        "now" => return Some(now),
        "today" => return midnight(zone, now, 0),
        "yesterday" => return midnight(zone, now, -1),
        "tomorrow" => return midnight(zone, now, 1),
        _ => {}
    }
    if let Some(length) = text.strip_prefix('-').or_else(|| text.strip_suffix(" ago")) {
        return now.checked_sub(span(length)?);
    }
    if let Some(length) = text
        .strip_prefix('+')
        .or_else(|| text.strip_suffix(" left"))
    {
        return now.checked_add(span(length)?);
    }
    absolute(text, zone, now)
}

fn midnight(zone: &Zone, now: i64, days: i64) -> Option<i64> {
    let now = Timestamp::new(now.div_euclid(SECOND), 0).ok()?;
    Some(zone.midnight(now, days).ok()?.seconds() * SECOND)
}

/// A number with a fraction, of so many microseconds each.
fn amount(text: &str, unit: i64) -> Option<i64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    if text.is_empty() || text == "." || !digits(whole) || !digits(fraction) {
        return None;
    }
    let whole = if whole.is_empty() {
        0
    } else {
        whole.parse::<i64>().ok()?
    };
    let part = format!("0.{fraction}0").parse::<f64>().ok()? * unit as f64;
    whole.checked_mul(unit)?.checked_add(part.round() as i64)
}

/// A length of time like `5min`, `1h 30m`, `1.5 days`, or `90`, which are seconds.
pub fn span(text: &str) -> Option<i64> {
    const UNITS: &[(&[&str], i64)] = &[
        (&["us", "usec", "\u{b5}s", "\u{3bc}s"], 1),
        (&["ms", "msec"], 1000),
        (&["", "s", "sec", "second", "seconds"], SECOND),
        (&["m", "min", "minute", "minutes"], 60 * SECOND),
        (&["h", "hr", "hour", "hours"], 3600 * SECOND),
        (&["d", "day", "days"], DAY),
        (&["w", "week", "weeks"], 7 * DAY),
        (&["M", "month", "months"], 2_629_800 * SECOND),
        (&["y", "year", "years"], 31_557_600 * SECOND),
    ];
    let mut rest = text.trim();
    let mut sum: i64 = 0;
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let end = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(rest.len());
        let (number, after) = rest.split_at(end);
        let after = after.trim_start();
        let end = after
            .find(|c: char| !c.is_alphabetic())
            .unwrap_or(after.len());
        let (name, after) = after.split_at(end);
        let unit = UNITS.iter().find(|(names, _)| names.contains(&name))?.1;
        sum = sum.checked_add(amount(number, unit)?)?;
        rest = after.trim_start();
    }
    Some(sum)
}

fn number(text: &str, digits: std::ops::RangeInclusive<usize>) -> Option<i64> {
    let good = digits.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
    text.parse().ok().filter(|_| good)
}

/// 14:05, or 14:05:30.25, in microseconds since midnight.
fn clock(text: &str) -> Option<i64> {
    let mut parts = text.splitn(3, ':');
    let hour = number(parts.next()?, 1..=2).filter(|&n| n < 24)?;
    let minute = number(parts.next()?, 1..=2).filter(|&n| n < 60)?;
    let seconds = match parts.next() {
        Some(seconds) => {
            let whole = seconds.split('.').next()?;
            number(whole, 1..=2).filter(|&n| n <= 60)?;
            amount(seconds, SECOND)?
        }
        None => 0,
    };
    Some((hour * 60 + minute) * 60 * SECOND + seconds)
}

/// 2026-12-30, in days since 1970.
fn date(text: &str) -> Option<i64> {
    let mut parts = text.splitn(3, '-');
    let year = parts.next()?;
    let year = match number(year, 2..=4)? {
        short if year.len() == 2 => short + if short < 69 { 2000 } else { 1900 },
        long => long,
    };
    let month = number(parts.next()?, 1..=2).filter(|n| (1..=12).contains(n))?;
    let day = number(parts.next()?, 1..=2).filter(|n| (1..=31).contains(n))?;
    // Years that begin in March have their leap day last.
    let year = year - i64::from(month < 3);
    let days = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    Some(365 * year + year / 4 - year / 100 + year / 400 + days - 719_468)
}

/// A zone at the end of a time: UTC, Z, an offset, or a name of the time zone database.
fn place(text: &str) -> Option<(&str, Zone)> {
    if let Some(rest) = text.strip_suffix('Z') {
        return Some((rest, Zone::utc()));
    }
    let offset = |sign: &str, digits: &str| {
        let (hours, minutes) = digits
            .split_once(':')
            .or_else(|| digits.split_at_checked(2))?;
        let (hours, minutes) = (
            number(hours, 2..=2)?,
            number(minutes, 0..=2).or(Some(0).filter(|_| minutes.is_empty()))?,
        );
        // A zone of POSIX counts to the west.
        let west = if sign == "+" { "-" } else { "+" };
        Zone::posix(&format!("<XXX>{west}{hours}:{minutes:02}")).ok()
    };
    // The date has hyphens as well, so an offset without a blank is one after a time.
    let from = text.find(':').unwrap_or(text.len());
    if let Some(at) = text[from..].find(['+', '-']).map(|at| at + from) {
        let zone = offset(&text[at..=at], &text[at + 1..])?;
        return Some((text[..at].trim_end(), zone));
    }
    let (rest, name) = text.rsplit_once(' ')?;
    if name == "UTC" {
        return Some((rest, Zone::utc()));
    }
    let good = |c: char| c.is_ascii_alphanumeric() || "/_+-".contains(c);
    let named = name.starts_with(|c: char| c.is_ascii_uppercase()) && name.chars().all(good);
    let data = std::fs::read(format!("/usr/share/zoneinfo/{name}"))
        .ok()
        .filter(|_| named)?;
    Some((rest, Zone::tzif(&data).ok()?))
}

fn absolute(text: &str, local: &Zone, now: i64) -> Option<i64> {
    const DAYS: [&str; 7] = [
        "thursday",
        "friday",
        "saturday",
        "sunday",
        "monday",
        "tuesday",
        "wednesday",
    ];
    let (text, zone) = match place(text) {
        Some((rest, zone)) => (rest, Some(zone)),
        None => (text, None),
    };
    let zone = zone.as_ref().unwrap_or(local);
    let words: Vec<_> = text.split(' ').collect();
    let (weekday, words) = match &words[..] {
        [first, rest @ ..] if first.starts_with(|c: char| c.is_ascii_alphabetic()) => {
            let first = first.to_ascii_lowercase();
            let day = DAYS
                .iter()
                .position(|day| *day == first || (first.len() == 3 && day.starts_with(&first)))?;
            (Some(day as i64), rest)
        }
        words => (None, words),
    };
    let (day, time) = match words {
        [time] if time.contains(':') && !time.contains('T') => (None, clock(time)?),
        [day] => match day.split_once('T') {
            Some((day, time)) => (Some(date(day)?), clock(time)?),
            None => (Some(date(day)?), 0),
        },
        [day, time] => (Some(date(day)?), clock(time)?),
        _ => return None,
    };
    let day = match day {
        Some(day) => day,
        None => {
            let now = Timestamp::new(now.div_euclid(SECOND), 0).ok()?;
            date(&zone.format(now, "%Y-%m-%d").ok()?)?
        }
    };
    if weekday.is_some_and(|weekday| weekday != day.rem_euclid(7)) {
        return None;
    }
    let wall = day * 86_400 + time.div_euclid(SECOND);
    Some(zone.told(wall, None, &mut 0).ok()? * SECOND + time.rem_euclid(SECOND))
}

#[test]
fn times_are_those_of_systemd_analyze() {
    let zone = Zone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
    // 2026-12-30 00:20:00 UTC, 19:20:00 on the day before in New York.
    let now = 1_798_590_000 * SECOND;
    let at = |text| parse(text, &zone, now).map(|at| at as f64 / SECOND as f64);
    for (text, seconds) in [
        ("now", 1_798_590_000.),
        ("@1798590006.25", 1_798_590_006.25),
        ("today", 1_798_520_400.),
        ("yesterday", 1_798_434_000.),
        ("tomorrow", 1_798_606_800.),
        ("-5", 1_798_589_995.),
        ("5min ago", 1_798_589_700.),
        ("1h left", 1_798_593_600.),
        ("+1h", 1_798_593_600.),
        ("-1h30m", 1_798_584_600.),
        ("-1.5h", 1_798_584_600.),
        ("-1 day", 1_798_503_600.),
        ("-1M", 1_795_960_200.),
        ("2026-12-29", 1_798_520_400.),
        ("26-12-29 19:20", 1_798_590_000.),
        ("2026-12-29T19:20:00", 1_798_590_000.),
        ("2026-12-30T00:20:00Z", 1_798_590_000.),
        ("2026-12-30 00:20:00 UTC", 1_798_590_000.),
        ("2026-12-30T01:20:00+01:00", 1_798_590_000.),
        ("2026-12-30 01:20:00 +0100", 1_798_590_000.),
        ("Tue 2026-12-29 19:20:00.5", 1_798_590_000.5),
        ("2026-02-30 12:00", 1_772_470_800.),
        ("19:20", 1_798_590_000.),
        ("2026-07-01 12:00", 1_782_921_600.),
    ] {
        assert_eq!(at(text), Some(seconds), "{text}");
    }
    for text in [
        "Wed 2026-12-29",
        "today 10:00",
        "+1h -5min",
        "1h",
        "10",
        "20261229",
        "NOW",
        "Yesterday",
        " now",
        "25:00",
        "10:60",
        "2026-13-01",
        "T10",
        "noon",
        "Dec 29",
        "2026/12/29",
        "",
        "-",
        "@",
        "-1 fortnight",
        "2026-12-29 10:00 ../x",
    ] {
        assert_eq!(at(text), None, "{text}");
    }
}
