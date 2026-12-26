#![forbid(unsafe_code)]
const HELP: &str = "Usage: od [OPTION]... [FILE]...
A final +OFFSET skips octal bytes. Append . for decimal or b for blocks.
Show input in blocks. -A d|o|x|n selects offsets. -t acdfoux accepts numeric sizes and z adds text.
-j N skips bytes, -N N limits bytes, -w[N] sets row size, -v keeps duplicates.
-c shows escapes, -x hex words, -S N or --strings[=N] terminated strings. --endian=big|little sets byte order.
";

use bu_diag::Diagnostics;
use bu_nls::Numbers;
use bu_num::Quad;
use bu_opt::{Arg, Spec};
use std::{
    cell::Cell,
    ffi::OsStr,
    fs::File,
    io::{self, BufReader, IsTerminal, Read, Seek, SeekFrom, Write},
    os::fd::AsFd,
    process::ExitCode,
};

const OPT: &[Spec] = &[
    Spec::new("traditional", None, Arg::Flag),
    Spec::new("address-radix", Some('A'), Arg::Required),
    Spec::new("format", Some('t'), Arg::Required),
    Spec::new("skip-bytes", None, Arg::Required),
    Spec::new("j", Some('j'), Arg::Required),
    Spec::new("read-bytes", None, Arg::Required),
    Spec::new("N", Some('N'), Arg::Required),
    Spec::new("width", None, Arg::Optional),
    Spec::new("w", Some('w'), Arg::Optional),
    Spec::new("output-duplicates", Some('v'), Arg::Flag),
    Spec::new("endian", None, Arg::Required),
    Spec::new("strings", None, Arg::Optional),
    Spec::new("S", Some('S'), Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
    Spec::new("a", Some('a'), Arg::Flag),
    Spec::new("o1", Some('b'), Arg::Flag),
    Spec::new("c", Some('c'), Arg::Flag),
    Spec::new("u2", Some('d'), Arg::Flag),
    Spec::new("u4", Some('D'), Arg::Flag),
    Spec::new("f4", Some('f'), Arg::Flag),
    Spec::new("f8", Some('F'), Arg::Flag),
    Spec::new("f8", Some('e'), Arg::Flag),
    Spec::new("x2", Some('h'), Arg::Flag),
    Spec::new("x2", Some('x'), Arg::Flag),
    Spec::new("x4", Some('H'), Arg::Flag),
    Spec::new("x4", Some('X'), Arg::Flag),
    Spec::new("d2", Some('s'), Arg::Flag),
    Spec::new("d4", Some('i'), Arg::Flag),
    Spec::new("d8", Some('l'), Arg::Flag),
    Spec::new("d8", Some('I'), Arg::Flag),
    Spec::new("d8", Some('L'), Arg::Flag),
    Spec::new("o2", Some('B'), Arg::Flag),
    Spec::new("o2", Some('o'), Arg::Flag),
    Spec::new("o4", Some('O'), Arg::Flag),
];

/// An error whose message ends with a hint at --help.
fn misuse(text: String) -> io::Error {
    io::Error::other(text + "\nTry 'od --help' for more information.")
}

fn dashed(option: &str) -> String {
    let dashes = if option.len() == 1 { "-" } else { "--" };
    format!("{dashes}{option}")
}

/// The number that is the value of an option. A unit may follow it, or stand for
/// one of it, except in a width, which is always decimal.
fn number(option: &str, text: &str) -> io::Result<u64> {
    let units = !matches!(option, "w" | "width");
    let dashed = dashed(option);
    let wrong =
        |what: &str, end: &str| io::Error::other(format!("{what}{dashed} argument '{text}'{end}"));
    let s = text.trim_start();
    let s = s.strip_prefix('+').unwrap_or(s);
    let (radix, s) = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) if units && hex.starts_with(|c: char| c.is_ascii_hexdigit()) => (16, hex),
        _ if units && s.starts_with('0') => (8, s),
        _ => (10, s),
    };
    let (digits, unit) = s.split_at(s.find(|c: char| !c.is_digit(radix)).unwrap_or(s.len()));
    let power = |c: u8| {
        let c = if matches!(c, b'k' | b'm') {
            c.to_ascii_uppercase()
        } else {
            c
        };
        b"KMGTPEZYRQ".iter().position(|&u| u == c)
    };
    let scale = match unit.as_bytes() {
        [] => Some((1, 0)),
        b"b" => Some((512, 1)),
        [c, tail @ ..] => power(*c).and_then(|power| match tail {
            b"" | b"iB" => Some((1024, power as u32 + 1)),
            b"B" => Some((1000, power as u32 + 1)),
            _ => None,
        }),
    }
    .filter(|_| units || unit.is_empty());
    let Some((base, power)) = scale else {
        return Err(if digits.is_empty() {
            wrong("invalid ", "")
        } else {
            wrong("invalid suffix in ", "")
        });
    };
    let count = match digits {
        "" if unit.is_empty() => return Err(wrong("invalid ", "")),
        "" => Ok(1),
        _ => u64::from_str_radix(digits, radix),
    };
    count
        .ok()
        .and_then(|n| n.checked_mul(u64::checked_pow(base, power)?))
        .ok_or_else(|| wrong("", " too large"))
}

