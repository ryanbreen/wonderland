//! The generalized time of NOTBEFORE and NOTAFTER: year, month, day, and hour,
//! then minutes, seconds, and a fraction, each of which may be absent, then the
//! zone. Without a zone the time is that of the machine.
use bu_time::{Timestamp, Zone};

/// The days from 1970-01-01 to a date of the Gregorian calendar.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // Count years from March, so that a leap day is the last of its year.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let leaps = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    year * 365 + leaps + (153 * month + 2) / 5 + day - 1 - 719_468
}

/// The seconds since 1970. As in the original, a field past its end carries
/// into the next one.
pub fn read(text: &str) -> Option<i64> {
    let run = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    let (digits, mut rest) = text.split_at(run(text));
    if ![10, 12, 14].contains(&digits.len()) {
        return None;
    }
    let field = |at: usize, size: usize| {
        digits
            .get(at..at + size)
            .map_or(Some(0), |part| part.parse::<i64>().ok())
    };
    let (year, month) = (field(0, 4)?, field(4, 2)? - 1);
    let (year, month) = (year + month.div_euclid(12), month.rem_euclid(12) + 1);
    let mut time = days(year, month, field(6, 2)?) * 86400;
    time += field(8, 2)? * 3600 + field(10, 2)? * 60 + field(12, 2)?;
    if let Some(fraction) = rest.strip_prefix(['.', ',']) {
        let end = run(fraction);
        if end == 0 {
            return None;
        }
        rest = &fraction[end..];
    }
    match rest.as_bytes() {
        b"Z" => Some(time),
        [sign @ (b'+' | b'-'), zone @ ..] if [2, 4].contains(&zone.len()) => {
            if !zone.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let number = |at: usize| {
                rest.get(at..at + 2)
                    .map_or(Some(0), |n| n.parse::<i64>().ok())
            };
            let east = number(1)? * 3600 + number(3)? * 60;
            Some(if *sign == b'+' {
                time - east
            } else {
                time + east
            })
        }
        b"" => {
            let now = Timestamp::new(time, 0).ok()?;
            let wall = Zone::utc().format(now, "%Y-%m-%d %H:%M:%S").ok()?;
            // The caller's TZ has no say in what a rule means.
            let zone = Zone::load(None).unwrap_or_else(|_| Zone::utc());
            Some(zone.parse(&wall, now).ok()?.seconds())
        }
        _ => None,
    }
}

/// The same time as a listing shows it.
pub fn shown(seconds: i64) -> String {
    let time = Timestamp::new(seconds, 0);
    let text = time.and_then(|time| Zone::utc().format(time, "%Y%m%d%H%M%SZ"));
    text.unwrap_or_default()
}

#[test]
fn times_are_read_as_the_original_does() {
    let show = |text| read(text).map(shown);
    for (text, wanted) in [
        ("20300102030405Z", Some("20300102030405Z")),
        ("2030010203Z", Some("20300102030000Z")),
        ("203001020304.5Z", Some("20300102030400Z")),
        ("20300102030405+0130", Some("20300102013405Z")),
        ("20300102030405-02", Some("20300102050405Z")),
        ("20301399996199Z", Some("20310413040239Z")),
        ("20240229000000Z", Some("20240229000000Z")),
        ("2030", None),
        ("20300102030405z", None),
        ("20300102030405+1", None),
        ("20300102030405.Z", None),
        ("x", None),
    ] {
        assert_eq!(show(text).as_deref(), wanted, "{text}");
    }
}
