//! Dates: seconds since 1970, and the arrays that `gmtime` makes from them.
use crate::operate::{fail, Result};
use crate::value::Value;
use bu_time::{Timestamp, Zone};
use std::cell::OnceCell;

const DAY: i64 = 86400;

/// The days since 1970 of a date, whose month begins with 0. Months and days that a calendar
/// does not have go on in the next ones.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let (year, month) = (year + month.div_euclid(12), month.rem_euclid(12));
    // Years that begin in March have their leap day at their end.
    let (year, month) = if month < 2 { (year - 1, month + 10) } else { (year, month - 2) };
    let before = year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    before + (153 * month + 2) / 5 + day - 1 - 719_468
}
fn civil(day: i64) -> (i64, i64, i64) {
    let day = day + 719_468;
    let era = day.div_euclid(146_097);
    let of_era = day.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let year = year + era * 400 + i64::from(month >= 10);
    (year, (month + 2) % 12, day)
}

/// Year, month from 0, day, hour, minute, second, day of the week, and day of the year from 0.
fn broken(seconds: i64, second: f64) -> Value {
    let day = seconds.div_euclid(DAY);
    let (year, month, of_month) = civil(day);
    let of_day = seconds.rem_euclid(DAY);
    let numbers = [
        year as f64,
        month as f64,
        of_month as f64,
        (of_day / 3600) as f64,
        (of_day / 60 % 60) as f64,
        second,
        (day + 4).rem_euclid(7) as f64,
        (day - days(year, 0, 1)) as f64,
    ];
    numbers.map(Value::from).to_vec().into()
}

/// The zone of TZ, read once.
fn local() -> &'static Zone {
    thread_local! {
        static ZONE: OnceCell<&'static Zone> = const { OnceCell::new() };
    }
    ZONE.with(|zone| {
        *zone.get_or_init(|| {
            let name = std::env::var("TZ").ok();
            let zone = Zone::load(name.as_deref()).unwrap_or_else(|_| Zone::utc());
            Box::leak(Box::new(zone))
        })
    })
}

fn offset(zone: &Zone, seconds: i64) -> i64 {
    let time = Timestamp::new(seconds, 0);
    let text = time.and_then(|time| zone.strftime(time, b"%z", &bu_nls::times::C));
    let text = text.unwrap_or_default();
    let number = |at: usize| {
        let digits = text.get(at..at + 2).and_then(|digits| std::str::from_utf8(digits).ok());
        digits.and_then(|digits| digits.parse::<i64>().ok()).unwrap_or(0)
    };
    let size = number(1) * 3600 + number(3) * 60 + number(5);
    if text.first() == Some(&b'-') {
        -size
    } else {
        size
    }
}

const FAR: &str = "error converting number of seconds since epoch to datetime";

pub fn split(value: &Value, here: bool) -> Result<Value> {
    let name = if here { "localtime" } else { "gmtime" };
    let Some(time) = value.number() else {
        return fail(format!("{name}() requires numeric inputs"));
    };
    let time = if time.is_nan() { 0.0 } else { time };
    let whole = time.floor();
    if whole.abs() > 6e16 {
        return fail(FAR);
    }
    let mut seconds = whole as i64;
    if here {
        seconds += offset(local(), seconds);
    }
    let second = seconds.rem_euclid(60) as f64 + (time - whole);
    Ok(broken(seconds, second))
}

/// The seconds that an array counts, as if it were in UTC.
fn joined(value: &Value) -> Option<i64> {
    let parts = value.array()?;
    if parts.len() < 6 {
        return None;
    }
    let mut numbers = [0; 6];
    for (number, part) in numbers.iter_mut().zip(parts) {
        // As far as the numbers of a date go in C. More would be too much to calculate with.
        *number = i64::from(part.number()? as i32);
    }
    // Weekdays have to be there too, though they say nothing new.
    parts.iter().take(8).all(|part| part.number().is_some()).then_some(())?;
    if parts.len() < 8 {
        return None;
    }
    let [year, month, day, hour, minute, second] = numbers;
    Some(days(year, month, day) * DAY + hour * 3600 + minute * 60 + second)
}

pub fn mktime(value: &Value) -> Result<Value> {
    if value.array().is_none() {
        return fail("mktime requires array inputs");
    }
    match joined(value) {
        Some(seconds) => Ok((seconds as f64).into()),
        None => fail("mktime requires parsed datetime inputs"),
    }
}

