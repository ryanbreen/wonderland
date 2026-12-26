//! Numbers to text and back (sections 6.1.6.1.20 and 7.1.4.1).
use crate::natural::Natural;
use crate::string::{trim, JsStr};

/// Digits that are known to fit the base.
pub fn parse_radix(digits: &[u8], base: u32) -> f64 {
    let value = |b: &u8| (*b as char).to_digit(36).unwrap_or(0);
    let zeros = digits.iter().take_while(|b| **b == b'0').count();
    let digits = &digits[zeros..];
    // In any base, that many digits are past the largest number.
    if digits.len() > 1024 {
        return f64::INFINITY;
    }
    let mut n = 0.0;
    for b in digits {
        n = n * f64::from(base) + f64::from(value(b));
    }
    if n < 9007199254740992.0 {
        return n;
    }
    let small = |n: Natural, b: &u8| {
        n.mul_small(base.into())
            .add(&Natural::new(vec![value(b).into()]))
    };
    let exact = digits.iter().fold(Natural::new(vec![]), small);
    crate::bigint::BigInt::new(false, exact).to_f64()
}

/// The text of a string literal as a number, or NaN.
pub fn parse(s: &JsStr) -> f64 {
    let s = trim(s, true, true);
    let text = match s.ascii() {
        Some("") => return 0.0,
        Some(text) => text,
        None => return f64::NAN,
    };
    let bytes = text.as_bytes();
    if let [b'0', kind, digits @ ..] = bytes {
        let base = match kind {
            b'x' | b'X' => 16,
            b'o' | b'O' => 8,
            b'b' | b'B' => 2,
            _ => 10,
        };
        if base != 10 {
            let fits = |b: &u8| (*b as char).is_digit(base);
            if digits.is_empty() || !digits.iter().all(fits) {
                return f64::NAN;
            }
            return parse_radix(digits, base);
        }
    }
    match decimal_length(bytes) {
        Some(n) if n == bytes.len() => parse_decimal(text),
        _ => f64::NAN,
    }
}
/// The number at the beginning of a text, as `parseFloat` reads it.
pub fn parse_start(text: &str) -> f64 {
    match decimal_length(text.as_bytes()) {
        Some(n) => parse_decimal(&text[..n]),
        None => f64::NAN,
    }
}
fn parse_decimal(text: &str) -> f64 {
    match text {
        "Infinity" | "+Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        _ => text.parse().unwrap_or(f64::NAN),
    }
}
/// How many bytes at the start are a decimal number.
fn decimal_length(b: &[u8]) -> Option<usize> {
    let digits = |from: usize| {
        let rest = b.get(from..).unwrap_or_default();
        rest.iter().take_while(|b| b.is_ascii_digit()).count()
    };
    let start = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    if b[start..].starts_with(b"Infinity") {
        return Some(start + 8);
    }
    let whole = digits(start);
    let mut at = start + whole;
    if b.get(at) == Some(&b'.') {
        let part = digits(at + 1);
        if whole + part == 0 {
            return None;
        }
        at += 1 + part;
    } else if whole == 0 {
        return None;
    }
    if matches!(b.get(at), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(b.get(at + 1), Some(b'+' | b'-')));
        let power = digits(at + 1 + sign);
        if power > 0 {
            at += 1 + sign + power;
        }
    }
    Some(at)
}

