#![forbid(unsafe_code)]
use bu_bytes::{Charset, Unit};
use bu_diag::{Diagnostics, FAILURE, TROUBLE};
use bu_fmt::{
    escape::{self, Mode},
    Real,
};
use bu_nls::Numbers;
use bu_num::Quad;
use bu_opt::Info;
use bu_quote::Style;
use std::{
    env,
    ffi::OsString,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
    rc::Rc,
};

const DIAG: Diagnostics<'static> = Diagnostics("printf");
const RANGE: &str = "Numerical result out of range";
const HELP: &str = "Usage: printf FORMAT [VALUE]...\n\
Repeat FORMAT until all values are used. Supply widths and precisions with *\n\
or digits. Select an argument by number with %2$s, for example.\n\
Use %s for text, %c for one byte, %b to expand escapes, %q for shell quoting,\n\
%diouxX for integers, %aAeEfFgG for floats, and %% for a percent sign.\n\
Escapes include \\n, \\t, \\xHH, \\uHHHH and \\c (end output).\n\
Use --help or --version alone to display command information.\n";

fn invalid(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text.into())
}

fn decimal(input: &mut &[u8]) -> io::Result<usize> {
    let mut n = 0;
    while let Some(b'0'..=b'9') = input.first() {
        n = n * 10 + usize::from(input[0] - b'0');
        if n > 1_000_000 {
            return Err(invalid("field size too large"));
        }
        *input = &input[1..];
    }
    Ok(n)
}

fn position(input: &mut &[u8]) -> io::Result<Option<usize>> {
    let mut rest = *input;
    let n = decimal(&mut rest)?;
    if let Some(tail) = rest.strip_prefix(b"$") {
        *input = tail;
        return n
            .checked_sub(1)
            .map(Some)
            .ok_or_else(|| invalid("%0$: invalid conversion specification"));
    }
    Ok(None)
}

/// What a shell has for its built-in.
pub struct Shell<'a> {
    /// That of the variables of the shell.
    pub charset: Charset,
    pub numbers: Rc<Numbers>,
    /// Numbers with a point are doubles, as in the POSIX mode of bash.
    pub double: bool,
    pub bash: Option<Bash<'a>>,
}

/// What only the built-in of bash has. It also has `%(format)T`, `%Q`, and `%n`.
pub struct Bash<'a> {
    /// A time in seconds, in a format of strftime(3). The time -1 is now, and
    /// -2 is when the shell started.
    pub time: &'a dyn Fn(i64, &str) -> Vec<u8>,
    /// Write a message.
    pub report: &'a dyn Fn(&str),
    /// Remember how many bytes there are since the call without a name, for the variable of this
    /// name. False says that no variable can have it.
    pub count: &'a dyn Fn(Option<&[u8]>) -> bool,
}

// Separate counters allow an explicit index and a sequential conversion
// in the same pass. A new pass starts after the highest referenced value.
struct Arguments<'a> {
    values: &'a [OsString],
    next: usize,
    used: usize,
    failed: bool,
    shell: bool,
    double: bool,
    bash: Option<&'a Bash<'a>>,
    charset: Charset,
    numbers: &'a Numbers,
}

