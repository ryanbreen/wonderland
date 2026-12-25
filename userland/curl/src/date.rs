//! The dates that -z takes, in the forms that curl_getdate(3) describes.
use bu_http::date::{days, MONTHS};

const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// The minutes east of Greenwich of a time zone that has a name. A single
/// letter is a military zone, with the signs of RFC 822 section 5.1.
fn zone(name: &str) -> Option<i64> {
    let name = name.to_ascii_uppercase();
    if let [letter] = name.as_bytes() {
        let hours = match letter {
            b'A'..=b'I' => i64::from(b'A') - 1 - i64::from(*letter),
            b'K'..=b'M' => i64::from(b'A') - i64::from(*letter),
            b'N'..=b'Y' => i64::from(*letter) - i64::from(b'M'),
            b'Z' => 0,
            _ => return None,
        };
        return Some(hours * 60);
    }
    let hours = match name.as_str() {
        "GMT" | "UT" | "UTC" | "WET" => 0,
        "BST" | "CET" | "FWT" | "MET" | "MEWT" => 1,
        "CEST" | "EET" | "FST" | "MEST" | "MESZ" => 2,
        "WAST" => 7,
        "CCT" | "WADT" => 8,
        "JST" => 9,
        "EAST" | "GST" => 10,
        "EADT" => 11,
        "IDLE" | "NZST" | "NZT" => 12,
        "NZDT" => 13,
        "WAT" => -1,
        "ADT" => -3,
        "AST" | "EDT" => -4,
        "CDT" | "EST" => -5,
        "CST" | "MDT" => -6,
        "MST" | "PDT" => -7,
        "PST" | "YDT" => -8,
        "HDT" | "YST" => -9,
        "AHST" | "CAT" | "HST" => -10,
        "NT" => -11,
        "IDLW" => -12,
        _ => return None,
    };
    Some(hours * 60)
}
/// "HH:MM" or "HH:MM:SS" in seconds.
fn clock(text: &str) -> Option<i64> {
    let mut parts = text.split(':').map(|part| part.parse::<i64>().ok());
    let (hour, minute) = (parts.next()??, parts.next()??);
    let second = parts.next().unwrap_or(Some(0))?;
    let real = hour < 24 && minute < 60 && second <= 60 && parts.next().is_none();
    real.then(|| hour * 3600 + minute * 60 + second)
}
/// The value of a part of the date, which can be there only once.
fn once<T>(part: &mut Option<T>, value: T) -> Option<()> {
    part.replace(value).is_none().then_some(())
}

/// Seconds since 1970, or None if the text is anything but a date. Without a
/// time, that is the start of the day, and without a time zone, it is UTC.
pub(crate) fn read(text: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(text).ok()?;
    let (mut year, mut month, mut day) = (None, None, None);
    let (mut time, mut east, mut weekday) = (None, None, None);
    let mut before = ' ';
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        if !first.is_ascii_alphanumeric() {
            before = first;
            rest = &rest[first.len_utf8()..];
            continue;
        }
        let letters = first.is_ascii_alphabetic();
        let part = |c: char| match letters {
            true => c.is_ascii_alphabetic(),
            false => c.is_ascii_digit() || c == ':',
        };
        let (word, after) = rest.split_at(rest.find(|c| !part(c)).unwrap_or(rest.len()));
        rest = after;
        let sign = std::mem::replace(&mut before, ' ');
        if letters {
            let is = |name: &&str| name.eq_ignore_ascii_case(word);
            if let Some(at) = MONTHS.iter().position(&is) {
                once(&mut month, at as i64 + 1)?;
            } else if DAYS.iter().any(|day| is(day) || is(&&day[..3])) {
                once(&mut weekday, ())?;
            } else {
                once(&mut east, zone(word)?)?;
            }
            continue;
        }
        if word.contains(':') {
            once(&mut time, clock(word)?)?;
            continue;
        }
        let number: i64 = word.parse().ok()?;
        if word.len() == 4 && number <= 1400 && matches!(sign, '+' | '-') {
            let minutes = number / 100 * 60 + number % 100;
            once(&mut east, if sign == '-' { -minutes } else { minutes })?;
        } else if word.len() == 8 && (year, month, day) == (None, None, None) {
            year = Some(number / 10_000);
            month = Some(number / 100 % 100);
            day = Some(number % 100);
        } else if day.is_none() && (1..=31).contains(&number) {
            day = Some(number);
        } else {
            let century = match number {
                0..=70 => 2000,
                71..=99 => 1900,
                _ => 0,
            };
            once(&mut year, number + century)?;
        }
    }
    let (year, month, day) = (year?, month?, day?);
    // The calendar of these dates starts there.
    if !(1583..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days(year, month, day) * 86400 + time.unwrap_or(0) - east.unwrap_or(0) * 60)
}

// What curl 8.14.1 of Debian 13 sends as If-Modified-Since for these.
#[test]
fn forms() {
    for (text, time) in [
        ("20040911 +0200", "Fri, 10 Sep 2004 22:00:00 GMT"),
        ("20040912 15:05:58 -0700", "Sun, 12 Sep 2004 22:05:58 GMT"),
        ("20240230", "Fri, 01 Mar 2024 00:00:00 GMT"),
        ("20240101 +0200 10:00", "Mon, 01 Jan 2024 08:00:00 GMT"),
        (
            "Sunday, 06-Nov-94 08:49:37 GMT",
            "Sun, 06 Nov 1994 08:49:37 GMT",
        ),
        ("Sun Nov  6 08:49:37 1994", "Sun, 06 Nov 1994 08:49:37 GMT"),
        (
            "GMT 08:49:37 06-Nov-94 Sunday",
            "Sun, 06 Nov 1994 08:49:37 GMT",
        ),
        ("94 6 Nov 08:49:37", "Sun, 06 Nov 1994 08:49:37 GMT"),
        ("Sun/Nov/6/94/GMT", "Sun, 06 Nov 1994 00:00:00 GMT"),
        ("06 Nov 1994 08:49:37 EST", "Sun, 06 Nov 1994 13:49:37 GMT"),
        ("1 Jan 2024 10:00-0730", "Mon, 01 Jan 2024 17:30:00 GMT"),
        ("1 Jan 2024 10:00 A", "Mon, 01 Jan 2024 11:00:00 GMT"),
        ("1 Jan 2024 10:00 M", "Mon, 01 Jan 2024 22:00:00 GMT"),
        ("1 Jan 2024 10:00 Y", "Sun, 31 Dec 2023 22:00:00 GMT"),
        ("1 JAN 70", "Wed, 01 Jan 2070 00:00:00 GMT"),
    ] {
        let read = read(text.as_bytes()).map(bu_http::date::format);
        assert_eq!(read.as_deref(), Some(time), "{text}");
    }
    for bad in [
        "20241301",
        "2024-01-01",
        "1 January 2024",
        "1 Jan 2024 3",
        "1 Jan 2024 +1500",
        "1 Jan 2024 10:00 PM",
        "1 Jan 2024 10:00 GMT +0100",
        "1 Jan 2024 23:60",
        "1 Jan 2024 9223372036854775807:00",
        "1 Jan 1582",
        "Jan 2024",
        "Sun",
        "",
    ] {
        assert_eq!(read(bad.as_bytes()), None, "{bad}");
    }
}
