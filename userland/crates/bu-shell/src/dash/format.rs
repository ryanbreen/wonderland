//! `echo` and `printf` of dash.
use super::ERROR;
use crate::{
    ast::Bytes,
    builtins::write_out,
    shell::{Flow, Shell},
};
use bu_bytes::find_byte;

/// Which escapes a text has.
#[derive(Clone, Copy, PartialEq)]
enum Escapes {
    /// Those of `echo` and `%b`, where `\c` ends the output.
    Argument,
    /// Those of a format, where `\0` counts as one of three digits.
    Format,
}

/// Read up to so many octal digits.
fn octal(text: &mut &[u8], most: usize) -> u8 {
    let len = text
        .iter()
        .take(most)
        .take_while(|b| matches!(b, b'0'..=b'7'));
    let len = len.count();
    let (digits, rest) = text.split_at(len);
    *text = rest;
    digits.iter().fold(0, |value: u8, b| {
        value.wrapping_mul(8).wrapping_add(b - b'0')
    })
}

/// Add the character of the escape after a backslash. False means that the
/// output ends here.
fn escape(out: &mut Bytes, text: &mut &[u8], escapes: Escapes) -> bool {
    let Some((&code, rest)) = text.split_first() else {
        out.push(b'\\');
        return true;
    };
    let byte = match code {
        b'a' => 7,
        b'b' => 8,
        b'e' => 27,
        b'f' => 12,
        b'n' => 10,
        b'r' => 13,
        b't' => 9,
        b'v' => 11,
        b'\\' => b'\\',
        b'c' if escapes == Escapes::Argument => return false,
        b'0' if escapes == Escapes::Argument => {
            *text = rest;
            out.push(octal(text, 3));
            return true;
        }
        b'0'..=b'7' => {
            out.push(octal(text, 3));
            return true;
        }
        _ => {
            // The backslash stays, and so does what follows.
            out.push(b'\\');
            return true;
        }
    };
    out.push(byte);
    *text = rest;
    true
}

/// Expand the escapes of an operand. False means that one ended the output.
fn expand(out: &mut Bytes, mut text: &[u8]) -> bool {
    while let Some(at) = find_byte(text, b'\\') {
        out.extend_from_slice(&text[..at]);
        text = &text[at + 1..];
        if !escape(out, &mut text, Escapes::Argument) {
            return false;
        }
    }
    out.extend_from_slice(text);
    true
}

pub fn echo(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let mut words = &args[1..];
    let newline = words.first().is_none_or(|word| word != b"-n");
    if !newline {
        words = &words[1..];
    }
    let mut out = Bytes::new();
    for (index, word) in words.iter().enumerate() {
        if index > 0 {
            out.push(b' ');
        }
        if !expand(&mut out, word) {
            return write_out(shell, b"echo", &out);
        }
    }
    out.extend(newline.then_some(b'\n'));
    write_out(shell, b"echo", &out)
}

/// The operands of a format, from the first to the last.
struct Values<'a> {
    all: std::slice::Iter<'a, Bytes>,
    /// Whether a number among them was wrong.
    failed: bool,
}

impl Values<'_> {
    fn text(&mut self) -> &[u8] {
        self.all.next().map_or(b"", Vec::as_slice)
    }

    /// The next operand as a number, or the character after a quote. READ gives
    /// a number and how much of the text it is.
    fn number<T>(
        &mut self,
        shell: &Shell,
        character: impl Fn(u8) -> T,
        read: impl Fn(&[u8]) -> (T, usize, bool),
    ) -> Option<T> {
        let text = self.all.next()?;
        if let Some((b'"' | b'\'', rest)) = text.split_first() {
            return Some(character(rest.first().copied().unwrap_or(0)));
        }
        let (value, len, fits) = read(text);
        let wrong = match len {
            _ if !fits => "Numerical result out of range",
            0 if !text.is_empty() => "expected numeric value",
            len if len < text.len() => "not completely converted",
            _ => return Some(value),
        };
        shell.error_about(text, wrong);
        self.failed = true;
        Some(value)
    }

    fn integer(&mut self, shell: &Shell, signed: bool) -> i64 {
        let value = self.number(shell, i64::from, |text| integer(text, signed));
        value.unwrap_or(0)
    }
}

/// How many blanks and signs a number starts with, and whether it is negative.
fn sign(text: &[u8]) -> (usize, bool) {
    let blanks = text
        .iter()
        .take_while(|b| matches!(b, b' ' | 9..=13))
        .count();
    match text.get(blanks) {
        Some(b'-') => (blanks + 1, true),
        Some(b'+') => (blanks + 1, false),
        _ => (blanks, false),
    }
}