impl<'a> Arguments<'a> {
    fn get(&mut self, index: Option<usize>) -> Option<&'a [u8]> {
        let i = index.unwrap_or_else(|| {
            self.next += 1;
            self.next - 1
        });
        self.used = self.used.max(i + 1);
        self.values.get(i).map(|s| s.as_bytes())
    }

    /// A number with a point at the front of a text, its length, and whether it is out of
    /// range.
    fn real(&self, text: &str) -> (Box<dyn Real>, usize, bool) {
        let read = |text: &str| {
            let (value, rest, range): (Box<dyn Real>, _, _) = if self.double {
                let (value, rest, range) = Quad::read_double(text)?;
                (Box::new(value), rest, range)
            } else {
                let (value, rest, range) = Quad::read(text)?;
                (Box::new(value), rest, range)
            };
            Some((value, range, text.len() - rest.len()))
        };
        let read = |text: &str| match read(text) {
            Some((value, range, length)) => ((value, range), length),
            None => ((Box::new(0.) as Box<dyn Real>, false), 0),
        };
        let mut number = self.numbers.read(text, read);
        if !self.shell && number.1 != text.len() {
            // The original takes the form of the C locale too.
            let plain = read(text);
            if plain.1 > number.1 {
                number = plain;
            }
        }
        let ((value, range), length) = number;
        (value, length, range)
    }

    /// The value of an argument, which `read` reads as `integer` or `real` does.
    fn numeric<T>(
        &mut self,
        index: Option<usize>,
        read: impl Fn(&Self, &str) -> (T, usize, bool),
    ) -> T {
        let Some(bytes) = self.get(index) else {
            return read(self, "0").0;
        };
        if self.shell && matches!(bytes, b"'" | b"\"") {
            return read(self, "0").0;
        }
        let chunk = bytes.utf8_chunks().next();
        let arg = chunk.as_ref().map_or("", |v| v.valid());
        if bytes.len() > 1 && matches!(bytes[0], b'\'' | b'"') {
            let first = self.charset.units(&bytes[1..]).next();
            let code = match first {
                Some(Unit::Scalar(c)) => u32::from(c),
                _ => u32::from(bytes[1]),
            };
            let tail = &bytes[1 + first.map_or(1, Unit::width)..];
            if !tail.is_empty() && !self.shell && env::var_os("POSIXLY_CORRECT").is_none() {
                bu_io::send_held();
                let _ = io::stderr().lock().write_all(
                    &[
                        b"printf: warning: ".as_slice(),
                        tail,
                        b": character(s) following character constant have been ignored\n",
                    ]
                    .concat(),
                );
            }
            return read(self, &code.to_string()).0;
        }
        let text = arg.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
        let (value, n, range) = read(self, text);
        let reason = if n == 0 {
            "expected a numeric value"
        } else if range {
            RANGE
        } else if n != text.len() || arg.len() != bytes.len() {
            "value not completely converted"
        } else {
            return value;
        };
        if let Some(bash) = self.bash {
            let shown = String::from_utf8_lossy(bytes);
            if reason == RANGE {
                (bash.report)(&format!("warning: {shown}: {reason}"));
            } else if !bytes.is_empty() {
                self.failed = true;
                let kind = match bytes {
                    [b'0', b'x', ..] => "hex ",
                    [b'0', b'0'..=b'9', ..] => "octal ",
                    _ => "",
                };
                (bash.report)(&format!("{shown}: invalid {kind}number"));
            }
        } else {
            // A shell takes the nearest number, and goes on.
            self.failed |= !self.shell || reason != RANGE;
            DIAG.error(
                format_args!(
                    "{}: {reason}",
                    String::from_utf8(Style::Locale.quote_in(bytes, self.charset))
                        .expect("locale quoting escapes invalid bytes")
                ),
                1,
            );
        }
        value
    }

    fn whole(&mut self, index: Option<usize>, kind: char) -> String {
        let signed = matches!(kind, 'd' | 'i');
        self.numeric(index, |_, text| integer(text, signed))
    }

    fn size(&mut self, input: &mut &[u8]) -> io::Result<i32> {
        if let Some(rest) = input.strip_prefix(b"*") {
            *input = rest;
            let n = self.whole(position(input)?, 'd');
            n.parse::<i32>()
                .ok()
                .filter(|v| v.unsigned_abs() <= 1_000_000)
                .ok_or_else(|| invalid("field size too large"))
        } else {
            Ok(decimal(input)? as i32)
        }
    }

    /// The rest of `%(format)T`, after the parenthesis. Without its end,
    /// there is a warning, and it is text like any other.
    fn time(
        &mut self,
        bash: &Bash,
        input: &mut &[u8],
        index: Option<usize>,
    ) -> io::Result<Option<Vec<u8>>> {
        let mut depth = 0;
        let end = input.iter().position(|b| {
            depth += i32::from(*b == b'(') - i32::from(*b == b')');
            depth < 0
        });
        let after = end.and_then(|end| input.get(end + 1));
        let Some(end) = end.filter(|_| after == Some(&b'T')) else {
            let shown = after.map_or(String::new(), |&b| char::from(b).to_string());
            (bash.report)(&format!(
                "warning: `{shown}': invalid time format specification"
            ));
            return Ok(None);
        };
        let format = String::from_utf8_lossy(&input[..end]);
        *input = &input[end + 2..];
        let next = index.unwrap_or(self.next);
        let time = if next < self.values.len() {
            self.whole(index, 'd').parse().unwrap_or(-1)
        } else {
            self.get(index);
            -1
        };
        Ok(Some((bash.time)(time, &format)))
    }

    fn field(&mut self, out: &mut impl Write, input: &mut &[u8]) -> io::Result<bool> {
        let original = *input;
        let index = match position(input)? {
            // The built-in of bash has no `%2$s`.
            Some(_) if self.bash.is_some() => {
                return Err(invalid("`$': invalid format character"));
            }
            index => index,
        };
        let mut flags = String::new();
        while let Some((&flag, rest)) = input.split_first() {
            if !b"#0-+ '".contains(&flag) {
                break;
            }
            flags.push(char::from(flag));
            *input = rest;
        }
        let width = self.size(input)?;
        if width < 0 {
            flags.push('-')
        }
        let width = width.unsigned_abs() as usize;
        let precision = if let Some(rest) = input.strip_prefix(b".") {
            *input = rest;
            usize::try_from(self.size(input)?).ok()
        } else {
            None
        };
        if let (Some(rest), Some(bash)) = (input.strip_prefix(b"("), self.bash) {
            *input = rest;
            let Some(mut data) = self.time(bash, input, index)? else {
                out.write_all(b"%")?;
                out.write_all(&original[..original.len() - rest.len()])?;
                return Ok(true);
            };
            data.truncate(precision.unwrap_or(data.len()));
            pad(out, &data, width, flags.contains('-'))?;
            return Ok(true);
        }
        // All integer conversions already use the widest supported type.
        let mut sized = false;
        while input.first().is_some_and(|b| b"hlLjzt".contains(b)) {
            *input = &input[1..];
            sized = true;
        }
        let kind = if let Some((&b, rest)) = input.split_first() {
            *input = rest;
            char::from(b)
        } else {
            '\0'
        };
        let bash = self.bash.is_some();
        let bad = || {
            if bash && kind == '\0' {
                let spec = String::from_utf8_lossy(original);
                return invalid(format!("`%{spec}': missing format character"));
            }
            if bash {
                return invalid(format!("`{kind}': invalid format character"));
            }
            invalid(format!(
                "%{}: invalid conversion specification",
                std::str::from_utf8(&original[..original.len() - input.len()])
                    .map(str::to_owned)
                    .unwrap_or_else(|_| original[..original.len() - input.len()]
                        .escape_ascii()
                        .to_string())
            ))
        };
        let text = "bcqs".contains(kind);
        if !(self.shell && text)
            && (flags.contains('\'') && !self.shell && !"diufFgG".contains(kind)
                || sized && !self.shell && "bq".contains(kind)
                || flags.contains('#') && !"oxXaAeEfFgG".contains(kind)
                || flags.contains('0') && "cs".contains(kind)
                || precision.is_some() && kind == 'c')
        {
            return Err(bad());
        }
        let plain = flags.is_empty() && width == 0 && precision.is_none();
        let left = flags.contains('-');
        match kind {
            'b' | 'q' if self.shell || plain => {
                let value = self.get(index);
                // Most values have nothing to expand or to quote.
                let is_done = |value: &&[u8]| match kind {
                    'b' => bu_bytes::find_byte(value, b'\\').is_none(),
                    _ => is_simple(value),
                };
                if let Some(value) = value.filter(|_| plain).filter(is_done) {
                    out.write_all(value)?;
                    return Ok(true);
                }
                let mut data = Vec::new();
                let result = match value {
                    None if kind == 'q' && bash => {
                        data.extend(b"''");
                        Ok(true)
                    }
                    None => Ok(true),
                    Some(value) if kind == 'b' && bash => {
                        let report = self.bash.map(|bash| bash.report);
                        let own = Escapes {
                            kind: Escaped::Argument,
                            charset: self.charset,
                            report,
                        };
                        let (text, ended) = own.expand(value);
                        data = text;
                        Ok(!ended)
                    }
                    Some(value) if kind == 'b' => {
                        escape::expand(&mut data, value, Mode::Argument(self.charset))
                    }
                    Some(value) => {
                        data = if self.shell {
                            backslashes(value, self.charset)
                        } else {
                            Style::ShellEscape.quote_in(value, self.charset)
                        };
                        Ok(true)
                    }
                };
                data.truncate(precision.unwrap_or(data.len()));
                pad(out, &data, width, left)?;
                return result;
            }
            'Q' if bash => {
                let value = self.get(index).unwrap_or_default();
                let value = &value[..precision.unwrap_or(value.len()).min(value.len())];
                pad(out, &backslashes(value, self.charset), width, left)?;
            }
            'n' if bash => {
                let name = self.get(index).filter(|name| !name.is_empty());
                if name.is_some() && !self.bash.is_some_and(|bash| (bash.count)(name)) {
                    self.failed = true;
                    return Ok(false);
                }
            }
            'c' | 's' => {
                let value = self.get(index).unwrap_or_default();
                let data = if kind == 'c' {
                    value.get(..1).unwrap_or(b"\0")
                } else {
                    &value[..precision.unwrap_or(value.len()).min(value.len())]
                };
                pad(out, data, width, left)?;
            }
            // The value is written like this already.
            'd' | 'i' | 'u' if plain => out.write_all(self.whole(index, kind).as_bytes())?,
            // Only the digits, in a column.
            'd' | 'i' | 'u' | 'o' | 'x' | 'X'
                if precision.is_none() && flags.bytes().all(|flag| b"-0".contains(&flag)) =>
            {
                let decimal = self.whole(index, kind);
                let number = || decimal.parse::<u64>().ok();
                let text = match kind {
                    'o' => number().map(|n| format!("{n:o}")),
                    'x' => number().map(|n| format!("{n:x}")),
                    'X' => number().map(|n| format!("{n:X}")),
                    _ => None,
                };
                let text = text.unwrap_or(decimal);
                let (sign, digits) = text.split_at(usize::from(text.starts_with('-')));
                if left || !flags.contains('0') {
                    pad(out, text.as_bytes(), width, left)?;
                } else {
                    out.write_all(sign.as_bytes())?;
                    bu_io::pad(out, b'0', width.saturating_sub(text.len()))?;
                    out.write_all(digits.as_bytes())?;
                }
            }
            k if "diouxXaAeEfFgG".contains(k) => {
                let suffix = precision.map_or_else(String::new, |n| format!(".{n}"));
                let width = if width == 0 {
                    String::new()
                } else {
                    width.to_string()
                };
                let spec = format!("%{flags}{width}{suffix}{k}");
                let number = if "diouxX".contains(k) {
                    bu_fmt::number_in(&spec, &self.whole(index, k), self.numbers)
                } else {
                    let value = self.numeric(index, Self::real);
                    bu_fmt::real_in(&spec, &*value, self.numbers)
                };
                out.write_all(&number.ok_or_else(bad)?)?;
            }
            _ => return Err(bad()),
        }
        Ok(true)
    }
}