const NAMES: &str = "nul soh stx etx eot enq ack bel bs ht nl vt ff cr so si \
    dle dc1 dc2 dc3 dc4 nak syn etb can em sub esc fs gs rs us sp";

struct Field {
    /// The letter of the type, or B for the bfloat16 form of f.
    kind: char,
    size: usize,
    z: bool,
}

fn fields(all: &str, formats: &mut Vec<Field>) -> io::Result<()> {
    let mut s = all;
    while let Some(mut kind) = s.chars().next() {
        let all = || bu_quote::locale(all);
        if !"acdfoux".contains(kind) {
            return Err(io::Error::other(format!(
                "invalid character '{kind}' in type string {}",
                all()
            )));
        }
        s = &s[1..];
        let mut size = 1;
        if !matches!(kind, 'a' | 'c') {
            let suffix = s.trim_start_matches(|c: char| c.is_ascii_digit());
            size = if suffix.len() != s.len() {
                let n = s[..s.len() - suffix.len()]
                    .parse()
                    .map_err(|_| io::Error::other(format!("invalid type string {}", all())))?;
                s = suffix;
                n
            } else {
                match (kind, s.as_bytes().first()) {
                    ('f', Some(b'H' | b'B')) => {
                        if s.starts_with('B') {
                            kind = 'B';
                        }
                        s = &s[1..];
                        2
                    }
                    ('f', Some(b'F')) => {
                        s = &s[1..];
                        4
                    }
                    ('f', Some(b'D')) => {
                        s = &s[1..];
                        8
                    }
                    ('f', Some(b'L')) => {
                        s = &s[1..];
                        16
                    }
                    ('f', _) => 8,
                    (_, Some(b'C')) => {
                        s = &s[1..];
                        1
                    }
                    (_, Some(b'S')) => {
                        s = &s[1..];
                        2
                    }
                    (_, Some(b'I')) => {
                        s = &s[1..];
                        4
                    }
                    (_, Some(b'L')) => {
                        s = &s[1..];
                        8
                    }
                    _ => 4,
                }
            };
            if !matches!(
                (kind, size),
                ('f' | 'B', 2 | 4 | 8 | 16) | ('d' | 'o' | 'u' | 'x', 1 | 2 | 4 | 8)
            ) {
                let kind = if kind == 'f' {
                    "floating point"
                } else {
                    "integral"
                };
                return Err(io::Error::other(format!(
                    "invalid type string {};\nthis system doesn't provide a {size}-byte {kind} type",
                    all()
                )));
            }
        }
        let z = s.starts_with('z');
        if z {
            s = &s[1..]
        }
        formats.push(Field { kind, size, z });
    }
    Ok(())
}

