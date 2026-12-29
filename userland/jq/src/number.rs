//! Numbers. One that a program only passes on keeps its digits, in the form that the General
//! Decimal Arithmetic Specification (version 1.70, "to-scientific-string") gives it. What is
//! calculated is an IEEE 754 double.
use crate::value::Value;
use std::cmp::Ordering;
use std::io::Write;

/// The digits that a double is made from. More are rounded to so many first.
const PRECISION: usize = 17;
/// The largest power of ten that a written number may have.
const LARGEST: i64 = 999_999_999;

/// A number as it is written: its digits without the point, and the power of ten that they are
/// to be multiplied with.
struct Decimal<'a> {
    negative: bool,
    whole: &'a [u8],
    fraction: &'a [u8],
    exponent: i64,
}
impl<'a> Decimal<'a> {
    fn read(text: &'a [u8]) -> Option<Self> {
        let (negative, text) = match text {
            [b'-', rest @ ..] => (true, rest),
            [b'+', rest @ ..] => (false, rest),
            _ => (false, text),
        };
        let digits = |text: &[u8]| text.iter().take_while(|byte| byte.is_ascii_digit()).count();
        let (whole, mut rest) = text.split_at(digits(text));
        let mut fraction: &[u8] = &[];
        if let [b'.', after @ ..] = rest {
            (fraction, rest) = after.split_at(digits(after));
        }
        let mut exponent = 0i64;
        if let [b'e' | b'E', power @ ..] = rest {
            let (sign, power) = match power {
                [b'-', power @ ..] => (-1, power),
                [b'+', power @ ..] => (1, power),
                _ => (1, power),
            };
            if power.is_empty() || digits(power) != power.len() {
                return None;
            }
            for digit in power {
                exponent = exponent.saturating_mul(10).saturating_add(i64::from(digit - b'0'));
            }
            // Far from any limit, and still small enough to add to.
            exponent = sign * exponent.min(1 << 50);
            rest = &[];
        }
        let exponent = exponent - fraction.len() as i64;
        let any = whole.len() + fraction.len() > 0;
        (any && rest.is_empty()).then_some(Self { negative, whole, fraction, exponent })
    }
    /// The digits without zeros before them, but at least one.
    fn digits(&self) -> Vec<u8> {
        let digits = self.whole.iter().chain(self.fraction).copied();
        let mut digits: Vec<_> = digits.skip_while(|digit| *digit == b'0').collect();
        if digits.is_empty() {
            digits.push(b'0');
        }
        digits
    }
}

/// Write DIGITS * 10^EXPONENT. If it is not to be plain, POWER writes the power of ten.
fn layout(out: &mut Vec<u8>, digits: &[u8], exponent: i64, power: Option<fn(&mut Vec<u8>, i64)>) {
    let point = digits.len() as i64 + exponent;
    if let Some(power) = power {
        out.push(digits[0]);
        if digits.len() > 1 {
            out.push(b'.');
            out.extend_from_slice(&digits[1..]);
        }
        power(out, point - 1);
    } else if point <= 0 {
        out.extend_from_slice(b"0.");
        out.extend(std::iter::repeat_n(b'0', -point as usize));
        out.extend_from_slice(digits);
    } else if point as usize >= digits.len() {
        out.extend_from_slice(digits);
        out.extend(std::iter::repeat_n(b'0', point as usize - digits.len()));
    } else {
        out.extend_from_slice(&digits[..point as usize]);
        out.push(b'.');
        out.extend_from_slice(&digits[point as usize..]);
    }
}

