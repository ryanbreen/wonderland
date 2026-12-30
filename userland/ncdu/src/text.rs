//! Sizes, counts, times, and names as the screen has them.
use bu_bytes::Charset;
use bu_locale::{units, wcwidth};
use bu_time::{Timestamp, Zone};
use std::cmp::Ordering;

const BINARY: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
const DECIMAL: [&str; 7] = ["B", "kB", "MB", "GB", "TB", "PB", "EB"];

/// A size as a number of five characters or more, and its unit with a blank before it. The
/// recordings of the reference show where it goes on to the next unit: at 1000 bytes, and then
/// at 1023 times a power of 1000, or at the powers of 1000 themselves with --si. They also show
/// that it has the precision of a float: 1022999999 bytes are 1.0 GiB.
pub fn size(bytes: u64, si: bool) -> (String, String) {
    let value = bytes as f32;
    let (names, base, limit) = match si {
        true => (DECIMAL, 1000_f32, 1000_f32),
        false => (BINARY, 1024., 1023.),
    };
    let mut unit = usize::from(value >= 1000.);
    let mut end = 1000. * limit;
    while unit > 0 && unit < names.len() - 1 && value >= end {
        unit += 1;
        end *= 1000.;
    }
    let number = value / base.powi(unit as i32);
    let width = if si { 2 } else { 3 };
    (format!("{number:5.1}"), format!(" {:>width$}", names[unit]))
}

/// With a separator between thousands. C.UTF-8 has a dot there in the reference's windows.
pub fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (i, digit) in digits.char_indices() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            text.push('.');
        }
        text.push(digit);
    }
    text
}

/// The number of items, in six columns.
pub fn count(number: u64) -> String {
    let short = |unit: f64, letter| format!("{:5.1}{letter}", number as f64 / unit);
    match number {
        0..100_000 => format!("{:>6}", grouped(number)),
        100_000..999_950 => short(1e3, 'k'),
        999_950..999_950_000 => short(1e6, 'M'),
        _ => short(1e9, 'G'),
    }
}

/// A time with its zone. One that has no date is shown as its number.
pub fn time(zone: &Zone, seconds: i64) -> String {
    let date = Timestamp::new(seconds, 0).and_then(|t| zone.format(t, "%Y-%m-%d %H:%M:%S %z"));
    date.unwrap_or_else(|_| seconds.to_string())
}

/// A name that a terminal can show from a column on. Control characters are shown as `^X`, a
/// byte that is no character as `~X` or `M-X`, and a tab goes to the next stop.
pub fn visible(name: &[u8], column: usize) -> String {
    let utf8 = Charset::of_locale() == Charset::Utf8;
    let mut text = String::new();
    let mut at = column;
    for (c, bytes) in units(name) {
        let start = text.len();
        match (c, bytes) {
            ('\t', _) => text.extend(std::iter::repeat_n(' ', 8 - at % 8)),
            ('\0'..='\x1f', &[b]) => text.extend(['^', char::from(b | 0x40)]),
            ('\x7f', _) => text.push_str("^?"),
            (_, bytes) if !c.is_ascii() && (!utf8 || bytes.len() == 1 || wcwidth(c) < 0) => {
                for &b in bytes {
                    match b {
                        0x80..=0x9f => text.extend(['~', char::from(b - 0x40)]),
                        0xff => text.push_str("~?"),
                        _ => text.extend(['M', '-', char::from(b & 0x7f)]),
                    }
                }
            }
            _ => text.push(c),
        }
        at += width(&text[start..]);
    }
    text
}

pub fn width(text: &str) -> usize {
    text.chars().map(|c| wcwidth(c).max(0) as usize).sum()
}

/// A text in at most so many columns: its start, three dots, and its end.
pub fn crop(text: &str, columns: usize) -> String {
    if width(text) <= columns {
        return text.to_owned();
    }
    let left = (columns / 2).saturating_sub(3);
    let right = columns.saturating_sub(left + 3);
    let mut room = left;
    let mut fits = |c: &char| {
        let columns = wcwidth(*c).max(0) as usize;
        room.checked_sub(columns).map(|rest| room = rest).is_some()
    };
    let start: String = text.chars().take_while(&mut fits).collect();
    let mut left_over = right;
    let from = text.char_indices().rev().take_while(|&(_, c)| {
        let columns = wcwidth(c).max(0) as usize;
        left_over
            .checked_sub(columns)
            .map(|rest| left_over = rest)
            .is_some()
    });
    // A mark without its letter would join the dots.
    let from = from.map(|(i, _)| i).last().unwrap_or(text.len());
    let end = text[from..].trim_start_matches(|c| wcwidth(c) == 0);
    format!("{start}...{end}")
}