/// Where bash expands an escape. The three differ in a few of them.
#[derive(Clone, Copy, PartialEq)]
enum Escaped {
    Echo,
    Format,
    Argument,
}

struct Escapes<'a> {
    kind: Escaped,
    charset: Charset,
    report: Option<&'a dyn Fn(&str)>,
}

impl Escapes<'_> {
    /// Expand the escape after a backslash. True means that `\c` ends the
    /// output.
    fn one(&self, out: &mut Vec<u8>, input: &mut &[u8]) -> bool {
        let Some((&code, rest)) = input.split_first() else {
            out.push(b'\\');
            return false;
        };
        *input = rest;
        let mut digits = |base: u32, most: usize| {
            let digit = |b: &u8| char::from(*b).to_digit(base);
            let count = input.iter().take(most).map_while(digit).count();
            let value = input[..count].iter().filter_map(digit);
            let value = value.fold(0_u32, |value, digit| value.wrapping_mul(base) | digit);
            *input = &input[count..];
            (value, count)
        };
        let format = self.kind == Escaped::Format;
        let byte = match code {
            b'a' => 7,
            b'b' => 8,
            b'e' | b'E' => 27,
            b'f' => 12,
            b'n' => 10,
            b'r' => 13,
            b't' => 9,
            b'v' => 11,
            b'\\' => code,
            b'"' | b'\'' | b'?' if format => code,
            b'c' if !format => return true,
            b'0' if !format => digits(8, 3).0 as u8,
            b'0'..=b'7' if self.kind != Escaped::Echo => {
                let (value, count) = digits(8, 2);
                (u32::from(code - b'0') << (3 * count) | value) as u8
            }
            b'x' => match digits(16, 2) {
                (_, 0) => {
                    if let Some(report) = self.report {
                        report("missing hex digit for \\x");
                    }
                    out.push(b'\\');
                    code
                }
                (value, _) => value as u8,
            },
            b'u' | b'U' => {
                let (value, count) = digits(16, if code == b'u' { 4 } else { 8 });
                if count == 0 {
                    if let Some(report) = self.report {
                        report(&format!("missing unicode digit for \\{}", char::from(code)));
                    }
                    out.extend([b'\\', code]);
                } else {
                    unicode(out, value, self.charset);
                }
                return false;
            }
            _ => {
                out.push(b'\\');
                code
            }
        };
        out.push(byte);
        false
    }

    /// Expand the escapes of a text, up to one that ends the output.
    fn expand(&self, mut text: &[u8]) -> (Vec<u8>, bool) {
        let mut out = Vec::with_capacity(text.len());
        while let Some(n) = text.iter().position(|b| *b == b'\\') {
            out.extend(&text[..n]);
            text = &text[n + 1..];
            if self.one(&mut out, &mut text) {
                return (out, true);
            }
        }
        out.extend(text);
        (out, false)
    }
}