pub fn strftime(value: &Value, format: &Value, here: bool) -> Result<Value> {
    let name = if here { "strflocaltime" } else { "strftime" };
    let seconds = match value.number() {
        Some(_) => {
            let split = split(value, false)?;
            joined(&split)
        }
        // The array has the time of the zone.
        None => match joined(value) {
            Some(wall) if here => local().told(wall, None, &mut 0).ok(),
            seconds => seconds,
        },
    };
    let Some(seconds) = seconds else {
        return fail(format!("{name}/1 requires parsed datetime inputs"));
    };
    let Some(format) = format.text_bytes() else {
        return fail(format!("{name}/1 requires a string format"));
    };
    let utc;
    let zone = if here {
        local()
    } else {
        utc = Zone::utc();
        &utc
    };
    let time = Timestamp::new(seconds, 0);
    let text = time.and_then(|time| zone.strftime(time, format, &bu_nls::times::C));
    match text {
        Ok(text) if !text.is_empty() => Ok(text[..].into()),
        _ => fail(format!("{name}/1: unknown system failure")),
    }
}

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September",
    "October", "November", "December",
];
const WEEKDAYS: [&str; 7] =
    ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// What a format found in a text.
#[derive(Default)]
struct Found {
    year: i64,
    month: Option<i64>,
    day: Option<i64>,
    hour: i64,
    minute: i64,
    second: i64,
    weekday: Option<i64>,
    of_year: Option<i64>,
    /// The number of the week, and whether weeks begin on Sunday.
    week: Option<i64>,
    sundays: bool,
    century: Option<i64>,
    short_year: Option<i64>,
    afternoon: Option<bool>,
    dated: bool,
    /// The seconds since 1970, which are all there is to know.
    all: Option<i64>,
}

/// A number of at most so many digits in a range.
fn number(text: &mut &[u8], digits: usize, range: std::ops::RangeInclusive<i64>) -> Option<i64> {
    *text = text.trim_ascii_start();
    let length = text.iter().take(digits).take_while(|byte| byte.is_ascii_digit()).count();
    let number = std::str::from_utf8(&text[..length]).ok()?.parse().ok()?;
    *text = &text[length..];
    range.contains(&number).then_some(number)
}
/// Which of some names is next, whole or by its first three letters.
fn named(text: &mut &[u8], names: &[&str]) -> Option<i64> {
    for (at, name) in names.iter().enumerate() {
        for length in [name.len(), name.len().min(3)] {
            let start = text.get(..length);
            if start.is_some_and(|start| start.eq_ignore_ascii_case(&name.as_bytes()[..length])) {
                *text = &text[length..];
                return Some(at as i64);
            }
        }
    }
    None
}

fn parse(text: &mut &[u8], format: &[u8], found: &mut Found) -> Option<()> {
    let mut format = format.iter().copied();
    while let Some(byte) = format.next() {
        if byte.is_ascii_whitespace() {
            *text = text.trim_ascii_start();
            continue;
        }
        if byte != b'%' {
            *text = text.strip_prefix(&[byte])?;
            continue;
        }
        let mut letter = format.next()?;
        while matches!(letter, b'E' | b'O' | b'-' | b'_' | b'0' | b'^' | b'#') {
            letter = format.next()?;
        }
        match letter {
            b'%' => *text = text.strip_prefix(b"%")?,
            b'n' | b't' => *text = text.trim_ascii_start(),
            b'Y' => {
                let negative = text.trim_ascii_start().strip_prefix(b"-");
                let sign = if negative.is_some() { -1 } else { 1 };
                *text = negative.unwrap_or(text);
                found.year = sign * number(text, 4, 0..=9999)?;
                found.century = None;
                found.short_year = None;
                found.dated = true;
            }
            b'C' => {
                found.century = Some(number(text, 2, 0..=99)?);
                found.dated = true;
            }
            b'y' | b'g' => {
                let year = number(text, 2, 0..=99)?;
                if letter == b'y' {
                    found.short_year = Some(year);
                    found.dated = true;
                }
            }
            b'G' => {
                number(text, 4, 0..=9999)?;
            }
            b'm' => {
                found.month = Some(number(text, 2, 1..=12)? - 1);
                found.dated = true;
            }
            b'b' | b'B' | b'h' => {
                found.month = Some(named(text, &MONTHS)?);
                found.dated = true;
            }
            b'd' | b'e' => {
                found.day = Some(number(text, 2, 1..=31)?);
                found.dated = true;
            }
            b'j' => found.of_year = Some(number(text, 3, 1..=366)? - 1),
            b'a' | b'A' => found.weekday = Some(named(text, &WEEKDAYS)?),
            b'u' => found.weekday = Some(number(text, 1, 1..=7)? % 7),
            b'w' => found.weekday = Some(number(text, 1, 0..=6)?),
            b'U' | b'W' => {
                found.week = Some(number(text, 2, 0..=53)?);
                found.sundays |= letter == b'U';
            }
            b'V' => {
                number(text, 2, 0..=53)?;
            }
            b'H' | b'k' => {
                found.hour = number(text, 2, 0..=23)?;
                found.afternoon = None;
            }
            b'I' | b'l' => {
                found.hour = number(text, 2, 1..=12)? % 12;
                found.afternoon = found.afternoon.or(Some(false));
            }
            b'p' | b'P' => {
                let half = named(text, &["am ", "pm "].map(|name| &name[..2]))?;
                if found.afternoon.is_some() {
                    found.afternoon = Some(half == 1);
                }
            }
            b'M' => found.minute = number(text, 2, 0..=59)?,
            b'S' => found.second = number(text, 2, 0..=61)?,
            b's' => {
                let length = text.iter().take_while(|byte| byte.is_ascii_digit()).count();
                let digits = std::str::from_utf8(&text[..length]).ok()?;
                found.all = Some(digits.parse().ok().filter(|all| *all < 1 << 55)?);
                *text = &text[length..];
            }
            b'z' => {
                *text = text.trim_ascii_start();
                if let Some(rest) = text.strip_prefix(b"Z") {
                    *text = rest;
                } else {
                    let rest = text.strip_prefix(b"+").or_else(|| text.strip_prefix(b"-"))?;
                    let digits = |text: &[u8]| {
                        text.iter().take(2).filter(|byte| byte.is_ascii_digit()).count() == 2
                    };
                    let mut rest = digits(rest).then(|| &rest[2..])?;
                    let minutes = rest.strip_prefix(b":").unwrap_or(rest);
                    if digits(minutes) {
                        rest = &minutes[2..];
                    }
                    *text = rest;
                }
            }
            b'Z' => {
                let length = text.iter().take_while(|byte| byte.is_ascii_alphabetic()).count();
                *text = &text[length..];
            }
            b'c' => parse(text, b"%a %b %e %H:%M:%S %Y", found)?,
            b'D' | b'x' => parse(text, b"%m/%d/%y", found)?,
            b'F' => parse(text, b"%Y-%m-%d", found)?,
            b'R' => parse(text, b"%H:%M", found)?,
            b'r' => parse(text, b"%I:%M:%S %p", found)?,
            b'T' | b'X' => parse(text, b"%H:%M:%S", found)?,
            _ => return None,
        }
    }
    Some(())
}

