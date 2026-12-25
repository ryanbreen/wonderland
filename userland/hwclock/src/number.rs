//! Numbers as strtod(3), scanf(3), and strtoul(3) read them.

/// The number that a text starts with, after blanks, and how long both are. An infinite
/// one and NaN are not numbers here: neither is a delay or a drift.
pub fn leading(text: &str) -> Option<(f64, usize)> {
    let body = text.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let blanks = text.len() - body.len();
    if let Some((value, length)) = bu_fmt::hex_prefix(body) {
        return Some((value, blanks + length)).filter(|(value, _)| value.is_finite());
    }
    let part = |b: &u8| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'-' | b'+');
    let most = body.bytes().take_while(part).count();
    // The parser has other words for infinity, which have no digits.
    let value = |n: &usize| Some((body[..*n].parse().ok()?, blanks + n));
    let found: Option<(f64, usize)> = (1..=most).rev().find_map(|n| value(&n));
    found.filter(|(value, _)| value.is_finite())
}

/// The integer that a text starts with, after blanks, and how long both are.
pub fn integer(text: &str) -> Option<(i64, usize)> {
    let body = text.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let sign = usize::from(body.starts_with(['+', '-']));
    let digits = body[sign..].bytes().take_while(u8::is_ascii_digit).count();
    let word = &body[..sign + digits];
    (digits > 0)
        .then(|| (word.parse().ok(), text.len() - body.len() + word.len()))
        .and_then(|(value, length)| Some((value?, length)))
}

/// A whole number without a sign: hexadecimal after 0x, octal after 0, or decimal.
pub fn unsigned(text: &str) -> Option<u64> {
    let body = text.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let body = body.strip_prefix('+').unwrap_or(body);
    let hex = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X"));
    let (digits, radix) = match hex {
        Some(digits) => (digits, 16),
        None if body.len() > 1 && body.starts_with('0') => (&body[1..], 8),
        None => (body, 10),
    };
    // from_str_radix takes a sign.
    let good = digits.starts_with(|c: char| c.is_digit(radix));
    good.then(|| u64::from_str_radix(digits, radix).ok())
        .flatten()
}