fn printable(b: u8) -> bool {
    (b' '..=b'~').contains(&b)
}

/// The number as printf(3) has it for %g, at the least precision from `least` up that gives
/// the number back. At a power of two that can be a digit more than the shortest that does,
/// because the shortest is then not the nearest of its length.
fn float<T>(value: T, least: usize) -> Vec<u8>
where
    T: std::fmt::Display + std::fmt::LowerExp + std::str::FromStr + PartialEq + Copy + Into<f64>,
{
    let exact: f64 = value.into();
    if exact.is_nan() && exact.is_sign_negative() {
        return b"-nan".to_vec();
    }
    let shortest = format!("{value:e}");
    if !exact.is_finite() {
        return shortest.to_ascii_lowercase().into_bytes();
    }
    let digits = |s: &str| {
        let mantissa = s.split('e').next().unwrap_or_default();
        mantissa.bytes().filter(u8::is_ascii_digit).count()
    };
    let mut significant = digits(&shortest);
    let mut precision = least.max(significant);
    let mut scientific = shortest;
    // Up to `least`, the shortest is the nearest too.
    while significant > least {
        let nearest = format!("{value:.0$e}", significant - 1);
        if nearest == scientific || nearest.parse().is_ok_and(|v: T| v == value) {
            scientific = nearest;
            break;
        }
        significant += 1;
        precision = significant;
    }
    let (mantissa, exponent) = scientific.split_once('e').expect("an exponent");
    let exponent: i32 = exponent.parse().expect("a number");
    if (-4..precision as i32).contains(&exponent) {
        let places = (significant as i32 - 1 - exponent).max(0) as usize;
        format!("{value:.places$}").into_bytes()
    } else {
        format!("{mantissa}e{exponent:+03}").into_bytes()
    }
}

/// The same for the 128 bits of a long double.
fn long_double(bits: u128) -> Vec<u8> {
    let numbers = &bu_nls::numbers::C;
    let value = Quad::from_bits(bits);
    let precision = value.shortest(if value.is_subnormal() { 1 } else { 33 });
    let text = bu_fmt::real_in(&format!("%.{precision}g"), &value, numbers);
    text.expect("a plain format")
}

/// The number that 16 bits stand for: 5 bits of exponent and 10 of fraction.
fn half(n: u16) -> f32 {
    let (exponent, fraction) = (u32::from(n >> 10 & 31), u32::from(n & 1023));
    let sign = u32::from(n >> 15) << 31;
    match exponent {
        0 => (fraction as f32 / (1 << 24) as f32).copysign(f32::from_bits(sign | 1)),
        31 => f32::from_bits(sign | 0x7f80_0000 | fraction << 13),
        _ => f32::from_bits(sign | (exponent + 112) << 23 | fraction << 13),
    }
}

/// Add `width` digits of `bits` bits each.
fn digits(n: u64, bits: usize, width: usize, out: &mut Vec<u8>) {
    let mask = (1 << bits) - 1;
    out.extend(
        (0..width)
            .rev()
            .map(|i| b"0123456789abcdef"[(n >> (i * bits) & mask) as usize]),
    )
}

