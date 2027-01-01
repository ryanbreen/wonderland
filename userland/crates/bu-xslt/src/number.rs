//! Numbers as text: by a pattern, for format-number(), and in a list, for xsl:number.
use crate::Fault;
use std::rc::Rc;

/// The signs of an xsl:decimal-format.
#[derive(Clone, Debug)]
pub struct Signs {
    pub point: char,
    pub group: char,
    pub minus: char,
    pub percent: char,
    pub mille: char,
    pub zero: char,
    pub digit: char,
    pub split: char,
    pub infinity: Rc<str>,
    pub nan: Rc<str>,
}
impl Default for Signs {
    fn default() -> Self {
        Self {
            point: '.',
            group: ',',
            minus: '-',
            percent: '%',
            mille: '\u{2030}',
            zero: '0',
            digit: '#',
            split: ';',
            infinity: "Infinity".into(),
            nan: "NaN".into(),
        }
    }
}
/// The pattern for numbers of one sign.
#[derive(Clone, Debug, Default, PartialEq)]
struct Part {
    before: String,
    behind: String,
    /// The least digits in front of the point, and the least and the most behind it.
    whole: usize,
    least: usize,
    most: usize,
    /// How many digits are in a group, or none.
    group: usize,
    factor: u32,
}
fn part(text: &mut std::iter::Peekable<std::str::Chars<'_>>, signs: &Signs) -> Option<Part> {
    let mut out = Part {
        factor: 1,
        ..Part::default()
    };
    let is_number = |c: char| [signs.digit, signs.zero, signs.group, signs.point].contains(&c);
    // In front of the digits, in them, and behind them.
    let mut stage = 0;
    let (mut has_point, mut has_digit, mut since_group) = (false, false, None);
    while let Some(c) = text.next_if(|c| *c != signs.split) {
        if is_number(c) {
            if stage == 2 {
                return None;
            }
            stage = 1;
            if c == signs.point {
                if has_point {
                    return None;
                }
                has_point = true;
            } else if c == signs.group {
                if has_point {
                    return None;
                }
                since_group = Some(0);
            } else {
                has_digit = true;
                let is_zero = c == signs.zero;
                if has_point {
                    if is_zero && out.least < out.most {
                        return None;
                    }
                    out.most += 1;
                    out.least += usize::from(is_zero);
                } else {
                    if !is_zero && out.whole > 0 {
                        return None;
                    }
                    out.whole += usize::from(is_zero);
                    since_group = since_group.map(|count| count + 1);
                }
            }
            continue;
        }
        if stage == 1 {
            stage = 2;
        }
        let side = if stage == 0 {
            &mut out.before
        } else {
            &mut out.behind
        };
        if c == '\'' {
            // What is in quotes means itself, and two quotes are one.
            if text.next_if_eq(&'\'').is_some() {
                side.push('\'');
                continue;
            }
            loop {
                match text.next()? {
                    '\'' if text.next_if_eq(&'\'').is_some() => side.push('\''),
                    '\'' => break,
                    c => side.push(c),
                }
            }
            continue;
        }
        if c == signs.percent {
            out.factor = 100;
        } else if c == signs.mille {
            out.factor = 1000;
        }
        side.push(c);
    }
    out.group = since_group.unwrap_or(0);
    if !has_digit && stage > 0 {
        return None;
    }
    Some(out)
}
/// format-number() with a pattern as that of DecimalFormat in JDK 1.1.
pub fn by_pattern(number: f64, pattern: &str, signs: &Signs) -> Result<String, Fault> {
    let wrong = || Fault(format!("the pattern \"{pattern}\" for a number is wrong"));
    let mut text = pattern.chars().peekable();
    let more = part(&mut text, signs).ok_or_else(wrong)?;
    let less = match text.next() {
        Some(_) => Some(part(&mut text, signs).ok_or_else(wrong)?),
        None => None,
    };
    if text.next().is_some() || more.most > 1000 || more.whole > 1000 {
        return Err(wrong());
    }
    if number.is_nan() {
        return Ok(signs.nan.to_string());
    }
    let is_less = number < 0.0;
    let mut out = String::new();
    let (before, behind) = match &less {
        Some(less) if is_less && (&less.before, &less.behind) != (&more.before, &more.behind) => {
            (&less.before, &less.behind)
        }
        _ => {
            if is_less {
                out.push(signs.minus);
            }
            (&more.before, &more.behind)
        }
    };
    out.push_str(before);
    if number.is_infinite() {
        out.push_str(&signs.infinity);
        out.push_str(behind);
        return Ok(out);
    }
    let value = number.abs() * f64::from(more.factor);
    let digits = rounded(value, more.most);
    let (whole, rest) = digits.split_once('.').unwrap_or((&digits, ""));
    let whole = whole.trim_start_matches('0');
    // A pattern without any 0 has one in front of the point.
    let least = more
        .whole
        .max(usize::from(more.least == 0 && more.most > 0));
    let missing = least.saturating_sub(whole.len());
    let own = |c: char| {
        let digit = c.to_digit(10).unwrap_or(0);
        char::from_u32(u32::from(signs.zero) + digit).unwrap_or(c)
    };
    let count = missing + whole.len();
    let rest = rest.as_bytes();
    let used = rest
        .iter()
        .rposition(|byte| *byte != b'0')
        .map_or(0, |at| at + 1);
    let used = used.max(more.least);
    if count == 0 && used == 0 {
        out.push(signs.zero);
    }
    for (at, c) in "0".repeat(missing).chars().chain(whole.chars()).enumerate() {
        let left = count - at;
        if at > 0 && more.group > 0 && left % more.group == 0 {
            out.push(signs.group);
        }
        out.push(own(c));
    }
    if used > 0 {
        out.push(signs.point);
        out.extend(rest[..used].iter().map(|byte| own(char::from(*byte))));
    }
    out.push_str(behind);
    Ok(out)
}

