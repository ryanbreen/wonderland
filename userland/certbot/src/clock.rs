//! Times, all of them in UTC.
use bu_http::date::days;
use bu_time::{Timestamp, Zone};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Seconds since 1970.
pub fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_secs() as i64)
}
pub fn format(time: i64, form: &str) -> String {
    let text = Timestamp::new(time, 0).and_then(|time| Zone::utc().format(time, form));
    text.unwrap_or_default()
}
/// A date with a time as RFC 3339 has it, such as 2026-12-26T21:21:12Z.
pub fn parse(text: &str) -> Option<i64> {
    let text = text.trim();
    let digits = |from: usize, to: usize| -> Option<i64> {
        let part = text.get(from..to)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let sign = |at: usize, c: &[char]| text.get(at..at + 1).is_some_and(|own| own.starts_with(c));
    if !(sign(4, &['-']) && sign(7, &['-']) && sign(10, &['T', 't', ' ']) && sign(13, &[':'])) {
        return None;
    }
    let (month, day) = (digits(5, 7)?, digits(8, 10)?);
    let (hour, minute, second) = (digits(11, 13)?, digits(14, 16)?, digits(17, 19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let time = days(digits(0, 4)?, month, day) * 86400 + hour * 3600 + minute * 60 + second;
    let mut zone = text.get(19..)?;
    if let Some(part) = zone.strip_prefix('.') {
        zone = part.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    if zone.eq_ignore_ascii_case("z") {
        return Some(time);
    }
    let (sign, rest) = (zone.chars().next()?, zone.get(1..)?);
    let (hours, minutes) = rest.split_once(':')?;
    let part = |text: &str, end: i64| {
        let digits = text.len() == 2 && text.bytes().all(|b| b.is_ascii_digit());
        let number = text.parse::<i64>().ok().filter(|_| digits)?;
        (number < end).then_some(number)
    };
    let east = part(hours, 24)? * 3600 + part(minutes, 60)? * 60;
    match sign {
        '+' => Some(time - east),
        '-' => Some(time + east),
        _ => None,
    }
}
/// A length of time in words, such as "3 hours".
pub fn length(time: Duration) -> String {
    let seconds = time.as_secs();
    let (count, unit) = match seconds {
        0..=119 => (seconds, "second"),
        120..=7199 => (seconds.div_ceil(60), "minute"),
        7200..=172_799 => (seconds.div_ceil(3600), "hour"),
        _ => (seconds.div_ceil(86400), "day"),
    };
    let many = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{many}")
}
/// The time after another one by words such as "30 days", "8 weeks", or "1 month", which can
/// follow one another. None for anything else.
pub fn after(time: i64, text: &str) -> Option<i64> {
    let text = text.replace(',', " ");
    let mut words = text.split_whitespace().peekable();
    let (mut total, mut months) = (0i64, 0i64);
    words.peek()?;
    while let Some(word) = words.next() {
        let digits = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        let count: i64 = digits.parse().ok()?;
        let unit = match &word[digits.len()..] {
            "" => words.next()?,
            unit => unit,
        };
        let unit = unit.to_ascii_lowercase();
        let size = match unit
            .strip_suffix('s')
            .filter(|unit| unit.len() > 1)
            .unwrap_or(&unit)
        {
            "second" | "sec" => 1,
            "minute" | "min" => 60,
            "h" | "hour" | "hr" => 3600,
            "d" | "day" => 86400,
            "w" | "week" => 7 * 86400,
            "month" | "y" | "year" => {
                let size = if unit.starts_with('m') { 1 } else { 12 };
                months = months.checked_add(count.checked_mul(size)?)?;
                continue;
            }
            _ => return None,
        };
        total = total.checked_add(count.checked_mul(size)?)?;
    }
    // The same day some months later, or the last day of a shorter month.
    let part = |form: &str| format(time, form).parse::<i64>().ok();
    let months = months.checked_add(part("%Y")? * 12 + part("%m")? - 1)?;
    let first = |months: i64| days(months.div_euclid(12), months.rem_euclid(12) + 1, 1);
    let day = part("%d")?.min(first(months + 1) - first(months));
    let start = (first(months) + day - 1) * 86400 + time.rem_euclid(86400);
    start.checked_add(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_of_rfc_3339() {
        assert_eq!(parse("1970-01-02T00:00:01Z"), Some(86401));
        assert_eq!(
            parse("2025-01-02T04:00:00.123+01:30"),
            parse("2025-01-02T02:30:00Z")
        );
        assert_eq!(
            parse("2025-01-02T04:00:00-01:00"),
            parse("2025-01-02T05:00:00Z")
        );
        for bad in [
            "",
            "2025-01-02",
            "2025-13-02T04:00:00Z",
            "2025-01-02T04:00:00",
            "2025-01-02T04:00:00é",
            "2025-01-02T04:00:00+9999999999999999:00",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
    #[test]
    fn spans() {
        for (text, days) in [
            ("30 days", 30),
            ("8 weeks", 56),
            ("1 month", 31),
            ("2 months", 59),
            ("1 year 1 day", 366),
            ("30d", 30),
            ("48 hours", 2),
        ] {
            let start = parse("2026-12-31T01:02:03Z").unwrap();
            assert_eq!(after(start, text), Some(start + days * 86400), "{text}");
        }
        for bad in ["", "30", "soon", "days 3", "3 moons"] {
            assert_eq!(after(0, bad), None, "{bad}");
        }
    }
}
