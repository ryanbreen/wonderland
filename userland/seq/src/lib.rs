//! Keep decimal operands exact through iteration. Only printf conversions
//! and hexadecimal input need the floating-point formatter.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_nls::Numbers;
use bu_num::Number;
use bu_opt::{Arg, Spec};
use bu_quote::Style::Locale;
use std::{
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};
const OPTIONS: &[Spec] = &[
    Spec::new("format", Some('f'), Arg::Required),
    Spec::new("separator", Some('s'), Arg::Required),
    Spec::new("equal-width", Some('w'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
/// Read a decimal or hexadecimal number without a loss.
pub fn decimal(s: &str) -> Option<Number> {
    if let Some((x, len)) = bu_fmt::hex_prefix(s) {
        return (len == s.len())
            .then(|| x.to_string().parse().ok())
            .flatten();
    }
    if let Some((m, e)) = s.split_once(['e', 'E']) {
        let n: Number = m.parse().ok()?;
        let exponent: i64 = e.parse().ok()?;
        if exponent.unsigned_abs() > 10000 {
            return None;
        }
        let scale = n.scale().saturating_add_signed(-exponent as isize);
        let power: Number = "10".parse().ok()?;
        let factor = power.pow(exponent, scale).ok()?;
        return Some(n.mul(&factor, scale).rescale(scale));
    }
    s.parse().ok()
}
struct Format {
    left: Vec<u8>,
    spec: String,
    right: Vec<u8>,
}
fn quote(s: &[u8]) -> String {
    String::from_utf8(Locale.quote_bytes(s)).expect("locale quoting escapes malformed bytes")
}
impl Format {
    fn parse(s: &[u8]) -> Result<Self, String> {
        let mut left = Vec::new();
        let mut part = Vec::new();
        let mut spec = None;
        let mut it = s.iter().copied().peekable();
        while let Some(c) = it.next() {
            if c != b'%' {
                part.push(c);
                continue;
            }
            if it.next_if_eq(&b'%').is_some() {
                part.push(b'%');
                continue;
            }
            if spec.is_some() {
                return Err(format!("format {} has too many % directives", quote(s)));
            }
            left = std::mem::take(&mut part);
            let mut field = "%".to_owned();
            while let Some(c) = it.next_if(|c| b"-+ #0'.123456789".contains(c)) {
                field.push(char::from(c))
            }
            it.next_if_eq(&b'L');
            let kind = char::from(it.next().ok_or("format string ends in %")?);
            field.push(kind);
            if !"aAeEfFgG".contains(kind) || bu_fmt::number(&field, "0").is_none() {
                return Err(format!("format {} has unknown %{kind} directive", quote(s)));
            }
            spec = Some(field);
        }
        Ok(Self {
            left,
            spec: spec.ok_or_else(|| format!("format {} has no % directive", quote(s)))?,
            right: part,
        })
    }
}
fn fixed(n: &Number, scale: usize) -> String {
    let mut s = n.rescale(scale).to_string();
    if n.is_zero() && scale > 0 {
        s.push('.');
        s.push_str(&"0".repeat(scale))
    }
    if s.starts_with('.') {
        s.insert(0, '0')
    } else if s.starts_with("-.") {
        s.insert(1, '0')
    }
    s
}
/// Add to decimal digits. What does not fit in them is left.
#[inline]
fn add_within(digits: &mut [u8], mut more: u64) -> u64 {
    for digit in digits.iter_mut().rev() {
        if more == 0 {
            break;
        }
        // MORE itself can be too large for another digit.
        let sum = (more % 10) as u8 + (*digit - b'0');
        *digit = b'0' + sum % 10;
        more = more / 10 + u64::from(sum / 10);
    }
    more
}
/// Add to the decimal digits that begin at `start` and go on to the end.
fn add(text: &mut Vec<u8>, start: usize, more: u64) {
    let mut more = add_within(&mut text[start..], more);
    while more > 0 {
        text.insert(start, b'0' + (more % 10) as u8);
        more /= 10;
    }
}

/// So many numbers after one another have the same last digits as those after them.
const BLOCK: u64 = 1000;
const SAME: usize = 3;

/// Write each number from `first` through `last`, with `sep` between them. The next one comes from
/// the digits of the last one, which is quicker than to divide it into digits again. A whole
/// block comes from the one before, without its last digits.
pub fn count(
    out: &mut impl Write,
    sep: &[u8],
    (first, step, last): (u64, u64, u64),
    width: usize,
) -> io::Result<()> {
    // How many come after the first one.
    let mut left = (last - first) / step;
    let last = u128::from(last - (last - first) % step);
    let mut text = [sep, format!("{first:0width$}").as_bytes()].concat();
    out.write_all(&text[sep.len()..])?;
    add(&mut text, sep.len(), step);
    let mut block = Vec::new();
    while left > 0 {
        block.clear();
        let len = text.len();
        let mut lines = 0;
        while lines < left.min(BLOCK) && text.len() == len {
            block.extend_from_slice(&text);
            lines += 1;
            add(&mut text, sep.len(), step);
        }
        out.write_all(&block)?;
        left -= lines;
        if lines < BLOCK {
            continue;
        }
        // The numbers of a block have one length.
        let digits = (len - sep.len()) as u32;
        let limit = 10_u128.checked_pow(digits).unwrap_or(u128::MAX);
        let step = u128::from(step);
        while left >= BLOCK && last - u128::from(left - BLOCK) * step < limit {
            for line in block.chunks_exact_mut(len) {
                add_within(&mut line[sep.len()..len - SAME], step as u64);
            }
            out.write_all(&block)?;
            left -= BLOCK;
        }
        text.clear();
        text.extend_from_slice(&block[block.len() - len..]);
        add(&mut text, sep.len(), step as u64);
    }
    out.write_all(b"\n")
}

#[test]
fn blocks_have_the_numbers_one_by_one() {
    for (first, step, last, width) in [
        (1, 1, 1, 0),
        (0, 1, 12_345, 0),
        (1, 1, 10_000, 5),
        (995, 1, 101_010, 0),
        (7, 3, 99_999, 0),
        (98, 99, 1_234_567, 9),
        (1, 1000, 3_000_000, 0),
        (5, 123_456_789, 999_999_999_999, 0),
        (u64::MAX - 5_000, 1, u64::MAX, 0),
        (u64::MAX - 5_000, 7, u64::MAX, 24),
        (0, u64::MAX, u64::MAX, 0),
        (9, u64::MAX - 9, u64::MAX, 0),
        (1, u64::MAX, u64::MAX, 0),
    ] {
        for sep in ["\n", "", ", "] {
            let mut out = Vec::new();
            count(&mut out, sep.as_bytes(), (first, step, last), width).unwrap();
            let numbers = (u128::from(first)..=last.into()).step_by(step as usize);
            let numbers: Vec<_> = numbers.map(|n| format!("{n:0width$}")).collect();
            let expected = numbers.join(sep) + "\n";
            assert!(out == expected.as_bytes(), "{first} {step} {last}");
        }
    }
}
/// Write an infinite number again and again.
fn endless(negative: bool, sep: &[u8]) -> Result<ExitCode, String> {
    let word = if negative { "-inf" } else { "inf" };
    let result = bu_diag::stdout(|out| {
        out.write_all(word.as_bytes())?;
        loop {
            out.write_all(sep)?;
            out.write_all(word.as_bytes())?;
        }
    });
    Ok(Diagnostics("seq").finish(result, 0))
}

fn run(argv: impl Iterator<Item = std::ffi::OsString>) -> Result<ExitCode, String> {
    let d = Diagnostics("seq");
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::parse_native(OPTIONS, &args, true, |s| {
        s.get(1).is_some_and(|b| b.is_ascii_digit() || *b == b'.')
            || s.eq_ignore_ascii_case(b"-inf")
            || s.eq_ignore_ascii_case(b"-infinity")
    }) {
        Ok(p) => p,
        Err(e) => return Ok(d.usage_os(&e, 1)),
    };
    let mut fmt = None;
    let mut sep: &[u8] = b"\n";
    let mut equal = false;
    for o in parsed.options {
        match o.name {
            "help" => return Ok(d.help(HELP, 0)),
            "version" => return Ok(d.version(env!("CARGO_PKG_VERSION"), 0)),
            "format" => fmt = o.value,
            "separator" => sep = o.value.unwrap().as_bytes(),
            _ => equal = true,
        }
    }
    match parsed.operands.as_slice() {
        [] => return Err("missing operand".into()),
        [_, _, _, extra, ..] => {
            return Err(format!("extra operand {}", quote(extra.as_bytes())));
        }
        _ => (),
    }
    let mut fmt = match fmt.map(|text| Format::parse(text.as_bytes())).transpose() {
        Ok(fmt) => fmt,
        Err(message) => return Ok(d.error(message, 1)),
    };
    if equal && fmt.is_some() {
        return Err("format string may not be specified when printing equal width strings".into());
    }
    let numbers = Numbers::current();
    let words: Vec<_> = parsed
        .operands
        .iter()
        .map(|s| {
            s.to_str()
                .map(|s| (s, numbers.plain(s)))
                .ok_or_else(|| format!("invalid floating point argument: {}", quote(s.as_bytes())))
        })
        .collect::<Result<_, _>>()?;
    let (first, step, last): (&str, &str, &str) = match &words[..] {
        [(_, a), (_, b), (_, end), ..] => (a, b, end),
        [(_, a), (_, end)] => (a, "1", end),
        [(_, end)] => ("1", "1", end),
        [] => return Err("missing operand".into()),
    };
    // A message has the operand as it was given.
    let given = |s: &str| {
        let word = words.iter().find(|(_, plain)| plain == s);
        Locale.quote(word.map_or(s, |(word, _)| word))
    };
    let parse = |s: &str| {
        decimal(s.trim_start())
            .ok_or_else(|| format!("invalid floating point argument: {}", given(s)))
    };
    let infinite = |s: &str| {
        matches!(
            s.trim_start_matches(['+', '-'])
                .to_ascii_lowercase()
                .as_str(),
            "inf" | "infinity"
        )
    };
    for word in [first, step, last] {
        if word
            .trim_start_matches(['+', '-'])
            .eq_ignore_ascii_case("nan")
        {
            let name = quote(b"not-a-number");
            return Err(format!("invalid {name} argument: {}", given(word)));
        }
        if !infinite(word) {
            parse(word)?;
        }
    }
    let single = infinite(step);
    let by = if single {
        parse(if step.starts_with('-') { "-1" } else { "1" })?
    } else {
        parse(step)?
    };
    if by.is_zero() {
        return Err(format!("invalid Zero increment value: {}", given(step)));
    }
    let end = if infinite(last) {
        if last.starts_with('-') != by.is_negative() {
            return Ok(ExitCode::SUCCESS);
        }
        None
    } else {
        Some(parse(last)?)
    };
    if infinite(first) {
        if first.starts_with('-') == by.is_negative() && end.is_some() {
            return Ok(ExitCode::SUCCESS);
        }
        // It stays what it is, whatever is added to it.
        return endless(first.starts_with('-'), sep);
    }
    let mut x = parse(first)?;
    let hex = |s: &str| bu_fmt::hex_prefix(s.trim_start()).is_some();
    // The digits after the point of such a number are not known.
    if fmt.is_none()
        && [first, step, last]
            .iter()
            .any(|s| hex(s) && s.contains(['.', 'p', 'P']))
    {
        fmt = Some(Format::parse(b"%g")?);
    }
    let scale = x.scale().max(by.scale());
    let width = if equal {
        // Parsing loses leading zeroes and the sign of negative zero.
        // Move the decimal point before counting the output columns.
        let columns = |word: &str, value: &Number| {
            if hex(word) {
                // As in the original, only a decimal operand sets the width.
                return 0;
            }
            let word = word.trim_start();
            let sign = usize::from(word.starts_with('-'));
            let digits = word.trim_start_matches(['+', '-']);
            let (mantissa, exponent) = digits
                .split_once(['e', 'E'])
                .map_or((digits, 0), |(m, e)| (m, e.parse::<isize>().unwrap_or(0)));
            let whole = mantissa.find('.').unwrap_or(mantissa.len());
            let fraction = scale + usize::from(scale != 0);
            fixed(value, scale)
                .len()
                .max(sign + whole.saturating_add_signed(exponent).max(1) + fraction)
        };
        columns(first, &x).max(end.as_ref().map_or(0, |n| columns(last, n)))
    } else {
        0
    };
    // Integer progressions can exceed the exact range of binary64.
    let floating = fmt
        .as_ref()
        .filter(|_| scale != 0 || end.as_ref().is_some_and(|n| n.scale() != 0))
        .and_then(|_| {
            let as_float = |n: &Number| n.to_string().parse::<f64>().ok().filter(|v| v.is_finite());
            let (a, b, z) = (as_float(&x)?, as_float(&by)?, as_float(end.as_ref()?)?);
            (b != 0.0).then_some((a, b, z))
        });
    Ok(d.finish(
        bu_diag::stdout(|out| {
            // Common positive integer sequences need no big-number allocations.
            if fmt.is_none() && !single && scale == 0 && !first.starts_with('-') {
                if let (Ok(a), Ok(b), Ok(z)) = (
                    first.parse::<u64>(),
                    step.parse::<u64>(),
                    last.parse::<u64>(),
                ) {
                    if a > z {
                        return Ok(());
                    }
                    return count(out, sep, (a, b, z), width);
                }
            }
            // Up to there binary64 has all integers, and so has the last one with a step more.
            let small = |n: &Number| {
                let n = n.to_i64().filter(|n| n.unsigned_abs() < 1 << 51)?;
                (scale == 0).then_some(n)
            };
            let mut whole = fmt.as_ref().and_then(|_| {
                let end = end.as_ref().filter(|n| n.scale() == 0);
                Some((small(&x)?, small(&by)?, small(end?)?))
            });
            let mut index = 0u64;
            let mut previous = String::new();
            loop {
                let negative_zero = index == 0 && x.is_zero() && first.starts_with('-');
                let mut final_field = false;
                let value = if let Some((a, b, z)) = floating {
                    let v = if index == 0 { a } else { a + b * index as f64 };
                    if (b < 0.0 && v < z) || (b > 0.0 && v > z) {
                        if index == 0 {
                            break;
                        }
                        final_field = true;
                    }
                    Some(v)
                } else if let Some((n, by, end)) = whole {
                    if if by < 0 { n < end } else { n > end } {
                        break;
                    }
                    Some(n as f64)
                } else {
                    if end
                        .as_ref()
                        .is_some_and(|n| if by.is_negative() { x < *n } else { x > *n })
                    {
                        break;
                    }
                    None
                };
                if let Some(f) = &fmt {
                    let input = || {
                        if negative_zero {
                            "-0".into()
                        } else {
                            value.map_or_else(|| x.to_string(), |v| v.to_string())
                        }
                    };
                    let field = match value.filter(|v| !negative_zero && v.abs() < 9e15) {
                        Some(v) => bu_fmt::real(&f.spec, v),
                        None => bu_fmt::number(&f.spec, &input()),
                    };
                    let field = field.ok_or_else(|| io::Error::other("invalid conversion"))?;
                    if final_field {
                        // One rounded step can overshoot a decimal endpoint.
                        let z = floating.unwrap().2;
                        if previous == field || field.parse::<f64>().ok() != Some(z) {
                            break;
                        }
                    }
                    if index != 0 {
                        out.write_all(sep)?;
                    }
                    out.write_all(&f.left)?;
                    if numbers.is_plain() {
                        out.write_all(field.as_bytes())?;
                    } else {
                        let field = bu_fmt::number_in(&f.spec, &input(), &numbers);
                        out.write_all(&field.unwrap_or_default())?;
                    }
                    out.write_all(&f.right)?;
                    previous = field;
                } else {
                    if index != 0 {
                        out.write_all(sep)?;
                    }
                    let mut s = fixed(&x, scale);
                    if negative_zero {
                        s.insert(0, '-');
                    }
                    let body = s.strip_prefix('-').unwrap_or(&s);
                    if body.len() != s.len() {
                        out.write_all(b"-")?
                    }
                    bu_io::pad(out, b'0', width.saturating_sub(s.len()))?;
                    out.write_all(&numbers.localize(body.as_bytes(), false))?;
                }
                index += 1;
                if single || final_field {
                    break;
                }
                if let Some((n, by, _)) = &mut whole {
                    *n += *by;
                } else if floating.is_none() {
                    x = x.add(&by);
                }
            }
            if index != 0 {
                out.write_all(b"\n")?
            }
            Ok(())
        }),
        0,
    ))
}
const HELP: &str = "Usage: seq [OPTION]... [FIRST [STEP]] LAST
Count from FIRST (default 1) by STEP (default 1) through LAST.
  -w, --equal-width     pad with zeros
  -s, --separator TEXT  place TEXT between numbers
  -f, --format FORMAT   use one floating-point conversion
";
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let d = Diagnostics("seq");
    if let Err(e) = bu_sys::default_sigpipe() {
        return d.error(e, 1);
    }
    run(argv).unwrap_or_else(|e| d.usage(e, 1))
}
