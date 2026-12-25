//! The times that --date takes, as hwclock(8) lists them, less what black-box runs of
//! the reference refuse.
use crate::moment::days;
use bu_time::{Timestamp, Zone};

const DAY: i64 = 86400;
/// The units of a length, in microseconds.
const UNITS: &[(&str, f64)] = &[
    ("us usec", 1.0),
    ("ms msec", 1e3),
    ("s sec second seconds", 1e6),
    ("m min minute minutes", 60e6),
    ("h hr hour hours", 3600e6),
    ("d day days", 86400e6),
    ("w week weeks", 7.0 * 86400e6),
    // A twelfth of a year.
    ("month months", 2_629_800e6),
    ("y year years", 31_557_600e6),
];
/// What strptime(3) would take for each form of a date and time. The first that fits
/// the whole text counts.
const FORMS: &[&str] = &[
    "y-m-d H:M:S",
    "Y-m-d H:M:S",
    "y-m-dTH:M:S",
    "Y-m-dTH:M:S",
    "y-m-d H:M",
    "Y-m-d H:M",
    "y-m-d",
    "Y-m-d",
    "H:M:S",
    "H:M",
    "YmdHMS",
];

fn blanks(text: &str) -> &str {
    text.trim_start_matches([' ', '\t', '\n', '\r'])
}

fn digits(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

/// What follows a fraction, if there is one.
fn after_fraction(text: &str) -> &str {
    let fraction = text.strip_prefix(['.', ',']);
    fraction.map_or(text, |fraction| &fraction[digits(fraction)..])
}

/// One or more numbers with a unit each, as in 1h 30min, in microseconds.
fn length(text: &str) -> Option<i128> {
    let mut rest = blanks(text);
    let mut sum = 0.0;
    loop {
        let number = rest.strip_prefix('+').unwrap_or(rest);
        let mut end = digits(number);
        if number[end..].starts_with('.') {
            let fraction = digits(&number[end + 1..]);
            end = (fraction > 0).then_some(end + 1 + fraction)?;
        }
        let (number, tail) = number.split_at(end);
        let tail = blanks(tail);
        let end = tail.find(|c: char| !c.is_ascii_alphabetic());
        let (unit, tail) = tail.split_at(end.unwrap_or(tail.len()));
        let known = |(names, _): &&(&str, f64)| names.split(' ').any(|name| name == unit);
        sum += number.parse::<f64>().ok()? * UNITS.iter().find(known)?.1;
        rest = blanks(tail);
        if rest.is_empty() {
            return Some(sum.round() as i128);
        }
    }
}

/// The seconds of the wall clock that a text of this form says.
fn scan(form: &str, text: &str, today: i64) -> Option<i64> {
    let (mut year, mut month, mut date, mut time) = (None, 0, 0, 0);
    let mut rest = text;
    for c in form.chars() {
        if c == ' ' {
            rest = blanks(rest);
            continue;
        }
        let (most, range) = match c {
            'Y' => (4, 0..=9999),
            'y' => (2, 0..=99),
            'm' => (2, 1..=12),
            // Of a shorter month, the days that it lacks are the first of the next.
            'd' => (2, 1..=31),
            'H' => (2, 0..=23),
            'M' => (2, 0..=59),
            'S' => (2, 0..=61),
            _ => {
                rest = rest.strip_prefix(c)?;
                continue;
            }
        };
        rest = rest.trim_start_matches(' ');
        let (number, tail) = rest.split_at(digits(rest).min(most));
        let value = number.parse().ok().filter(|value| range.contains(value))?;
        rest = tail;
        match c {
            'Y' => year = Some(value),
            'y' => year = Some(value + if value < 69 { 2000 } else { 1900 }),
            'm' => month = value - 1,
            'd' => date = value,
            'H' => time += value * 3600,
            'M' => time += value * 60,
            _ => time += value,
        }
    }
    // Seconds may have a fraction, which is dropped.
    if form.ends_with('S') {
        rest = after_fraction(rest);
    }
    let day = year.map_or(today, |year| days(year, month, date));
    rest.is_empty().then_some(day * DAY + time)
}

/// The time that the text says, in seconds.
pub fn parse(text: &str, zone: &Zone, now: i64) -> Option<i64> {
    let at = Timestamp::new(now, 0).ok()?;
    let start = match text {
        "now" => return Some(now),
        "today" => Some(0),
        "yesterday" => Some(-1),
        "tomorrow" => Some(1),
        _ => None,
    };
    if let Some(day) = start {
        return zone.midnight(at, day).ok().map(Timestamp::seconds);
    }
    let known = |t: i64| Timestamp::new(t, 0).ok().map(Timestamp::seconds);
    if let Some(seconds) = text.strip_prefix('@') {
        let seconds = blanks(seconds);
        let sign = usize::from(seconds.starts_with(['+', '-']));
        let (seconds, rest) = seconds.split_at(sign + digits(&seconds[sign..]));
        return known(
            seconds
                .parse()
                .ok()
                .filter(|_| after_fraction(rest).is_empty())?,
        );
    }
    let later = |micros: i128| {
        let seconds = (i128::from(now) * 1_000_000 + micros).div_euclid(1_000_000);
        known(seconds.try_into().ok()?)
    };
    if let Some(ahead) = text.strip_prefix('+') {
        return later(length(ahead)?);
    }
    if let Some(back) = text.strip_prefix('-').or_else(|| text.strip_suffix(" ago")) {
        return later(-length(back)?);
    }
    // A day of the week in front has to be that of the date.
    let name = text.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (name, rest) = text.split_at(name);
    if !name.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let rest = blanks(rest);
    let wall = zone.format(at, "%Y-%m-%d").ok()?;
    let today = scan("Y-m-d", &wall, 0).unwrap_or(0) / DAY;
    let wall = FORMS.iter().find_map(|form| scan(form, rest, today))?;
    let time = known(zone.told(wall, None, &mut 0).ok()?)?;
    let stamp = Timestamp::new(time, 0).ok()?;
    let is = |what| {
        let day = zone.format(stamp, what);
        day.is_ok_and(|day| day.eq_ignore_ascii_case(name))
    };
    (name.is_empty() || is("%a") || is("%A")).then_some(time)
}
