//! The times that the options of util-linux's programs take, as last(1) lists them.
//! Lengths of time have the units of systemd.time(7).
use crate::{Timestamp, Zone};

const DAY: f64 = 86400.0;
const UNITS: &[(&str, f64)] = &[
    ("us usec", 1e-6),
    ("ms msec", 1e-3),
    ("s sec second seconds", 1.0),
    ("m min minute minutes", 60.0),
    ("h hr hour hours", 3600.0),
    ("d day days", DAY),
    ("w week weeks", 7.0 * DAY),
    ("month months", 30.44 * DAY),
    ("y year years", 365.25 * DAY),
];

/// One or more numbers with a unit each, as in 1h 30min, in nanoseconds.
fn length(text: &str) -> Option<i128> {
    let mut rest = text.trim_start();
    let mut sum = 0.0;
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.')?;
        let (number, tail) = rest.split_at(end);
        let tail = tail.trim_start();
        let end = tail.find(|c: char| !c.is_ascii_alphabetic());
        let (unit, tail) = tail.split_at(end.unwrap_or(tail.len()));
        let known = |(names, _): &&(&str, f64)| names.split(' ').any(|name| name == unit);
        sum += number.parse::<f64>().ok()? * UNITS.iter().find(known)?.1;
        rest = tail.trim_start();
    }
    // Far more than any log holds, and far less than a time can be.
    (sum < 1e15).then_some((sum * 1e6).round() as i128 * 1000)
}

/// Numbers of one or two digits. The first may have more.
fn numbers<const N: usize>(text: &str, by: char, first: usize) -> Option<[&str; N]> {
    let parts: Vec<_> = text.split(by).collect();
    let good = |(i, part): (usize, &&str)| {
        let most = if i == 0 { first } else { 2 };
        (1..=most).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit())
    };
    let good = parts.iter().enumerate().all(good);
    good.then(|| parts.try_into().ok()).flatten()
}

fn clock(text: &str) -> Option<String> {
    let [hour, minute, second] = numbers(text, ':', 2)
        .or_else(|| numbers(text, ':', 2).map(|[hour, minute]: [&str; 2]| [hour, minute, "0"]))?;
    Some(format!("{hour:0>2}{minute:0>2}.{second:0>2}"))
}

fn date(text: &str) -> Option<String> {
    let [year, month, day] = numbers(text, '-', 4)?;
    matches!(year.len(), 2 | 4).then(|| format!("{year}{month:0>2}{day:0>2}"))
}

/// A date, a time, or both, in the form of touch -t.
fn calendar(text: &str, today: &str) -> Option<String> {
    if text.len() == 14 && text.bytes().all(|b| b.is_ascii_digit()) {
        return Some(format!("{}.{}", &text[..12], &text[12..]));
    }
    if let Some((day, time)) = text.split_once('T') {
        numbers::<3>(time, ':', 2)?;
        return Some(date(day)? + &clock(time)?);
    }
    let mut words = text.split_ascii_whitespace();
    let first = words.next()?;
    let second = words.next();
    let whole = match (date(first), second) {
        (Some(day), Some(time)) => day + &clock(time)?,
        (Some(day), None) => day + "0000.00",
        (None, None) => today.to_owned() + &clock(first)?,
        (None, Some(_)) => return None,
    };
    words.next().is_none().then_some(whole)
}

/// The time that the text says.
pub fn parse(text: &str, zone: &Zone, now: Timestamp) -> Option<Timestamp> {
    let days = match text {
        "now" => return Some(now),
        "today" => Some(0),
        "yesterday" => Some(-1),
        "tomorrow" => Some(1),
        _ => None,
    };
    if let Some(days) = days {
        return zone.midnight(now, days).ok();
    }
    if let Some(ahead) = text.strip_prefix('+') {
        return Timestamp::from_nanos(now.nanos() + length(ahead)?).ok();
    }
    if let Some(back) = text.strip_prefix('-').or_else(|| text.strip_suffix(" ago")) {
        return Timestamp::from_nanos(now.nanos() - length(back)?).ok();
    }
    // A day of the week in front has to be that of the date.
    let format = |t, what| zone.format(t, what).ok();
    let (name, rest) = text.split_once(' ').unwrap_or((text, ""));
    let weekday = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphabetic());
    let rest = if weekday { rest } else { text };
    let time = calendar(rest, &format(now, "%Y%m%d")?)?;
    let time = zone.parse_numeric(&time, now, true).ok()?;
    let is = |what| format(time, what).is_some_and(|day| day.eq_ignore_ascii_case(name));
    (!weekday || is("%a") || is("%A")).then_some(time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read() {
        // Wednesday, 10 January 2024, 15:30:05 in New York.
        let zone = Zone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        let now = Timestamp::new(1_704_918_605, 123_456_000).unwrap();
        let at = |text: &str| parse(text, &zone, now).map(|t| t.seconds() - now.seconds());
        assert_eq!(at("now"), Some(0));
        let midnight = -(15 * 3600 + 30 * 60 + 5);
        for (text, want) in [
            ("today", midnight),
            ("yesterday", midnight - 86400),
            ("tomorrow", midnight + 86400),
            ("12:30", midnight + 45000),
            ("12:30:01", midnight + 45001),
            ("2024-01-10", midnight),
            ("24-1-10 0:01", midnight + 60),
            ("2024-01-10 01:00:05", midnight + 3605),
            ("2024-01-10T01:00:05", midnight + 3605),
            ("20240110010005", midnight + 3605),
            ("Wed 2024-01-10", midnight),
            ("wednesday 01:00", midnight + 3600),
            ("+5min", 300),
            ("-5days", -432_000),
            ("-1h 30min", -5400),
            ("1.5h ago", -5400),
            ("20240110153000", -5),
        ] {
            assert_eq!(at(text), Some(want), "{text}");
        }
        // A length keeps the fraction of the present second.
        let nanos = |text| parse(text, &zone, now).unwrap().nanoseconds();
        assert_eq!((nanos("-1h"), nanos("-250ms"), nanos("today")), (123_456_000, 873_456_000, 0));
        for text in [
            "",
            "-",
            "+",
            "ago",
            "5",
            "-5",
            "1h",
            "+1h ago",
            "-1H",
            "-1h -5min",
            "Thu 2024-01-10",
            "Wed",
            "today 12:00",
            " now",
            "@5",
            "24:00",
            "00:60",
            "2024-13-01",
            "2024-01-10 12",
            "2024-01-10T12:00",
            "2024-01-10 12:00Z",
            "2024-01-10 12:00 x",
            "2024-01-1a",
            "202-01-01",
            "2020",
            "Dec 25",
            "12/25/2026",
        ] {
            assert_eq!(at(text), None, "{text}");
        }
    }
}