impl Field {
    fn width(&self) -> usize {
        let bits = self.size * 8;
        match self.kind {
            'a' | 'c' => 3,
            'x' => bits / 4,
            'o' => bits.div_ceil(3),
            'u' => [3, 5, 10, 20][self.size.ilog2() as usize],
            'd' => [4, 6, 11, 20][self.size.ilog2() as usize],
            'f' | 'B' if bits <= 32 => 15,
            _ if bits == 128 => 44,
            _ => 24,
        }
    }
    /// Add one value to `out`, without its padding.
    fn render(&self, bytes: &[u8], big: bool, numbers: &Numbers, out: &mut Vec<u8>) {
        let mut a = [0; 16];
        a[..bytes.len()].copy_from_slice(bytes);
        if big {
            a[..self.size].reverse()
        }
        let wide = u128::from_le_bytes(a);
        let n = wide as u64;
        let b = a[0];
        let w = self.width();
        let mut real = |text: Vec<u8>| out.extend_from_slice(&numbers.localize(&text, false));
        match self.kind {
            'a' => match b & 127 {
                0..=32 => out.extend_from_slice(
                    NAMES
                        .split_whitespace()
                        .nth((b & 127) as usize)
                        .unwrap()
                        .as_bytes(),
                ),
                127 => out.extend_from_slice(b"del"),
                c => out.push(c),
            },
            'c' => match b {
                0 => out.extend_from_slice(b"\\0"),
                7..=13 => out.extend_from_slice(&[b'\\', b"abtnvfr"[usize::from(b - 7)]]),
                _ if printable(b) => out.push(b),
                _ => digits(n, 3, 3, out),
            },
            'x' => digits(n, 4, w, out),
            'o' => digits(n, 3, w, out),
            'd' => {
                let shift = 64 - 8 * self.size;
                let n = ((n << shift) as i64) >> shift;
                out.extend_from_slice(n.to_string().as_bytes())
            }
            'f' if self.size == 2 => real(float(half(n as u16), 6)),
            'B' => real(float(f32::from_bits((n as u32) << 16), 6)),
            'f' if self.size == 4 => real(float(f32::from_bits(n as u32), 6)),
            'f' if self.size == 8 => real(float(f64::from_bits(n), 15)),
            'f' => real(long_double(wide)),
            _ => out.extend_from_slice(n.to_string().as_bytes()),
        }
    }
}

fn address(radix: &str, n: u64) -> String {
    match radix {
        "x" => format!("{n:06x}"),
        "d" => format!("{n:07}"),
        "o" => format!("{n:07o}"),
        _ => String::new(),
    }
}

fn offset(word: &std::ffi::OsStr) -> Option<u64> {
    let text = word.to_str()?;
    let body = match text.strip_prefix('+') {
        Some(body) => {
            let body = body.trim_ascii_start();
            body.strip_prefix('+').unwrap_or(body)
        }
        None if text.starts_with(|c: char| c.is_ascii_digit()) => text,
        None => return None,
    };
    let read = |digits: &str, radix| {
        let digit = |c: char| c.is_digit(radix);
        digits
            .chars()
            .all(digit)
            .then(|| u64::from_str_radix(digits, radix).ok())?
    };
    if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        return read(hex, 16);
    }
    let (digits, unit) = match body.as_bytes() {
        [.., b'b'] => (&body[..body.len() - 1], 512),
        [.., b'B'] => (&body[..body.len() - 1], 1024),
        _ => (body, 1),
    };
    let value = match digits.strip_suffix('.') {
        Some(decimal) => read(decimal, 10)?,
        // A unit alone stands for one of it.
        None if digits.is_empty() && unit != 1 => 1,
        None => read(digits, 8)?,
    };
    value.checked_mul(unit)
}