/// The number that a word is, or nothing if it is none.
#[inline]
pub fn canonical(word: &[u8]) -> Option<Value> {
    let (negative, digits) = match word {
        [b'-', digits @ ..] => (true, digits),
        _ => (false, word),
    };
    let whole = digits.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let zero = digits.first() == Some(&b'0');
    if whole == digits.len() && (1..=15).contains(&whole) && (!zero || whole == 1) {
        let number = digits.iter().fold(0u64, |n, digit| n * 10 + u64::from(digit - b'0')) as f64;
        return Some(Value::Number(if negative { -number } else { number }));
    }
    // Most others are as they should be too: 1.5, 0.25.
    if whole > 0 && (!zero || whole == 1) && digits.get(whole) == Some(&b'.') {
        let fraction = &digits[whole + 1..];
        let tiny = zero && fraction.iter().take(6).all(|digit| *digit == b'0');
        if !tiny && !fraction.is_empty() && fraction.iter().all(u8::is_ascii_digit) {
            return std::str::from_utf8(word).ok().map(Value::written);
        }
    }
    rewritten(word)
}

fn rewritten(word: &[u8]) -> Option<Value> {
    let infinity = |negative| if negative { f64::NEG_INFINITY } else { f64::INFINITY };
    let Some(number) = Decimal::read(word) else {
        let (negative, name) = match word {
            [b'-', name @ ..] => (true, name),
            [b'+', name @ ..] => (false, name),
            _ => (false, word),
        };
        if name.eq_ignore_ascii_case(b"nan") || name.eq_ignore_ascii_case(b"snan") {
            return Some(Value::Number(f64::NAN));
        }
        let infinite = name.eq_ignore_ascii_case(b"infinity") || name.eq_ignore_ascii_case(b"inf");
        return infinite.then_some(Value::Number(infinity(negative)));
    };
    let digits = number.digits();
    let highest = number.exponent + digits.len() as i64 - 1;
    if highest > LARGEST && digits != b"0" {
        return Some(Value::Number(infinity(number.negative)));
    }
    if highest.abs() > LARGEST {
        return Some(Value::Number(if number.negative { -0.0 } else { 0.0 }));
    }
    let mut out = Vec::with_capacity(word.len() + 4);
    if number.negative {
        out.push(b'-');
    }
    let plain = number.exponent <= 0 && highest >= -6;
    let power: fn(&mut Vec<u8>, i64) = |out, power| {
        let _ = write!(out, "E{power:+}");
    };
    layout(&mut out, &digits, number.exponent, (!plain).then_some(power));
    std::str::from_utf8(&out).ok().map(Value::written)
}

/// The double for a canonical text.
pub fn parse(text: &str) -> f64 {
    if text.len() > PRECISION {
        if let Some(number) = Decimal::read(text.as_bytes()) {
            let mut digits = number.digits();
            if digits.len() > PRECISION {
                let rest = digits.split_off(PRECISION);
                let mut rounded = digits.iter().fold(0u64, |n, d| n * 10 + u64::from(d - b'0'));
                let more = rest[1..].iter().any(|digit| *digit != b'0') || rounded % 2 == 1;
                rounded += u64::from(rest[0] > b'5' || rest[0] == b'5' && more);
                let sign = if number.negative { "-" } else { "" };
                let power = number.exponent + rest.len() as i64;
                return format!("{sign}{rounded}e{power}").parse().unwrap_or(f64::NAN);
            }
        }
    }
    text.parse().unwrap_or(f64::NAN)
}

/// The order of doubles, where nan comes before all others.
#[inline]
pub fn order(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or_else(|| b.is_nan().cmp(&a.is_nan()))
}

/// The order of two canonical texts whose doubles are equal.
pub fn order_digits(a: &[u8], b: &[u8]) -> Ordering {
    let (Some(a), Some(b)) = (Decimal::read(a), Decimal::read(b)) else {
        return Ordering::Equal;
    };
    let (x, y) = (a.digits(), b.digits());
    let sign = |number: &Decimal, digits: &[u8]| match digits {
        b"0" => 0,
        _ if number.negative => -1,
        _ => 1,
    };
    let (sign, other) = (sign(&a, &x), sign(&b, &y));
    if sign != other || sign == 0 {
        return sign.cmp(&other);
    }
    let highest = |number: &Decimal, digits: &[u8]| number.exponent + digits.len() as i64;
    let length = x.len().max(y.len());
    let padded = |digits: &[u8]| {
        let zeros = std::iter::repeat_n(b'0', length - digits.len());
        digits.iter().copied().chain(zeros).collect::<Vec<_>>()
    };
    let size = highest(&a, &x).cmp(&highest(&b, &y)).then_with(|| padded(&x).cmp(&padded(&y)));
    if a.negative {
        size.reverse()
    } else {
        size
    }
}