/// A number with as many digits behind the point. A half goes up.
fn rounded(value: f64, digits: usize) -> String {
    let scaled = value * 10f64.powi(digits.min(400) as i32);
    if scaled >= 9e15 {
        return format!("{value:.digits$}");
    }
    let text = format!("{:0>1$}", (scaled + 0.5).floor() as u64, digits + 1);
    match text.split_at(text.len() - digits) {
        (whole, "") => whole.into(),
        (whole, rest) => format!("{whole}.{rest}"),
    }
}

fn letters(mut number: u64, first: u8) -> String {
    let mut out = Vec::new();
    while number > 0 {
        number -= 1;
        out.push(first + (number % 26) as u8);
        number /= 26;
    }
    out.iter().rev().map(|byte| char::from(*byte)).collect()
}
fn roman(mut number: u64) -> Option<String> {
    const SIGNS: [(u64, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    if number == 0 || number > 5000 {
        return None;
    }
    let mut out = String::new();
    for (value, sign) in SIGNS {
        while number >= value {
            out.push_str(sign);
            number -= value;
        }
    }
    Some(out)
}
/// One number by its token.
fn one(number: f64, token: &str, group: Option<(&str, usize)>, out: &mut String) {
    let whole = number as u64;
    let fits = number >= 1.0 && number < 1e15;
    let written = match token {
        "a" if fits => Some(letters(whole, b'a')),
        "A" if fits => Some(letters(whole, b'A')),
        "i" if fits => roman(whole),
        "I" if fits => roman(whole).map(|text| text.to_uppercase()),
        _ => None,
    };
    if let Some(text) = written {
        out.push_str(&text);
        return;
    }
    if number.is_nan() || number.is_infinite() {
        out.push_str(&crate::xpath::text_of(number));
        return;
    }
    // The digits of another script begin at its zero.
    let last = token.chars().next_back().unwrap_or('1');
    let zero = match char::from_u32(u32::from(last).wrapping_sub(1)) {
        Some(zero) if last != '1' && is_zero(zero) => zero,
        _ => '0',
    };
    let is_digits = token.chars().rev().skip(1).all(|c| c == zero) && (last == '1' || zero != '0');
    let least = if is_digits {
        token.chars().count().min(1000)
    } else {
        1
    };
    let digits = format!("{:0least$.0}", number.abs());
    if number < 0.0 {
        out.push('-');
    }
    let count = digits.len();
    for (at, c) in digits.chars().enumerate() {
        if let Some((sign, size)) = group {
            if at > 0 && (count - at) % size == 0 {
                out.push_str(sign);
            }
        }
        let digit = c.to_digit(10).unwrap_or(0);
        out.push(char::from_u32(u32::from(zero) + digit).unwrap_or(c));
    }
}
/// The zeros of the scripts whose digits are ten in a row, in the first plane.
fn is_zero(c: char) -> bool {
    const ZEROS: [u32; 37] = [
        0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66, 0xde6,
        0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90,
        0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0,
        0xff10, 0x30,
    ];
    ZEROS.contains(&u32::from(c))
}
/// A list of numbers, by the format of section 7.7.1.
pub fn list(numbers: &[f64], format: &str, group: Option<(&str, usize)>) -> String {
    let format = if format.is_empty() { "1" } else { format };
    let mut tokens: Vec<(bool, &str)> = Vec::new();
    let mut rest = format;
    while let Some(first) = rest.chars().next() {
        let is_word = first.is_alphanumeric();
        let end = rest.find(|c: char| c.is_alphanumeric() != is_word);
        let (token, behind) = rest.split_at(end.unwrap_or(rest.len()));
        tokens.push((is_word, token));
        rest = behind;
    }
    let mut out = String::new();
    let start = usize::from(tokens.first().is_some_and(|(is_word, _)| !is_word));
    if start == 1 {
        out.push_str(tokens[0].1);
    }
    let words: Vec<usize> = (start..tokens.len()).filter(|at| tokens[*at].0).collect();
    for (at, number) in numbers.iter().enumerate() {
        let own = words.get(at).or(words.last()).copied();
        if at > 0 {
            // The mark in front of its own token, or a point if there is none.
            let mark = own.filter(|own| *own > start).map(|own| tokens[own - 1].1);
            out.push_str(mark.unwrap_or("."));
        }
        one(
            *number,
            own.map_or("1", |own| tokens[own].1),
            group,
            &mut out,
        );
    }
    if let Some((false, last)) = tokens.last() {
        if tokens.len() > 1 {
            out.push_str(last);
        }
    }
    out
}