/// Read an integer in the notation of C, with its length and whether it fits.
fn integer(text: &[u8], signed: bool) -> (i64, usize, bool) {
    let (start, negative) = sign(text);
    let rest = &text[start..];
    let hex = matches!(rest, [b'0', b'x' | b'X', digit, ..] if digit.is_ascii_hexdigit());
    let (base, skip) = match rest.first() {
        _ if hex => (16, 2),
        Some(b'0') => (8, 0),
        _ => (10, 0),
    };
    let mut value: Option<u64> = Some(0);
    let mut len = 0;
    for b in &rest[skip..] {
        let Some(digit) = char::from(*b).to_digit(base) else {
            break;
        };
        let more = |value: u64| value.checked_mul(base.into())?.checked_add(digit.into());
        value = value.and_then(more);
        len += 1;
    }
    if len == 0 {
        return (0, 0, true);
    }
    let len = start + skip + len;
    if !signed {
        let value = value.map(|value| {
            if negative {
                value.wrapping_neg()
            } else {
                value
            }
        });
        return (value.unwrap_or(u64::MAX) as i64, len, value.is_some());
    }
    let most = i64::MAX as u64 + u64::from(negative);
    let fits = value.is_some_and(|value| value <= most);
    let value = value.unwrap_or(most).min(most);
    let value = if negative {
        value.wrapping_neg()
    } else {
        value
    };
    (value as i64, len, fits)
}

/// Read a number with a fraction, with its length and whether it fits.
fn real(text: &[u8]) -> (f64, usize, bool) {
    let (start, negative) = sign(text);
    let rest = &text[start..];
    let (value, len) = magnitude(rest);
    if len == 0 {
        return (0.0, 0, true);
    }
    let fits = value.is_finite() || !rest[0].is_ascii_digit() && rest[0] != b'.';
    (if negative { -value } else { value }, start + len, fits)
}

/// The longest start of a text that is a number, without its sign.
fn magnitude(text: &[u8]) -> (f64, usize) {
    let lower = text.to_ascii_lowercase();
    for (name, value) in [
        (&b"infinity"[..], f64::INFINITY),
        (b"inf", f64::INFINITY),
        (b"nan", f64::NAN),
    ] {
        if lower.starts_with(name) {
            return (value, name.len());
        }
    }
    let digits = |from: usize, base: u32| {
        let rest = lower[from..].iter();
        rest.take_while(|b| char::from(**b).is_digit(base)).count()
    };
    let hex = lower.starts_with(b"0x");
    let (base, first) = if hex { (16, 2) } else { (10, 0) };
    let whole = digits(first, base);
    let mut end = first + whole;
    let mut part = 0;
    if lower.get(end) == Some(&b'.') {
        part = digits(end + 1, base);
        if whole + part > 0 {
            end += 1 + part;
        }
    }
    if whole + part == 0 {
        // The zero of `0x` is a number of its own.
        return (0.0, usize::from(hex));
    }
    let mantissa = end;
    let mut power = 0i32;
    if lower.get(end) == Some(if hex { &b'p' } else { &b'e' }) {
        let signs = usize::from(matches!(lower.get(end + 1), Some(b'+' | b'-')));
        let count = digits(end + 1 + signs, 10);
        if count > 0 {
            let start = end + 1;
            end = start + signs + count;
            let text = std::str::from_utf8(&lower[start..end]).ok();
            let negative = lower[start] == b'-';
            let most = if negative { -99_999 } else { 99_999 };
            power = text.and_then(|text| text.parse().ok()).unwrap_or(most);
        }
    }
    if !hex {
        let text = std::str::from_utf8(&lower[..end]).ok();
        return (text.and_then(|text| text.parse().ok()).unwrap_or(0.0), end);
    }
    let mut value = 0.0;
    let mut scale = power;
    let mut fraction = false;
    for b in &lower[first..mantissa] {
        match char::from(*b).to_digit(16) {
            Some(digit) => {
                value = value * 16.0 + f64::from(digit);
                scale -= if fraction { 4 } else { 0 };
            }
            None => fraction = true,
        }
    }
    (value * 2f64.powi(scale), end)
}

/// Put text in a field.
fn pad(out: &mut Bytes, text: &[u8], width: usize, left: bool) {
    let blanks = width.saturating_sub(text.len());
    if !left {
        out.resize(out.len() + blanks, b' ');
    }
    out.extend_from_slice(text);
    if left {
        out.resize(out.len() + blanks, b' ');
    }
}