/// The bytes of a character, or its escape if the locale does not have it.
pub fn unicode(out: &mut Vec<u8>, value: u32, charset: Charset) {
    match char::from_u32(value) {
        Some(c) if c.is_ascii() || charset != Charset::Bytes => {
            out.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
        _ if value <= 0xffff => out.extend(format!("\\u{value:04X}").bytes()),
        _ => out.extend(format!("\\U{value:08X}").bytes()),
    }
}

/// The text of `echo -e` in bash, and whether `\c` ended it.
pub fn expand_echo(text: &[u8], charset: Charset) -> (Vec<u8>, bool) {
    let escapes = Escapes {
        kind: Escaped::Echo,
        charset,
        report: None,
    };
    escapes.expand(text)
}

/// Whether no shell needs a quotation mark around a word.
fn is_simple(word: &[u8]) -> bool {
    let is_plain = |b: &u8| b.is_ascii_alphanumeric() || b"%+-./:@_".contains(b);
    !word.is_empty() && word.iter().all(is_plain)
}

/// Quote text as shells do: a backslash before each character that needs one,
/// and `$'...'` around text with characters that are not printable.
fn backslashes(text: &[u8], charset: Charset) -> Vec<u8> {
    if text.is_empty() {
        return b"''".to_vec();
    }
    let printable =
        |unit: Unit| matches!(unit, Unit::Scalar(c) if bu_locale::Class::Print.matches(c));
    let mut out = Vec::new();
    if charset.units(text).all(printable) {
        for (i, &b) in text.iter().enumerate() {
            let special = match b {
                b'#' => i == 0,
                b'~' => i == 0 || matches!(text[i - 1], b'=' | b':'),
                _ => b" !\"$&'()*,;<>?[\\]^`{|}".contains(&b),
            };
            if special {
                out.push(b'\\');
            }
            out.push(b);
        }
        return out;
    }
    out.extend(b"$'");
    for (i, unit) in charset.unit_indices(text) {
        let bytes = &text[i..i + unit.width()];
        let letter = match bytes {
            b"\x07" => b'a',
            b"\x08" => b'b',
            b"\t" => b't',
            b"\n" => b'n',
            b"\x0b" => b'v',
            b"\x0c" => b'f',
            b"\r" => b'r',
            b"\x1b" => b'E',
            b"\\" | b"'" => bytes[0],
            _ if printable(unit) => {
                out.extend(bytes);
                continue;
            }
            _ => {
                for b in bytes {
                    out.extend(format!("\\{b:03o}").bytes());
                }
                continue;
            }
        };
        out.extend([b'\\', letter]);
    }
    out.push(b'\'');
    out
}

fn pad(out: &mut impl Write, data: &[u8], width: usize, left: bool) -> io::Result<()> {
    let blanks = width.saturating_sub(data.len());
    if left {
        out.write_all(data)?;
        bu_io::pad(out, b' ', blanks)
    } else {
        bu_io::pad(out, b' ', blanks)?;
        out.write_all(data)
    }
}

/// The whole number at the front of a text, its length, and whether it is out of range,
/// which makes it the nearest one.
fn integer(text: &str, signed: bool) -> (String, usize, bool) {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (base, tail) = if (unsigned.starts_with("0x") || unsigned.starts_with("0X"))
        && unsigned
            .as_bytes()
            .get(2)
            .is_some_and(u8::is_ascii_hexdigit)
    {
        (16, &unsigned[2..])
    } else if unsigned.starts_with('0') {
        (8, unsigned)
    } else {
        (10, unsigned)
    };
    let count = tail.chars().take_while(|c| c.is_digit(base)).count();
    if count == 0 {
        return ("0".into(), 0, false);
    }
    let end = text.len() - tail.len() + count;
    // This is how most numbers are written already.
    if base == 10 && count <= 18 && (end == count || signed && text.starts_with('-')) {
        return (text[..end].to_owned(), end, false);
    }
    let number = bu_fmt::number(if signed { "%d" } else { "%u" }, &text[..end]);
    let nearest = || match (signed, text.starts_with('-')) {
        (false, _) => u64::MAX.to_string(),
        (true, true) => i64::MIN.to_string(),
        (true, false) => i64::MAX.to_string(),
    };
    let range = number.is_none();
    (number.unwrap_or_else(nearest), end, range)
}

fn render(
    out: &mut impl Write,
    format: &[u8],
    mut values: &[OsString],
    own: Option<&Shell>,
    charset: Charset,
    numbers: &Numbers,
) -> io::Result<bool> {
    let mut failed = false;
    let shell = own.is_some();
    let double = own.is_some_and(|own| own.double);
    let bash = own.and_then(|own| own.bash.as_ref());
    loop {
        if let Some(bash) = bash {
            (bash.count)(None);
        }
        let mut args = Arguments {
            values,
            next: 0,
            used: 0,
            failed,
            shell,
            double,
            bash,
            charset,
            numbers,
        };
        let mut input = format;
        while let Some(i) = input.iter().position(|b| matches!(b, b'%' | b'\\')) {
            out.write_all(&input[..i])?;
            let marker = input[i];
            input = &input[i + 1..];
            if marker == b'\\' && shell && input.starts_with(b"c") {
                // Only the text of %b ends the output.
                out.write_all(b"\\")?;
            } else if let (b'\\', Some(bash)) = (marker, bash) {
                let own = Escapes {
                    kind: Escaped::Format,
                    charset,
                    report: Some(bash.report),
                };
                let mut text = Vec::new();
                own.one(&mut text, &mut input);
                out.write_all(&text)?;
            } else if marker == b'\\' {
                if !escape::one(out, &mut input, Mode::Format(charset))? {
                    // The end that \c asks for is a success, whatever came before it.
                    return Ok(args.failed && shell);
                }
            } else if let Some(rest) = input.strip_prefix(b"%") {
                out.write_all(b"%")?;
                input = rest;
            } else if !args.field(out, &mut input)? {
                return Ok(args.failed && shell);
            }
        }
        out.write_all(input)?;
        failed = args.failed;
        if args.used >= values.len() {
            return Ok(failed);
        }
        if args.used == 0 && shell {
            return Ok(failed);
        }
        if args.used == 0 {
            let first = String::from_utf8(Style::Locale.quote_in(values[0].as_bytes(), charset))
                .expect("locale quoting escapes invalid bytes");
            DIAG.error(
                format_args!("warning: ignoring excess arguments, starting with {first}"),
                0,
            );
            return Ok(failed);
        }
        values = &values[args.used..];
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run(argv, None, Charset::of_locale(), &Numbers::current())
}

/// The built-in of a shell. The GNU command refuses flags that a conversion
/// of text does not use, a width or a precision for `%b`, and a quote alone as
/// a number, and it warns about text that it leaves out. It also stops at `\c`
/// in the format, has another style for `%q`, and takes a decimal point only
/// in a locale that has it.
pub fn builtin(argv: impl Iterator<Item = OsString>, shell: &Shell) -> ExitCode {
    run(argv, Some(shell), shell.charset, &shell.numbers)
}

/// Write what the built-in makes of a format and its values, and return
/// whether it is without errors.
pub fn text(out: &mut impl Write, format: &OsString, values: &[OsString], shell: &Shell) -> bool {
    let result = render(
        out,
        format.as_bytes(),
        values,
        Some(shell),
        shell.charset,
        &shell.numbers,
    );
    let failed = result.unwrap_or_else(|error| {
        complain(&error, Some(shell));
        true
    });
    !failed
}

/// Report an error of the format.
fn complain(error: &io::Error, shell: Option<&Shell>) {
    match shell.and_then(|shell| shell.bash.as_ref()) {
        Some(bash) => (bash.report)(&error.to_string()),
        None => drop(DIAG.error(error, 1)),
    }
}

fn run(
    argv: impl Iterator<Item = OsString>,
    own: Option<&Shell>,
    charset: Charset,
    numbers: &Numbers,
) -> ExitCode {
    if let Err(err) = bu_sys::default_sigpipe() {
        return DIAG.error(err, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    match bu_opt::information(args.iter().cloned()) {
        Some(Info::Help) => return DIAG.help(HELP, 0),
        Some(Info::Version) => return DIAG.version(env!("CARGO_PKG_VERSION"), 0),
        None => {}
    }
    let args = if args.first().is_some_and(|s| s == "--") {
        &args[1..]
    } else {
        &args
    };
    let Some((format, values)) = args.split_first() else {
        return if own.is_some() {
            DIAG.error("usage: printf format [arguments]", TROUBLE)
        } else {
            DIAG.usage("missing operand", FAILURE)
        };
    };
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        match render(out, format.as_bytes(), values, own, charset, numbers) {
            Ok(status) => failed = status,
            Err(err) if err.kind() == io::ErrorKind::InvalidInput => {
                // A malformed later field does not discard earlier output.
                complain(&err, own);
                failed = true;
            }
            Err(err) => return Err(err),
        }
        Ok(())
    });
    DIAG.finish(result, u8::from(failed))
}