/// Compare names so that the numbers in them count, as recorded: blanks count for nothing, a run
/// of digits is a number, and one that starts with a zero is a fraction, before every number.
/// Names that are the same this way are compared by their bytes.
pub fn natural(a: &[u8], b: &[u8]) -> Ordering {
    let (mut x, mut y) = (a.trim_ascii_start(), b.trim_ascii_start());
    loop {
        let (Some(&c), Some(&d)) = (x.first(), y.first()) else {
            return x.len().cmp(&y.len()).then_with(|| a.cmp(b));
        };
        let (m, n) = if c.is_ascii_digit() && d.is_ascii_digit() {
            (digits(x), digits(y))
        } else {
            (1, 1)
        };
        let by_length = if c == b'0' || d == b'0' {
            Ordering::Equal
        } else {
            m.cmp(&n)
        };
        let order = by_length.then_with(|| x[..m].cmp(&y[..n]));
        if order.is_ne() {
            return order;
        }
        (x, y) = (x[m..].trim_ascii_start(), y[n..].trim_ascii_start());
    }
}

fn digits(text: &[u8]) -> usize {
    text.iter().take_while(|b| b.is_ascii_digit()).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_begin_where_the_recordings_have_them() {
        let text = |n, si| {
            let (number, unit) = size(n, si);
            number + &unit
        };
        for (bytes, binary, decimal) in [
            (0, "  0.0   B", "  0.0  B"),
            (999, "999.0   B", "999.0  B"),
            (1000, "  1.0 KiB", "  1.0 kB"),
            (999_999, "976.6 KiB", "1000.0 kB"),
            (1_000_000, "976.6 KiB", "  1.0 MB"),
            (1_022_999, "999.0 KiB", "  1.0 MB"),
            (1_023_000, "  1.0 MiB", "  1.0 MB"),
            (1_000_000_000, "953.7 MiB", "  1.0 GB"),
            (1_022_999_999, "  1.0 GiB", "  1.0 GB"),
            (1_000_000_000_000, "931.3 GiB", "  1.0 TB"),
            (1_022_999_999_999, "  0.9 TiB", "  1.0 TB"),
            (1_022_999_999_999_999, "  0.9 PiB", "  1.0 PB"),
            (1_022_999_999_999_999_999, "  0.9 EiB", "  1.0 EB"),
            (u64::MAX, " 16.0 EiB", " 18.4 EB"),
        ] {
            assert_eq!(
                (text(bytes, false), text(bytes, true)),
                (binary.into(), decimal.into())
            );
        }
        let counts = [5, 1000, 99_999, 100_500, 3_200_000].map(count);
        assert_eq!(counts, ["     5", " 1.000", "99.999", "100.5k", "  3.2M"]);
        assert_eq!(grouped(1_234_567), "1.234.567");
    }

    #[test]
    fn long_names_lose_their_middle() {
        let name: String = (0..60).map(|i| format!("{i:03}.")).collect();
        assert_eq!(crop(&name, 36), "000.001.002.003...5.056.057.058.059.");
        assert_eq!(crop("short", 5), "short");
        // Two columns each, so that one column stays free on the right.
        assert_eq!(
            crop(&"\u{65e5}".repeat(20), 14),
            "\u{65e5}\u{65e5}...\u{65e5}\u{65e5}\u{65e5}"
        );
        assert_eq!(crop("abcdef", 2), "...");
        // The mark of a letter that was left out goes too.
        assert_eq!(crop("0123456789e\u{301}xyz", 6), "...xyz");
    }

    #[test]
    fn numbers_in_names() {
        // The order of the recordings.
        for sorted in [
            &[
                "0", "0b", "00", "00a", "001", "001c", "01", "01b", "1", "1.0", "1.00", "1.010",
            ][..],
            &[
                "1.010", "1.050", "1.5", "1.9", "1.10", "1.25", "1a", "1b", "1e3", "9", "10",
            ],
            &[
                "b0a", "b0c", "b00b", "b001a", "b01y", "b010", "b0100", "b09", "b099", "b1z", "b9",
            ],
            &[
                "x.050", "x.5", "x.25", "x0", "x00", "x002", "x02", "x1 0", "x1  1", "x2", "x2a",
            ],
            &["x2a", "x 2 b", "x2c", "x9", "x10", "x 11", "x12"],
            &[
                "a", "ab", "a  bb", "a\tbz", "a c", "ad", "b", "  bc", "c", "c\u{a0}b",
            ],
            &[
                "A", "_", "a", "a010", "a1b2", "a1b10", "a9", "a10", "\u{e9}",
            ],
        ] {
            for (i, a) in sorted.iter().enumerate() {
                for (j, b) in sorted.iter().enumerate() {
                    assert_eq!(natural(a.as_bytes(), b.as_bytes()), i.cmp(&j), "{a} {b}");
                }
            }
        }
    }
}