/// The shortest digits that give the number back, and the power of ten of the first.
fn shortest(n: f64) -> (Vec<u8>, i32) {
    let text = format!("{n:e}");
    let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
    let digits = digits.bytes().filter(|b| *b != b'.').collect();
    (digits, power.parse().unwrap_or(0))
}
pub fn to_text(n: f64) -> String {
    if n.abs() < 9007199254740992.0 && n.trunc() == n {
        return (n as i64).to_string();
    }
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let sign = if n < 0.0 { "-" } else { "" };
    let (digits, power) = shortest(n.abs());
    let digits = String::from_utf8(digits).unwrap_or_default();
    let count = digits.len() as i32;
    let point = power + 1;
    let text = if !(-5..=21).contains(&point) {
        return format!("{sign}{}", with_exponent(&digits, power));
    } else if point >= count {
        digits + &"0".repeat((point - count) as usize)
    } else if point > 0 {
        let (a, b) = digits.split_at(point as usize);
        format!("{a}.{b}")
    } else {
        format!("0.{}{digits}", "0".repeat(-point as usize))
    };
    format!("{sign}{text}")
}
fn with_exponent(digits: &str, power: i32) -> String {
    let (first, rest) = digits.split_at(1);
    let dot = if rest.is_empty() { "" } else { "." };
    let sign = if power < 0 { '-' } else { '+' };
    format!("{first}{dot}{rest}e{sign}{}", power.abs())
}

/// Round digits half up to a count. Whether the first carried comes with them.
fn round(digits: &[u8], count: usize) -> (Vec<u8>, bool) {
    let mut out = digits[..count].to_vec();
    if digits.get(count).is_some_and(|b| *b >= b'5') {
        for i in (0..count).rev() {
            if out[i] == b'9' {
                out[i] = b'0';
            } else {
                out[i] += 1;
                return (out, false);
            }
        }
        out.insert(0, b'1');
        return (out, true);
    }
    (out, false)
}
/// `toFixed` for a number that is not negative and below 10^21.
pub fn to_fixed(n: f64, places: usize) -> String {
    let next = format!("{n:.*}", places + 1);
    if !next.ends_with('5') {
        return format!("{n:.places$}");
    }
    // It may be a tie, which goes up, so look at every digit there is.
    let exact = format!("{n:.1080}");
    let (whole, part) = exact.split_once('.').unwrap_or((&exact, ""));
    let digits = [whole.as_bytes(), part.as_bytes()].concat();
    let (out, carried) = round(&digits, whole.len() + places);
    let split = whole.len() + usize::from(carried);
    let text = String::from_utf8(out).unwrap_or_default();
    let (a, b) = text.split_at(split);
    if places == 0 {
        a.to_owned()
    } else {
        format!("{a}.{b}")
    }
}
/// The digits of a positive number, as many as asked, and the power of ten of the first.
fn digits(n: f64, count: usize) -> (String, i32) {
    let exact = format!("{n:.1100e}");
    let (text, power) = exact.split_once('e').unwrap_or((&exact, "0"));
    let all: Vec<u8> = text.bytes().filter(|b| *b != b'.').collect();
    let (mut out, carried) = round(&all, count);
    out.truncate(count);
    let power: i32 = power.parse().unwrap_or(0);
    (
        String::from_utf8(out).unwrap_or_default(),
        power + i32::from(carried),
    )
}
/// `toExponential`. Without a count, as many digits as are needed.
pub fn to_exponential(n: f64, places: Option<usize>) -> String {
    let sign = if n < 0.0 { "-" } else { "" };
    let n = n.abs();
    let (digits, power) = match places {
        Some(places) if n == 0.0 => ("0".repeat(places + 1), 0),
        Some(places) => digits(n, places + 1),
        None if n == 0.0 => ("0".into(), 0),
        None => {
            let (digits, power) = shortest(n);
            (String::from_utf8(digits).unwrap_or_default(), power)
        }
    };
    format!("{sign}{}", with_exponent(&digits, power))
}
pub fn to_precision(n: f64, count: usize) -> String {
    let sign = if n < 0.0 { "-" } else { "" };
    let n = n.abs();
    let (digits, power) = if n == 0.0 {
        ("0".repeat(count), 0)
    } else {
        digits(n, count)
    };
    let text = if power < -6 || power >= count as i32 {
        with_exponent(&digits, power)
    } else if power + 1 == count as i32 {
        digits
    } else if power >= 0 {
        let (a, b) = digits.split_at(power as usize + 1);
        format!("{a}.{b}")
    } else {
        format!("0.{}{digits}", "0".repeat((-power - 1) as usize))
    };
    format!("{sign}{text}")
}
/// `toString` in a base that is not ten. The part after the point ends when the digits tell
/// the number from its neighbors (Steele and White 1990).
pub fn to_radix(n: f64, base: u32) -> String {
    if !n.is_finite() {
        return to_text(n);
    }
    let sign = if n < 0.0 { "-" } else { "" };
    let n = n.abs();
    let mut part = n.fract();
    let mut out = vec![];
    let mut carry = 0.0;
    if part > 0.0 {
        let b = f64::from(base);
        let mut gap = ((n.next_up() - n) / 2.0).max(f64::from_bits(1));
        while part >= gap && out.len() < 1100 {
            part *= b;
            gap *= b;
            let digit = part.trunc();
            part -= digit;
            out.push(digit as u32);
            let up = part > 0.5 || part == 0.5 && digit as u32 % 2 == 1;
            if up && part + gap > 1.0 {
                // The next digit up is nearer, and may carry.
                carry = 1.0;
                while let Some(last) = out.pop() {
                    if last + 1 < base {
                        out.push(last + 1);
                        carry = 0.0;
                        break;
                    }
                }
                break;
            }
        }
    }
    let whole = crate::bigint::BigInt::from_f64(n.trunc() + carry).to_text(base);
    if out.is_empty() {
        return format!("{sign}{whole}");
    }
    let part: String = out
        .iter()
        .filter_map(|d| char::from_digit(*d, base))
        .collect();
    format!("{sign}{whole}.{part}")
}

