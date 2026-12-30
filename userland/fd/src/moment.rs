//! The times that --changed-within and --changed-before take.
use bu_time::{Timestamp, Zone};

/// Units of time, with their lengths in nanoseconds. A year has 365.25 days and a month 30.44.
const UNITS: &[(&str, u64)] = &[
    ("ns nsec nanos", 1),
    ("us usec micros", 1_000),
    ("ms msec millis", 1_000_000),
    ("s sec secs second seconds", 1_000_000_000),
    ("m min mins minute minutes", 60_000_000_000),
    ("h hr hrs hour hours", 3_600_000_000_000),
    ("d day days", 86_400_000_000_000),
    ("w week weeks", 604_800_000_000_000),
    ("M month months", 2_630_016_000_000_000),
    ("y year years", 31_557_600_000_000_000),
];

/// Numbers with a unit each, as in `2h 30min`, in nanoseconds.
fn length(text: &str) -> Option<i128> {
    let mut rest = text.trim();
    let mut sum = 0i128;
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let end = rest.find(|c: char| !c.is_ascii_digit())?;
        let number: u64 = rest[..end].parse().ok()?;
        let tail = rest[end..].trim_start();
        let end = tail.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(tail.len());
        let known = |unit: &&(&str, u64)| unit.0.split(' ').any(|name| name == &tail[..end]);
        sum += i128::from(number) * i128::from(UNITS.iter().find(known)?.1);
        rest = tail[end..].trim_start();
    }
    Some(sum)
}

/// The digits that TEXT starts with, of which there are as many as LEAST and MOST allow.
fn digits(text: &mut &str, least: usize, most: usize) -> Option<u32> {
    let end = text.bytes().take(most).take_while(u8::is_ascii_digit).count();
    let number = text[..end].parse().ok().filter(|_| end >= least)?;
    *text = &text[end..];
    Some(number)
}

fn sign(text: &mut &str, signs: &[char]) -> Option<()> {
    *text = text.strip_prefix(signs)?;
    Some(())
}

/// A day, with or without a time in the zone of the user, or one with a zone of its own.
fn date(text: &str) -> Option<(i64, u32)> {
    let mut rest = text.trim_start();
    rest = rest.strip_prefix('+').unwrap_or(rest);
    let (start, year) = (rest, digits(&mut rest, 1, 4)?);
    let long = start.len() - rest.len() == 4;
    let mut two = |signs: &[char], least| {
        sign(&mut rest, signs)?;
        digits(&mut rest, least, 2)
    };
    let (month, day) = (two(&['-'], 1)?, two(&['-'], 1)?);
    let mut time = [0; 3];
    let whole = text.len();
    let mut zone = None;
    let mut nanos = 0;
    if !rest.is_empty() {
        let mut two = |signs: &[char], least| {
            sign(&mut rest, signs)?;
            digits(&mut rest, least, 2)
        };
        time = [two(&['T', 't', ' '], 1)?, two(&[':'], 1)?, two(&[':'], 1)?];
        let parted = text.contains(['T', 't']);
        if !rest.is_empty() {
            if let Some(tail) = rest.strip_prefix('.') {
                let end = tail.bytes().take_while(u8::is_ascii_digit).count();
                let first = &tail[..end.min(9)];
                nanos = format!("{first:0<9}").parse().ok().filter(|_| end > 0)?;
                rest = &tail[end..];
            }
            // All numbers have two digits where there is a zone.
            if !long || whole < 20 {
                return None;
            }
            let east = match rest.as_bytes() {
                b"Z" | b"z" => 0,
                [way @ (b'+' | b'-'), _, _, b':', _, _] => {
                    rest = &rest[1..];
                    let hours = digits(&mut rest, 2, 2)?;
                    sign(&mut rest, &[':'])?;
                    let minutes = digits(&mut rest, 2, 2).filter(|&minutes| minutes < 60)?;
                    let east = i64::from(hours * 60 + minutes) * 60;
                    if hours > 23 {
                        return None;
                    }
                    if *way == b'-' { -east } else { east }
                }
                _ => return None,
            };
            zone = Some(east);
        } else if parted {
            return None;
        }
    }
    let [hour, minute, second] = time;
    if hour > 23 || minute > 59 || second > 60 || year == 0 {
        return None;
    }
    // A leap second is no more than the end of the one before it.
    let second = second.min(59);
    let wall = format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}.{second:02}");
    let load = || Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
    let told = if zone.is_some() { Zone::utc() } else { load() };
    let now = Timestamp::new(0, 0).ok()?;
    let time = told.parse_numeric(&wall, now, true).ok()?;
    Some((time.seconds() - zone.unwrap_or(0), nanos))
}

/// The time that TEXT says, in seconds and nanoseconds since 1970.
pub fn read(text: &str) -> Option<(i64, u32)> {
    if let Some(length) = length(text) {
        let now = std::time::SystemTime::now();
        let now = now.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as i128;
        let time = (now - length).max(0);
        return Some(((time / 1_000_000_000) as i64, (time % 1_000_000_000) as u32));
    }
    if let Some(seconds) = text.strip_prefix('@') {
        return Some((seconds.parse().ok()?, 0));
    }
    date(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read() {
        assert_eq!(length("1h1m 2 s"), Some(3_662_000_000_000));
        assert_eq!(length("1y"), Some(31_557_600_000_000_000));
        for text in ["", "1", "1h,", "1.5h", "-1h", "1W", "h"] {
            assert_eq!(length(text), None, "{text}");
        }
        for (text, want) in [
            ("@12", Some((12, 0))),
            ("@-5", Some((-5, 0))),
            ("1970-01-02T00:00:01Z", Some((86401, 0))),
            ("1970-01-02 00:00:01.25+01:00", Some((82801, 250_000_000))),
            ("1970-01-01t00:00:00-01:30", Some((5400, 0))),
            ("1970-01-02T00:00:01", None),
            ("1970-01-02 00:00", None),
            ("1970-01-02 00:00:01.5", None),
            ("1970-1-2 00:00:01Z", None),
            ("1970-02-30", None),
            ("1970-13-01", None),
            ("1970-01-01 24:00:00", None),
            ("12:00:00", None),
            ("@", None),
        ] {
            assert_eq!(read(text), want, "{text}");
        }
    }
}