/// The operands, read one after the other. Each one opens when it is reached,
/// so a limit that ends before it leaves it alone. Standard input has no shared
/// buffer: the bytes past the limit are for whoever reads it next.
struct Files<'a> {
    names: std::vec::IntoIter<&'a OsStr>,
    name: &'a OsStr,
    /// The current operand, with the error of a standard input that is closed.
    file: Option<io::Result<File>>,
    /// Whether any operand opened.
    opened: bool,
    /// Whether a closed standard input was reached.
    closed: bool,
    status: &'a Cell<u8>,
}
impl<'a> Files<'a> {
    fn new(mut names: Vec<&'a OsStr>, status: &'a Cell<u8>) -> Self {
        if names.is_empty() {
            names.push(OsStr::new("-"))
        }
        let mut files = Self {
            names: names.into_iter(),
            name: OsStr::new("-"),
            file: None,
            opened: false,
            closed: false,
            status,
        };
        files.advance();
        files
    }
    /// Open the next operand that can be opened.
    fn advance(&mut self) {
        self.file = None;
        while let Some(name) = self.names.next() {
            self.name = name;
            let file = if name == "-" {
                bu_sys::stdin()
                    .and_then(|f| f.as_fd().try_clone_to_owned())
                    .map(File::from)
            } else {
                match File::open(name) {
                    Err(e) => {
                        self.report(&e);
                        continue;
                    }
                    file => file,
                }
            };
            self.opened = true;
            self.closed |= file.is_err();
            self.file = Some(file);
            return;
        }
    }
    fn report(&self, e: &io::Error) {
        let name = if self.name == "-" {
            "'standard input'".to_owned()
        } else {
            bu_diag::input_name(self.name)
        };
        Diagnostics("od").error(format_args!("{name}: {}", bu_diag::file_error(e)), 1);
        self.status.set(1);
    }
    /// Pass over bytes at the front, and return how many were not there.
    fn skip(&mut self, mut count: u64) -> u64 {
        while count > 0 {
            let Some(file) = self.file.take() else { break };
            match file.and_then(|mut f| Ok((pass(&mut f, count)?, f))) {
                Ok((n, f)) if n == count => {
                    self.file = Some(Ok(f));
                    return 0;
                }
                Ok((n, _)) => count -= n,
                Err(e) => self.report(&e),
            }
            self.advance()
        }
        count
    }
}
/// Move at most `count` bytes forward in one file, without reading them where
/// that is sure to work. The kernel's own files give sizes that are not theirs,
/// so the last byte must be there.
fn pass(file: &mut File, count: u64) -> io::Result<u64> {
    let kind = file.metadata()?;
    if kind.is_file() {
        let at = file.stream_position()?;
        if count > 0 && count <= kind.len().saturating_sub(at) {
            file.seek(SeekFrom::Start(at + count - 1))?;
            if read(file, &mut [0])? == 1 {
                return Ok(count);
            }
            file.seek(SeekFrom::Start(at))?;
        }
    }
    if let (false, false, Ok(n)) = (kind.is_file(), file.is_terminal(), i64::try_from(count)) {
        if file.seek(SeekFrom::Current(n)).is_ok() {
            return Ok(count);
        }
    }
    io::copy(&mut file.take(count), &mut io::sink())
}
fn read(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match file.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}
impl Read for Files<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while let Some(file) = self.file.take() {
            match file.and_then(|mut f| Ok((read(&mut f, buf)?, f))) {
                Ok((n, f)) if n > 0 || buf.is_empty() => {
                    self.file = Some(Ok(f));
                    return Ok(n);
                }
                Ok(_) => {}
                Err(e) => self.report(&e),
            }
            self.advance()
        }
        Ok(0)
    }
}

