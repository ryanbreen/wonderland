//! Numbers as a person reads and writes them.

/// Whether N is behind the point that shows no more: digits, with commas between each three of them.
fn commas(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// N at a level of -h: 0 has plain digits, 1 commas, 2 units of 1000, and 3 units of 1024.
pub fn human(n: i64, level: u8) -> String {
    let unit = match level {
        0 => return n.to_string(),
        1 => return commas(n),
        2 => 1000.0,
        _ => 1024.0,
    };
    let mut value = n as f64;
    if value.abs() < unit {
        return commas(n);
    }
    for letter in ["K", "M", "G", "T", "P"] {
        value /= unit;
        if value.abs() < unit || letter == "P" {
            return format!("{value:.2}{letter}");
        }
    }
    unreachable!()
}
/// The same for a number with two places behind the point.
pub fn human_part(n: f64, level: u8) -> String {
    match level {
        2.. if n.abs() >= if level == 2 { 1000.0 } else { 1024.0 } => human(n as i64, level),
        0 => format!("{n:.2}"),
        _ => {
            let text = format!("{n:.2}");
            let (whole, part) = text.split_once('.').unwrap_or((&text, "00"));
            format!("{}.{part}", commas(whole.parse().unwrap_or(0)))
        }
    }
}

/// A SIZE of the command line: a number that may have a point, a unit, and a +1 or a -1 behind it.
/// Without a unit it counts in ONE. What is out of the range is -1.
pub fn size(text: &[u8], one: f64) -> Option<i64> {
    let text = std::str::from_utf8(text).ok()?;
    let (text, more) = match text {
        _ if text.ends_with("+1") => (&text[..text.len() - 2], 1),
        _ if text.ends_with("-1") => (&text[..text.len() - 2], -1),
        _ => (text, 0),
    };
    let end = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let (digits, unit) = text.split_at(end);
    if text.starts_with('-') && text.len() > 1 && text[1..].bytes().all(|b| b.is_ascii_digit()) {
        return Some(-1);
    }
    let mut value: f64 = if text.is_empty() { 0.0 } else { digits.parse().ok()? };
    let unit = unit.to_ascii_uppercase();
    let base = match unit.get(1..).unwrap_or_default() {
        "" | "IB" => 1024.0,
        "B" => 1000.0,
        _ => return None,
    };
    let power = match unit.get(..1) {
        None => {
            value *= one;
            0
        }
        Some("B") if unit.len() == 1 => 0,
        Some(letter) => 1 + i32::try_from("KMGTP".find(letter)?).ok()?,
    };
    value *= f64::powi(base, power);
    // As a number of 64 bits, 2^63 is one too many.
    Some(if value < i64::MAX as f64 { value as i64 + more } else { -1 })
}

#[cfg(test)]
mod tests {
    use super::{human, size};

    #[test]
    fn sizes_and_numbers() {
        for (text, n) in [("1M", 1 << 20), ("1.5mb-1", 1_499_999), ("2g+1", (2 << 30) + 1), ("700", 700), ("3KiB", 3072)] {
            assert_eq!(size(text.as_bytes(), 1.0), Some(n), "{text}");
        }
        assert_eq!([size(b"1x", 1.0), size(b"1Kx", 1.0)], [None; 2]);
        assert_eq!([size(b"", 1.0), size(b"-1", 1.0), size(b"8191p", 1.0), size(b"8192p", 1.0)], [0, -1, 8191 << 50, -1].map(Some));
        assert_eq!([0, 1, 2, 3].map(|level| human(100_415, level)), ["100415", "100,415", "100.42K", "98.06K"]);
        assert_eq!([human(999, 2), human(-1000, 1)], ["999", "-1,000"]);
    }
}