/// The closest half to a double, as its bits.
pub fn to_half(n: f64) -> u16 {
    let sign = ((n.to_bits() >> 48) & 0x8000) as u16;
    let n = n.abs();
    if n.is_nan() {
        return 0x7E00;
    }
    if n >= 65520.0 {
        return sign | 0x7C00;
    }
    // One unit of the last place, which is fixed for the small ones.
    let power = if n < 6.103515625e-5 {
        -14
    } else {
        ((n.to_bits() >> 52) & 0x7FF) as i32 - 1023
    };
    let units = (n * 2f64.powi(10 - power)).round_ties_even() as u32;
    let bits = if n < 6.103515625e-5 {
        units
    } else {
        ((power + 14) as u32 * 1024) + units
    };
    sign | bits as u16
}
pub fn from_half(bits: u16) -> f64 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let part = f64::from(bits & 0x3FF);
    sign * match bits >> 10 & 31 {
        0 => part * 2f64.powi(-24),
        31 if part == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        power => (1024.0 + part) * 2f64.powi(i32::from(power) - 25),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_print_as_the_standard_says() {
        let cases = [
            (0.1 + 0.2, "0.30000000000000004"),
            (-0.0, "0"),
            (1e21, "1e+21"),
            (123456789012345680000.0, "123456789012345680000"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (5e-324, "5e-324"),
            (-1.25, "-1.25"),
        ];
        for (n, text) in cases {
            assert_eq!(to_text(n), text);
        }
    }
    #[test]
    fn ties_go_up() {
        assert_eq!(to_fixed(0.5, 0), "1");
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(1.45, 1), "1.4");
        assert_eq!(to_fixed(9.5, 0), "10");
        assert_eq!(to_precision(25.0, 1), "3e+1");
        assert_eq!(to_exponential(-1.25, Some(1)), "-1.3e+0");
    }
    #[test]
    fn halves_round_to_even() {
        assert_eq!(to_half(1.0), 0x3C00);
        assert_eq!(to_half(65519.0), 0x7BFF);
        assert_eq!(to_half(5.960464477539063e-8), 1);
        assert_eq!(from_half(1), 5.960464477539063e-8);
        assert_eq!(to_radix(0.5, 2), "0.1");
        assert_eq!(to_radix(255.0, 16), "ff");
    }
}