/// Why the output ends before the format does.
enum End {
    /// `\c` in the operand of `%b`.
    Cut,
    Wrong,
}

/// Write the format once.
fn once(shell: &Shell, out: &mut Bytes, mut format: &[u8], values: &mut Values) -> Result<(), End> {
    while let Some((&first, rest)) = format.split_first() {
        format = rest;
        match first {
            b'\\' => {
                escape(out, &mut format, Escapes::Format);
                continue;
            }
            b'%' => {}
            _ => {
                out.push(first);
                continue;
            }
        }
        if let Some(rest) = format.strip_prefix(b"%") {
            out.push(b'%');
            format = rest;
            continue;
        }
        let start = format;
        let flags = format.iter().take_while(|b| b"#-+ 0".contains(b)).count();
        let mut spec = [b"%", &format[..flags]].concat();
        let mut left = format[..flags].contains(&b'-');
        format = &format[flags..];
        let size = |format: &mut &[u8], values: &mut Values| {
            if let Some(rest) = format.strip_prefix(b"*") {
                *format = rest;
                return values.integer(shell, true);
            }
            let len = format.iter().take_while(|b| b.is_ascii_digit()).count();
            let (digits, rest) = format.split_at(len);
            *format = rest;
            let digits = std::str::from_utf8(digits).ok();
            digits.and_then(|digits| digits.parse().ok()).unwrap_or(0)
        };
        let width = size(&mut format, values);
        if width < 0 {
            left = true;
            spec.push(b'-');
        }
        let width = usize::try_from(width.unsigned_abs()).unwrap_or(usize::MAX);
        let mut precision = None;
        if let Some(rest) = format.strip_prefix(b".") {
            format = rest;
            precision = usize::try_from(size(&mut format, values)).ok();
        }
        let Some((&kind, rest)) = format.split_first() else {
            shell.error(b"missing format character");
            return Err(End::Wrong);
        };
        format = rest;
        if width > 0 {
            spec.extend(width.to_string().as_bytes());
        }
        if let Some(precision) = precision {
            spec.extend(format!(".{precision}").as_bytes());
        }
        let spec = String::from_utf8(spec).unwrap_or_default() + &char::from(kind).to_string();
        let number = match kind {
            b'd' | b'i' => {
                let value = values.integer(shell, true);
                bu_fmt::number(&spec, &value.to_string())
            }
            b'o' | b'u' | b'x' | b'X' => {
                let value = values.integer(shell, false) as u64;
                bu_fmt::number(&spec, &value.to_string())
            }
            b'e' | b'E' | b'f' | b'F' | b'g' | b'G' | b'a' | b'A' => {
                let value = values.number(shell, f64::from, real).unwrap_or(0.0);
                bu_fmt::real(&spec, value)
            }
            b'c' => {
                let first = values.text().first().map_or(&[0][..], std::slice::from_ref);
                pad(out, first, width, left);
                continue;
            }
            b's' => {
                let text = values.text();
                let len = precision.unwrap_or(text.len()).min(text.len());
                pad(out, &text[..len], width, left);
                continue;
            }
            b'b' => {
                let mut text = Bytes::new();
                let whole = expand(&mut text, values.text());
                text.truncate(precision.unwrap_or(text.len()));
                pad(out, &text, width, left);
                if !whole {
                    return Err(End::Cut);
                }
                continue;
            }
            _ => {
                let used = start.len() - format.len();
                let shown = [b"%", &start[..used], b": invalid directive"].concat();
                shell.error(&shown);
                return Err(End::Wrong);
            }
        };
        let Some(number) = number else {
            shell.error(b"the field is too wide");
            return Err(End::Wrong);
        };
        out.extend(number.as_bytes());
    }
    Ok(())
}

pub fn printf(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let args = super::builtins::options(shell, args, b"")?.1;
    let Some((format, words)) = args.split_first() else {
        shell.error(b"usage: printf format [argument ...]");
        return Ok(ERROR);
    };
    let mut values = Values {
        all: words.iter(),
        failed: false,
    };
    let mut out = Bytes::new();
    let status = loop {
        let left = values.all.len();
        match once(shell, &mut out, format, &mut values) {
            Err(End::Wrong) => break ERROR,
            Err(End::Cut) => break values.failed.into(),
            Ok(()) => {}
        }
        // A format that takes none is written once.
        if values.all.len() == 0 || values.all.len() == left {
            break values.failed.into();
        }
    };
    Ok(write_out(shell, b"printf", &out)?.max(status))
}