/// Return whether a closed standard input was reached.
fn dump(status: &Cell<u8>, p: bu_opt::Parsed<'_>, out: &mut impl Write) -> io::Result<bool> {
    let mut radix = "o".to_string();
    let mut width = None;
    let (mut skip, mut limit, mut verbose, mut big) = (0, u64::MAX, false, false);
    let mut strings = None;
    let mut formats = Vec::new();
    let mut traditional = false;
    // With any of these, a last operand that looks like an offset is a file.
    let is_modern = p.options.iter().any(|o| {
        matches!(
            o.name,
            "address-radix"
                | "format"
                | "skip-bytes"
                | "j"
                | "read-bytes"
                | "N"
                | "width"
                | "w"
                | "output-duplicates"
                | "strings"
                | "S"
        )
    });
    let mut operands = p.operands;
    for o in p.options {
        let value = o.value.unwrap_or_default();
        let v = match value.to_str() {
            Some(v) => v,
            None if matches!(o.name, "address-radix" | "endian") => "",
            None if o.name == "format" => {
                let text = format!("invalid type string {}", bu_quote::locale(value));
                return Err(io::Error::other(text));
            }
            // No number. The message has the bytes as they are.
            None => {
                let text = format!("od: invalid {} argument '", dashed(o.name));
                let text = [text.as_bytes(), value.as_encoded_bytes(), b"'\n"];
                let _ = io::stderr().lock().write_all(&text.concat());
                status.set(1);
                return Ok(false);
            }
        };
        match o.name {
            "traditional" => traditional = true,
            "address-radix" => {
                // Only the first letter counts, as in the reference.
                let letter = v.chars().next().unwrap_or('\0');
                if !matches!(letter, 'd' | 'o' | 'x' | 'n') {
                    return Err(io::Error::other(format!(
                        "invalid output address radix '{letter}'; it must be one character from [doxn]"
                    )));
                }
                radix = letter.to_string()
            }
            "format" => fields(v, &mut formats)?,
            "skip-bytes" | "j" => skip = number(o.name, v)?,
            "read-bytes" | "N" => limit = number(o.name, v)?,
            "endian" => {
                big = match v {
                    s if !s.is_empty() && "big".starts_with(s) => true,
                    s if !s.is_empty() && "little".starts_with(s) => false,
                    _ => {
                        // An empty one is the start of both.
                        let fault = if value.is_empty() {
                            "ambiguous"
                        } else {
                            "invalid"
                        };
                        let v = bu_quote::locale(value);
                        return Err(misuse(format!(
                            "{fault} argument {v} for ‘--endian’\nValid arguments are:\n  - ‘little’\n  - ‘big’"
                        )));
                    }
                }
            }
            "strings" | "S" => {
                strings = Some(match o.value {
                    Some(_) => number(o.name, v)? as usize,
                    None => 3,
                })
            }
            "width" | "w" => {
                width = Some(match o.value {
                    Some(_) => number(o.name, v)? as usize,
                    None => 32,
                })
            }
            "output-duplicates" => verbose = true,
            kind => fields(kind, &mut formats)?,
        }
    }
    if strings.is_some() && !formats.is_empty() {
        return Err(io::Error::other(
            "no type may be specified when dumping strings",
        ));
    }
    if formats.is_empty() {
        fields("o2", &mut formats)?
    }
    let unit = formats.iter().map(|f| f.size).max().unwrap();
    let mut width = width.unwrap_or(16);
    if width == 0 {
        return Err(io::Error::other("invalid -w argument ‘0’"));
    }
    if width % unit != 0 {
        bu_sys::eprintln!("od: warning: invalid width {width}; using {unit} instead");
        width = unit
    }
    if width > 16 * 1024 * 1024 {
        return Err(io::Error::other("width too large"));
    }
    let line = formats
        .iter()
        .map(|f| (f.width() + 1) * unit / f.size)
        .max()
        .unwrap();
    let mut label = None;
    if traditional {
        let few = operands.len() <= 3;
        if few && operands.len() >= 2 && offset(operands[operands.len() - 2]).is_some() {
            label = offset(operands.last().unwrap());
            if label.is_some() {
                operands.pop();
            }
        }
        if let Some(n) = operands.last().filter(|_| few).and_then(|s| offset(s)) {
            skip = n;
            operands.pop();
        }
        if let Some(extra) = operands.get(1) {
            let extra = bu_quote::locale(extra);
            return Err(misuse(format!(
                "extra operand {extra}\nod: compatibility mode supports at most one file"
            )));
        }
    } else if !is_modern && operands.len() <= 2 {
        if let Some(n) = operands
            .last()
            .filter(|s| operands.len() == 2 || s.as_encoded_bytes().starts_with(b"+"))
            .and_then(|s| offset(s))
        {
            skip = n;
            operands.pop();
        }
    }
    let display = |pos: u64| {
        let mut addr = address(&radix, pos);
        if let Some(base) = label {
            if !addr.is_empty() {
                addr.push(' ');
            }
            // Without addresses the label starts where the input does.
            let base = if radix == "n" { skip } else { base };
            let n = base.wrapping_add(pos - skip);
            addr.push_str(&format!(
                "({})",
                address(if radix == "n" { "o" } else { &radix }, n)
            ));
        }
        addr
    };
    let mut files = Files::new(operands, status);
    if files.skip(skip) > 0 && files.opened {
        return Err(io::Error::other("cannot skip past end of combined input"));
    }
    let mut input = BufReader::new(files.by_ref().take(limit));
    let mut pos = skip;
    if let Some(min) = strings {
        let mut run = Vec::new();
        let mut buf = [0; 8192];
        loop {
            let n = input.read(&mut buf)?;
            for &b in &buf[..n] {
                if printable(b) {
                    run.push(b)
                } else {
                    if b == 0 && run.len() >= min {
                        if radix != "n" {
                            write!(out, "{} ", display(pos - run.len() as u64))?
                        }
                        out.write_all(&run)?;
                        writeln!(out)?
                    }
                    run.clear()
                }
                pos += 1
            }
            if n == 0 {
                // The limit can cut a string, which must then be longer.
                if input.get_ref().limit() == 0 && run.len() > min {
                    if radix != "n" {
                        write!(out, "{} ", display(pos - run.len() as u64))?
                    }
                    out.write_all(&run)?;
                    writeln!(out)?
                }
                break;
            }
        }
        return Ok(files.closed);
    }
    let mut block = vec![0; width];
    let mut prev = Vec::new();
    let (mut row, mut value) = (Vec::new(), Vec::new());
    let mut repeat = false;
    let numbers = Numbers::current();
    loop {
        let mut n = 0;
        while n < width {
            let got = input.read(&mut block[n..])?;
            if got == 0 {
                break;
            }
            n += got
        }
        if n == 0 {
            break;
        }
        let data = &block[..n];
        if !verbose && prev == data {
            if !repeat {
                writeln!(out, "*")?
            }
            repeat = true
        } else {
            let addr = display(pos);
            for (i, f) in formats.iter().enumerate() {
                if i == 0 {
                    write!(out, "{addr}")?
                } else {
                    write!(out, "{:width$}", "", width = addr.len())?
                }
                // The blanks that make this row as wide as the widest go to its fields as
                // evenly as they can, the first ones first.
                let fields = width / f.size;
                let spare = line * width / unit - fields * (f.width() + 1);
                for (j, chunk) in data.chunks(f.size).enumerate() {
                    let left = fields - j;
                    let col = f.width() + 1 + spare * left / fields - spare * (left - 1) / fields;
                    value.clear();
                    f.render(chunk, big, &numbers, &mut value);
                    let pad = col.saturating_sub(value.len());
                    row.resize(row.len() + pad, b' ');
                    row.extend_from_slice(&value);
                }
                out.write_all(&row)?;
                row.clear();
                if f.z {
                    let pad = (width - n.div_ceil(f.size) * f.size) * line / unit + 2;
                    write!(out, "{:pad$}>", "")?;
                    for &b in data {
                        out.write_all(&[if printable(b) { b } else { b'.' }])?
                    }
                    write!(out, "<")?
                }
                writeln!(out)?
            }
            repeat = false;
            prev.clear();
            prev.extend_from_slice(data)
        }
        pos += n as u64;
    }
    if (radix != "n" || label.is_some()) && files.opened {
        writeln!(out, "{}", display(pos))?
    }
    Ok(files.closed)
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let d = Diagnostics("od");
    let args = argv.skip(1).collect::<Vec<_>>();
    let p = match bu_opt::getopt_long(OPT, &args) {
        Ok(p) => p,
        Err(e) => return d.usage(e, 1),
    };
    for o in &p.options {
        match o.name {
            "help" => return d.help(HELP, 0),
            "version" => return d.version(env!("CARGO_PKG_VERSION"), 0),
            _ => (),
        }
    }
    let status = Cell::new(0);
    let mut closed = false;
    let result = bu_diag::stdout(|out| {
        closed = dump(&status, p, out)?;
        Ok(())
    });
    if closed {
        d.error("standard input: Bad file descriptor", 1);
        status.set(1)
    }
    d.finish(result, status.get())
}