/// Write a double with the fewest digits that give it again. JSON has no nan and no infinity,
/// so they are null and the largest number.
pub fn write(out: &mut Vec<u8>, number: f64) {
    if number.is_nan() {
        return out.extend_from_slice(b"null");
    }
    if number.is_sign_negative() {
        out.push(b'-');
    }
    let size = number.abs().min(f64::MAX);
    if size < 1e16 && size.trunc() == size {
        let mut digits = [0; 20];
        let mut at = digits.len();
        let mut rest = size as u64;
        while at == digits.len() || rest > 0 {
            at -= 1;
            digits[at] = b'0' + (rest % 10) as u8;
            rest /= 10;
        }
        return out.extend_from_slice(&digits[at..]);
    }
    let text = format!("{size:e}");
    let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
    let digits: Vec<_> = digits.bytes().filter(|byte| *byte != b'.').collect();
    let point = power.parse::<i64>().unwrap_or(0) + 1;
    let count = digits.len() as i64;
    let plain = point > -4 && point <= count + 15;
    let power: fn(&mut Vec<u8>, i64) = |out, power| {
        let sign = if power < 0 { '-' } else { '+' };
        let _ = write!(out, "e{sign}{:02}", power.abs());
    };
    layout(out, &digits, point - count, (!plain).then_some(power));
}

#[test]
fn written_numbers_keep_their_digits() {
    let text = |word: &str| {
        let mut out = Vec::new();
        match canonical(word.as_bytes())? {
            Value::Number(number) => write(&mut out, number),
            value => out.extend_from_slice(value.digits()?),
        }
        String::from_utf8(out).ok()
    };
    for (word, canonical) in [
        ("1.000", "1.000"),
        ("1e2", "1E+2"),
        ("100e-2", "1.00"),
        ("0.0000001", "1E-7"),
        ("0.000001", "0.000001"),
        ("0.0000000", "0E-7"),
        ("-0.0", "-0.0"),
        ("-0", "-0"),
        ("0e10", "0E+10"),
        ("00012", "12"),
        ("+.5", "0.5"),
        ("5.", "5"),
        ("12e30", "1.2E+31"),
        ("10000000000000000", "10000000000000000"),
        ("-inf", "-1.7976931348623157e+308"),
        ("sNaN", "null"),
        ("1e1000000000", "1.7976931348623157e+308"),
    ] {
        assert_eq!(text(word).as_deref(), Some(canonical), "{word}");
    }
    for word in ["", "-", ".", "1e", "1e+", "1.2.3", "nan1", "0x10", "1 ", "--1", "e5"] {
        assert_eq!(text(word), None, "{word}");
    }
}

#[test]
fn doubles_have_the_fewest_digits() {
    for (number, text) in [
        (1e15, "1000000000000000"),
        (1e16, "1e+16"),
        (2.5e16, "25000000000000000"),
        (123456789012345678.0, "123456789012345680"),
        (1e18 / 3.0, "333333333333333300"),
        (123456789012345678901234567890.0, "123456789012345680000000000000"),
        (1e-4, "0.0001"),
        (1.234e-5, "1.234e-05"),
        (5e-324, "5e-324"),
        (-1.5, "-1.5"),
        (0.1 + 0.2, "0.30000000000000004"),
    ] {
        let mut out = Vec::new();
        write(&mut out, number);
        assert_eq!(String::from_utf8(out).unwrap(), text);
    }
    // Rounded to 17 digits, and only then to a double.
    assert_eq!(parse("1.212997220033224538323640"), 1.2129972200332244);
    assert!(order_digits(b"100000000000000000001", b"1.00000000000000000002E+20").is_lt());
    assert!(order_digits(b"-1.0", b"-1.00").is_eq());
    assert!(order_digits(b"0", b"1E-1000").is_lt());
    assert!(order_digits(b"0", b"-1E-1000").is_gt());
}