pub fn strptime(value: &Value, format: &Value) -> Result<Value> {
    let (Some(text), Some(format)) = (value.text(), format.text()) else {
        return fail("strptime/1 requires string inputs and arguments");
    };
    let mut rest = text.as_bytes();
    let mut found = Found { year: 1900, ..Found::default() };
    let fits = parse(&mut rest, format.as_bytes(), &mut found).is_some();
    if !fits || rest.first().is_some_and(|byte| !byte.is_ascii_whitespace()) {
        return fail(format!("date \"{text}\" does not match format \"{format}\""));
    }
    if let Some(short) = found.short_year {
        let century = found.century.unwrap_or(if short < 69 { 20 } else { 19 });
        found.year = century * 100 + short;
    } else if let Some(century) = found.century {
        found.year = century * 100;
    }
    if found.afternoon == Some(true) {
        found.hour += 12;
    }
    let first = days(found.year, 0, 1);
    let mut filled = found.dated && found.weekday.is_none();
    if let (Some(week), Some(weekday)) = (found.week, found.weekday) {
        // Week 1 begins with the first Sunday or Monday of the year.
        let start = i64::from(!found.sundays);
        let begin = (start - (first + 4)).rem_euclid(7);
        let day = begin + (week - 1) * 7 + (weekday - start).rem_euclid(7);
        found.of_year = found.of_year.or(Some(day));
        filled = true;
    }
    if let (Some(day), true) = (found.of_year, filled) {
        let (year, month, of_month) = civil(first + day);
        if found.month.is_none() && found.day.is_none() {
            // The first and the last week can go on in another year.
            found.of_year = Some(first + day - days(year, 0, 1));
            found.year = year;
        }
        found.month = found.month.or(Some(month));
        found.day = found.day.or(Some(of_month));
    }
    let (month, of_month) = (found.month.unwrap_or(0), found.day.unwrap_or(0));
    let day = days(found.year, month, of_month);
    let numbers = if let Some(all) = found.all {
        let all = all + offset(local(), all);
        broken(all, all.rem_euclid(60) as f64)
    } else {
        // What says nothing about the day gets numbers that no day has.
        let [weekday, of_year] = match found.dated {
            true => [(day + 4).rem_euclid(7), day - days(found.year, 0, 1)],
            false => [8, 367],
        };
        let numbers = [
            found.year,
            month,
            of_month,
            found.hour,
            found.minute,
            found.second,
            found.weekday.unwrap_or(weekday),
            found.of_year.unwrap_or(of_year),
        ];
        numbers.map(|number| Value::from(number as f64)).to_vec().into()
    };
    if rest.is_empty() {
        return Ok(numbers);
    }
    let Value::Array(mut numbers) = numbers else { return Ok(numbers) };
    numbers.to_mut().push(rest.into());
    Ok(Value::Array(numbers))
}

/// The time now, in seconds.
pub fn now() -> Value {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0.0, |now| now.as_secs_f64()).into()
}

#[test]
fn dates_and_their_days_are_each_other() {
    for day in (-1_000_000..1_000_000).step_by(37) {
        let (year, month, of_month) = civil(day);
        assert_eq!(days(year, month, of_month), day);
    }
    assert_eq!(civil(0), (1970, 0, 1));
    assert_eq!(days(2015, 13, 35), days(2016, 1, 35));
}
