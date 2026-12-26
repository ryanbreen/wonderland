//! printf formats. A format is taken apart once and kept, and the plain
//! conversions are written without the general formatter.
use super::{
    code::PREC,
    raw, syntax, units,
    value::{
        decimal_float, float, integer, localize, non_decimal, number, point, whole, Text, Value,
    },
    vm::Vm,
    ByteSlice, Res, Unit,
};
use bu_nls::Numbers;
use std::rc::Rc;
use Value::*;

#[derive(Debug)]
enum Size {
    None,
    Fixed(usize),
    /// An argument, by its position or the next one, and where the format
    /// asks for it.
    Arg(Option<usize>, usize),
}

#[derive(Debug)]
struct Spec {
    flags: String,
    width: Size,
    precision: Size,
    position: Option<usize>,
    kind: u8,
    /// Where KIND stands in the format.
    at: usize,
}

#[derive(Debug)]
enum Piece {
    Text(Vec<u8>),
    Spec(Spec),
}

#[derive(Debug, Default)]
pub(super) struct Format {
    pieces: Vec<Piece>,
    text: String,
    /// The digits, for %.6g and its like.
    general: Option<usize>,
}

const LIMIT: usize = 1_000_000;

/// The position that a `$` ends, which awk's own formats, as opposed to
/// gawk's, must not have.
fn positional(input: &mut &str, traditional: bool) -> Res<Option<usize>> {
    let rest = input.trim_start_matches(|c: char| c.is_ascii_digit());
    if let Some(tail) = rest.strip_prefix('$') {
        if traditional {
            return Err("`$' is not permitted in awk formats".into());
        }
        let n = match &input[..input.len() - rest.len()] {
            "" => 0,
            digits => digits.parse().unwrap_or(usize::MAX),
        };
        *input = tail;
        Ok(Some(n))
    } else {
        Ok(None)
    }
}

/// Read a size from INPUT, the end of a format of LEN bytes. POSITIONS says
/// whether a position there is one, and not text.
fn size(input: &mut &str, len: usize, traditional: bool, positions: bool) -> Res<Option<Size>> {
    if let Some(rest) = input.strip_prefix('*') {
        let star = len - input.len();
        *input = rest;
        let position = if positions {
            positional(input, traditional)?
        } else {
            None
        };
        // The place is the end of the position.
        let at = position.map_or(star, |_| len - input.len() - 1);
        return Ok(Some(Size::Arg(position, at)));
    }
    let digits = input.trim_start_matches(|c: char| c.is_ascii_digit());
    let n = &input[..input.len() - digits.len()];
    *input = digits;
    if n.is_empty() {
        return Ok(None);
    }
    match n.parse() {
        Ok(n) if n <= LIMIT => Ok(Some(Size::Fixed(n))),
        _ => Err("format width too large".into()),
    }
}

impl Format {
    pub(super) fn new(fmt: &[u8], traditional: bool) -> Res<Self> {
        let mut pieces = Vec::new();
        let mut text = Vec::new();
        let fmt = syntax(fmt);
        let mut input = fmt.as_str();
        while let Some((prefix, rest)) = input.split_once('%') {
            text.extend(raw(prefix));
            input = rest;
            if let Some(rest) = input.strip_prefix('%') {
                text.push(b'%');
                input = rest;
                continue;
            }
            let position = positional(&mut input, traditional)?;
            let tail = input.trim_start_matches([' ', '-', '+', '0', '#', '\'']);
            let flags = input[..input.len() - tail.len()].to_owned();
            input = tail;
            let len = fmt.len();
            let width = size(&mut input, len, traditional, true)?.unwrap_or(Size::None);
            let precision = if let Some(rest) = input.strip_prefix('.') {
                input = rest;
                size(&mut input, len, traditional, !traditional)?.unwrap_or(Size::Fixed(0))
            } else {
                Size::None
            };
            input = input.trim_start_matches(['h', 'l', 'L', 'z', 'j', 't']);
            match input.bytes().next() {
                Some(b'%') => {
                    text.push(b'%');
                    input = &input[1..];
                }
                Some(kind) if b"diouxXfFeEgGaAcs".contains(&kind) => {
                    let at = fmt.len() - input.len();
                    input = &input[1..];
                    if !text.is_empty() {
                        pieces.push(Piece::Text(std::mem::take(&mut text)));
                    }
                    pieces.push(Piece::Spec(Spec {
                        flags,
                        width,
                        precision,
                        position,
                        kind,
                        at,
                    }));
                }
                // Unknown and incomplete directives are literal text. Leave
                // the next character for the outer scan and consume no value.
                _ => {
                    text.push(b'%');
                    text.extend(raw(&rest[..rest.len() - input.len()]));
                }
            }
        }
        text.extend(raw(input));
        if !text.is_empty() {
            pieces.push(Piece::Text(text));
        }
        let general = match pieces.as_slice() {
            [Piece::Spec(Spec {
                flags,
                width: Size::None,
                precision: Size::Fixed(digits),
                position: None,
                kind: b'g',
                ..
            })] if flags.is_empty() && *digits < 100 => Some(*digits),
            _ => None,
        };
        // Every value is asked for by its position, or none is.
        let (mut numbered, mut ordered) = (false, false);
        for piece in &pieces {
            if let Piece::Spec(spec) = piece {
                numbered |= spec.position.is_some();
                let sizes = [&spec.width, &spec.precision];
                ordered |= spec.position.is_none()
                    || sizes.iter().any(|size| matches!(size, Size::Arg(None, _)));
            }
        }
        if numbered && ordered {
            return Err("must use `count$' on all formats or none".into());
        }
        let text = fmt;
        Ok(Self {
            pieces,
            text,
            general,
        })
    }
    /// The value at POSITION, or the next one, is missing at AT.
    #[cold]
    fn missing(&self, position: Option<usize>, supplied: usize, at: usize) -> String {
        match position {
            Some(0) => "argument index with `$' must be > 0".into(),
            Some(i) if i > supplied => {
                format!("argument index {i} greater than total number of supplied arguments")
            }
            _ => format!(
                "not enough arguments to satisfy format string\n\t`{}'\n\t{:2$}^ ran out for this one",
                String::from_utf8_lossy(&raw(&self.text)),
                "",
                raw(&self.text[..at]).len()
            ),
        }
    }
}

/// The bytes of character N, in the form of RFC 2279, whose numbers have 31 bits.
/// Another number, or half of a surrogate pair, is one byte.
fn character(n: u32, out: &mut [u8; 6]) -> &[u8] {
    let len = match n {
        0..=0x7f | 0xd800..=0xdfff | 0x8000_0000.. => {
            out[0] = n as u8;
            return &out[..1];
        }
        ..=0x7ff => 2,
        ..=0xffff => 3,
        ..=0x1f_ffff => 4,
        ..=0x3ff_ffff => 5,
        _ => 6,
    };
    for (i, byte) in out[..len].iter_mut().rev().enumerate() {
        *byte = 0x80 | (n >> (6 * i)) as u8 & 0x3f;
    }
    out[0] = !(0xff_u8 >> len) | (n >> (6 * (len - 1))) as u8;
    &out[..len]
}
/// Add TEXT, whose sign stays in front of padding with zeros.
fn pad(out: &mut Vec<u8>, text: &[u8], count: usize, width: usize, flags: Pad) {
    let n = width.saturating_sub(count);
    match flags {
        Pad::Right => {
            out.extend_from_slice(text);
            out.extend(std::iter::repeat_n(b' ', n));
        }
        Pad::Left => {
            out.extend(std::iter::repeat_n(b' ', n));
            out.extend_from_slice(text);
        }
        Pad::Zeros => {
            let sign = usize::from(matches!(text.first(), Some(b'-' | b'+' | b' ')));
            out.extend_from_slice(&text[..sign]);
            out.extend(std::iter::repeat_n(b'0', n));
            out.extend_from_slice(&text[sign..]);
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Pad {
    Left,
    Right,
    Zeros,
}

impl Vm {
    /// The parsed form of FMT, kept for the next time.
    pub(super) fn format_of(&mut self, fmt: &[u8]) -> Res<Rc<Format>> {
        if let Some((text, format)) = &self.last_format {
            if text == fmt {
                return Ok(format.clone());
            }
        }
        let format = match self.formats.get(fmt) {
            Some(format) => format.clone(),
            None => {
                let format = Rc::new(Format::new(fmt, self.cfg.traditional)?);
                if self.formats.len() >= 1000 {
                    self.formats.clear();
                }
                self.formats.insert(fmt.to_vec(), format.clone());
                format
            }
        };
        self.last_format = Some((fmt.to_vec(), format.clone()));
        Ok(format)
    }

    /// The text of a number with a fraction, by CONVFMT or OFMT.
    #[cold]
    #[inline(never)]
    pub(super) fn number_text(&self, v: &Value, output: bool) -> Res<Text<'static>> {
        let format = if output { &self.ofmt } else { &self.convfmt };
        let mut out = Vec::new();
        if let (Some(digits), Num(n)) = (format.general, v) {
            float(&mut out, *n, b'g', digits);
            localize(&mut out);
        } else {
            self.format(&mut out, format, std::slice::from_ref(v), true)?;
        }
        Ok(Text::Own(out))
    }

    /// Append ARGS as FORMAT says. Formatting CONVFMT itself is PLAIN: it
    /// must not recursively expand a %s.
    pub(super) fn format(
        &self,
        out: &mut Vec<u8>,
        format: &Format,
        args: &[Value],
        plain: bool,
    ) -> Res<()> {
        let mut index = 0;
        let mut get = |pos: Option<usize>| {
            let i = pos.unwrap_or_else(|| {
                index += 1;
                index
            });
            i.checked_sub(1).and_then(|i| args.get(i))
        };
        for piece in &format.pieces {
            let spec = match piece {
                Piece::Text(s) => {
                    out.extend_from_slice(s);
                    continue;
                }
                Piece::Spec(spec) => spec,
            };
            let mut left = spec.flags.contains('-');
            let mut size = |size: &Size| -> Res<Option<i64>> {
                Ok(match size {
                    Size::None => None,
                    Size::Fixed(n) => Some(*n as i64),
                    Size::Arg(Some(0), _) => None,
                    Size::Arg(pos, at) => match get(*pos) {
                        Some(v) => Some(v.num() as i64),
                        None => return Err(format.missing(None, args.len(), *at).into()),
                    },
                })
            };
            let width = size(&spec.width)?.unwrap_or(0);
            left |= width < 0;
            let width = width.unsigned_abs() as usize;
            let precision = size(&spec.precision)?
                .filter(|&n| n >= 0)
                .map(|n| n as usize);
            if width > LIMIT || precision.is_some_and(|n| n > LIMIT) {
                return Err("format width too large".into());
            }
            let v = get(spec.position)
                .ok_or_else(|| format.missing(spec.position, args.len(), spec.at))?;
            match spec.kind {
                b's' | b'c' => {
                    self.format_text(out, spec, v, width, precision, left, plain)?;
                }
                _ => self.format_number(out, spec, v, width, precision, left)?,
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn format_text(
        &self,
        out: &mut Vec<u8>,
        spec: &Spec,
        v: &Value,
        width: usize,
        precision: Option<usize>,
        left: bool,
        plain: bool,
    ) -> Res<()> {
        let side = if left { Pad::Right } else { Pad::Left };
        if spec.kind == b'c' {
            if let Some(n) = v.numeric() {
                let n = n as u64 as u32;
                let mut one = [0; 6];
                let text = if self.cfg.bytes {
                    one[0] = n as u8;
                    &one[..1]
                } else {
                    character(n, &mut one)
                };
                // The width counts the bytes of a character that a number names.
                pad(out, text, text.len(), width, side);
                return Ok(());
            }
        }
        let text = if plain { v.plain() } else { self.text(v)? };
        if spec.kind == b'c' {
            let first = units(&text, self.cfg.bytes).next();
            let size = first.map_or(0, Unit::width);
            pad(
                out,
                if size == 0 { &[0] } else { &text[..size] },
                1,
                width,
                side,
            );
            return Ok(());
        }
        let s = match precision {
            Some(n) if n < text.len() => {
                let end = units(&text, self.cfg.bytes).take(n).map(Unit::width);
                &text[..end.sum()]
            }
            _ => &text[..],
        };
        let count = if width == 0 { 0 } else { self.count(s) };
        pad(out, s, count, width, side);
        Ok(())
    }

    fn format_number(
        &self,
        out: &mut Vec<u8>,
        spec: &Spec,
        v: &Value,
        width: usize,
        precision: Option<usize>,
        left: bool,
    ) -> Res<()> {
        let mut side = match (left, spec.flags.contains('0')) {
            (true, _) => Pad::Right,
            (_, true) => Pad::Zeros,
            _ => Pad::Left,
        };
        let sign = if spec.flags.contains('+') {
            Some(b'+')
        } else if spec.flags.contains(' ') {
            Some(b' ')
        } else {
            None
        };
        let special = spec.flags.contains(['#', '\'']);
        // This flag takes the marks of the locale without any option.
        let numbers = spec.flags.contains('\'').then(|| self.numbers());
        let kind = spec.kind;
        let exact = self.exact_text(v);
        if let (Some(s), b'f' | b'F') = (exact, kind) {
            let text = fixed(s, precision.unwrap_or(6), &spec.flags)?;
            let text = marked(text.into_bytes(), numbers);
            pad(out, &text, self.count(&text), width, side);
            return Ok(());
        }
        let n = v.num();
        if !n.is_finite() && (exact.is_none() || matches!(kind, b'a' | b'A')) {
            let mut text = number(n).to_vec();
            if kind.is_ascii_uppercase() && !(self.cfg.posix && kind == b'X') {
                text.make_ascii_uppercase();
            }
            if self.cfg.posix {
                // As printf(3) writes them.
                let text = text.strip_prefix(b"+").unwrap_or(&text);
                let mut signed = Vec::new();
                if !n.is_sign_negative() {
                    signed.extend(sign);
                }
                signed.extend_from_slice(text);
                let side = if left { Pad::Right } else { Pad::Left };
                pad(out, &signed, signed.len(), width, side);
            } else {
                // The width is for digits.
                out.extend_from_slice(&text);
            }
            return Ok(());
        }
        let mut text = Vec::new();
        if matches!(kind, b'd' | b'i' | b'u' | b'x' | b'X' | b'o') {
            if let Some((negative, digits)) = whole_digits(exact, n, kind) {
                // A fraction below one keeps its prefix, though its digits are 0.
                let zero = n == 0.;
                if negative {
                    text.push(b'-');
                } else if matches!(kind, b'd' | b'i') {
                    text.extend(sign);
                }
                if precision.is_some() && side == Pad::Zeros {
                    side = Pad::Left;
                }
                let digits = match numbers {
                    Some(numbers) if matches!(kind, b'd' | b'i' | b'u') => {
                        Text::Own(numbers.group(&digits))
                    }
                    _ => digits,
                };
                whole_text(&mut text, &digits, zero, spec, width, precision, side);
                pad(out, &text, text.len(), width, side);
                return Ok(());
            }
        }
        // What is too large for an unsigned integer comes out as by %g.
        let general = !matches!(kind | 32, b'a' | b'e' | b'f' | b'g');
        let kind = if general { b'g' } else { kind };
        let places = precision.unwrap_or(6);
        // A fraction has the precision of a double unless PREC gives more.
        let exact = exact.filter(|s| {
            !s.contains('.') || !n.is_finite() || n == 0. || self.globals[PREC as usize].num() > 53.
        });
        if !matches!(kind, b'a' | b'A') && (exact.is_some() || !special && places <= 1000) {
            if !n.is_sign_negative() {
                text.extend(sign);
            }
            let lower = kind.to_ascii_lowercase();
            match exact {
                Some(s) => {
                    decimal_float(&mut text, s, lower, places, spec.flags.contains('#'));
                }
                None => float(&mut text, n, lower, places),
            }
            if kind.is_ascii_uppercase() {
                text.make_ascii_uppercase();
            }
            let text = marked(text, numbers);
            pad(out, &text, self.count(&text), width, side);
            return Ok(());
        }
        let mut flags = spec.flags.clone();
        if left {
            flags.push('-');
        }
        let precision = precision.map_or_else(String::new, |n| format!(".{n}"));
        let layout = if width == 0 {
            format!("%{flags}{precision}{}", char::from(kind))
        } else {
            format!("%{flags}{width}{precision}{}", char::from(kind))
        };
        let numbers = numbers.unwrap_or(&bu_nls::numbers::C);
        // Every digit of a large number counts.
        let digits = match n.fract() {
            0. => format!("{n:.0}"),
            _ => n.to_string(),
        };
        match bu_fmt::number_in(&layout, &digits, numbers) {
            Some(mut s) => {
                if point() != b'.' && numbers.is_plain() {
                    localize(&mut s);
                }
                out.extend_from_slice(&s);
            }
            None => return Err(format!("invalid format specifier {layout}").into()),
        }
        Ok(())
    }

    /// How the locale writes numbers.
    fn numbers(&self) -> &Numbers {
        self.numbers.get_or_init(Numbers::current)
    }

    /// The decimal digits of a number that a double might not hold.
    fn exact_text<'v>(&self, v: &'v Value) -> Option<&'v str> {
        if let Big(s) = v {
            return Some(s);
        }
        if !self.cfg.big {
            return None;
        }
        // A long integer from the input is as good as one worked out.
        let s = v.bytes()?.trim_ascii_start();
        let s = s.strip_prefix(b"+").unwrap_or(s);
        let sign = usize::from(s.first() == Some(&b'-'));
        let end = s[sign..].iter().position(|b| !b.is_ascii_digit());
        let end = end.map_or(s.len(), |n| sign + n);
        if end < 16 || matches!(s.get(end), Some(b'.' | b'e' | b'E')) || non_decimal(s).is_some() {
            return None;
        }
        std::str::from_utf8(&s[..end]).ok()
    }

    /// The number of characters in S.
    #[inline]
    pub(super) fn count(&self, s: &[u8]) -> usize {
        if self.cfg.bytes || s.is_ascii() {
            return s.len();
        }
        match std::str::from_utf8(s) {
            Ok(s) => s.chars().count(),
            Err(_) => s.units().count(),
        }
    }
}

/// Give a number with a point the marks of the locale. NUMBERS puts some between
/// the groups of digits too.
fn marked(mut text: Vec<u8>, numbers: Option<&Numbers>) -> Vec<u8> {
    match numbers {
        Some(numbers) => numbers.localize(&text, true).into_owned(),
        None => {
            localize(&mut text);
            text
        }
    }
}

/// Whether the whole part of a number is negative, and its digits in the base
/// of KIND. The number is EXACT, or else N. None if it needs %g.
fn whole_digits(exact: Option<&str>, n: f64, kind: u8) -> Option<(bool, Text<'static>)> {
    let digits = |n: u64| match kind {
        b'x' => Text::Own(format!("{n:x}").into_bytes()),
        b'X' => Text::Own(format!("{n:X}").into_bytes()),
        b'o' => Text::Own(format!("{n:o}").into_bytes()),
        _ => match i64::try_from(n) {
            Ok(n) => integer(n),
            Err(_) => Text::Own(n.to_string().into_bytes()),
        },
    };
    let signed = matches!(kind, b'd' | b'i');
    let Some(s) = exact else {
        if let Some(i) = whole(n.trunc()) {
            return Some(if signed {
                (i < 0, digits(i.unsigned_abs()))
            } else {
                (false, digits(i as u64))
            });
        }
        if signed {
            return Some((n < 0., Text::Own(format!("{:.0}", n.abs()).into_bytes())));
        }
        // 2^64 itself is taken for the largest unsigned integer.
        let n = match n {
            n if (0. ..=(1u128 << 64) as f64).contains(&n) => n as u64,
            n if (i64::MIN as f64..0.).contains(&n) => n as i64 as u64,
            _ => return None,
        };
        return Some((false, digits(n)));
    };
    let (sign, s) = s.split_at(usize::from(s.starts_with('-')));
    let s = s.split('.').next().unwrap_or_default();
    let s = s.trim_start_matches('0');
    let s = if s.is_empty() { "0" } else { s };
    let negative = !sign.is_empty() && s != "0";
    if signed {
        return Some((negative, Text::Own(s.into())));
    }
    if negative {
        let n = format!("-{s}").parse::<i64>().ok()?;
        return Some((false, digits(n as u64)));
    }
    if let Ok(n) = s.parse() {
        return Some((false, digits(n)));
    }
    let base = match kind {
        b'x' | b'X' => 16,
        b'o' => 8,
        _ => return Some((false, Text::Own(s.into()))),
    };
    let mut s = s.parse::<bu_num::Number>().ok()?.bc(base, 0).ok()?;
    if kind == b'x' {
        s.make_ascii_lowercase();
    }
    Some((false, Text::Own(s.into_bytes())))
}

/// Add DIGITS to a sign, with the zeros and the prefix that SPEC asks for.
fn whole_text(
    text: &mut Vec<u8>,
    digits: &[u8],
    zero: bool,
    spec: &Spec,
    width: usize,
    precision: Option<usize>,
    side: Pad,
) {
    let alternate = spec.flags.contains('#');
    if zero && precision == Some(0) {
        text.clear();
        if alternate && matches!(spec.kind, b'x' | b'X' | b'o') {
            text.push(b'0');
        }
        return;
    }
    let prefix: &[u8] = match spec.kind {
        b'x' if alternate && !zero => b"0x",
        b'X' if alternate && !zero => b"0X",
        b'o' if alternate && !zero => b"0",
        _ => b"",
    };
    text.extend_from_slice(prefix);
    let least = match precision {
        // Zeros in place of padding stand behind the prefix.
        None if side == Pad::Zeros && !prefix.is_empty() => width.saturating_sub(prefix.len()),
        _ => precision.unwrap_or(0),
    };
    text.extend(std::iter::repeat_n(
        b'0',
        least.saturating_sub(digits.len()),
    ));
    text.extend_from_slice(digits);
}

// Round decimal digits directly, without crossing binary64 on the way to printf.
fn fixed(s: &str, places: usize, flags: &str) -> Res<String> {
    let raw = s.trim_start_matches(['-', '+']);
    let mut n = raw
        .parse::<bu_num::Number>()
        .map_err(|_| "invalid decimal")?;
    let frac = raw.split_once('.').map_or("", |(_, f)| f);
    if let Some((&first, tail)) = frac.as_bytes().get(places..).and_then(|t| t.split_first()) {
        let odd = raw
            .bytes()
            .filter(u8::is_ascii_digit)
            .take(raw.len() - frac.len() - 1 + places)
            .last()
            .is_some_and(|d| d % 2 == 1);
        if first > b'5' || (first == b'5' && (odd || tail.iter().any(|&d| d != b'0'))) {
            let unit = if places == 0 {
                "1".to_owned()
            } else {
                format!("0.{}1", "0".repeat(places - 1))
            };
            n = n.add(&unit.parse().map_err(|_| "invalid decimal")?);
        }
    }
    let rounded = n.rescale(places).to_string();
    let (whole, frac) = rounded.split_once('.').unwrap_or((&rounded, ""));
    let sign = if s.starts_with('-') {
        "-"
    } else if flags.contains('+') {
        "+"
    } else if flags.contains(' ') {
        " "
    } else {
        ""
    };
    let mut result = format!("{sign}{}", if whole.is_empty() { "0" } else { whole });
    if places > 0 || flags.contains('#') {
        result.push('.')
    }
    result.push_str(frac);
    result.extend(std::iter::repeat_n('0', places.saturating_sub(frac.len())));
    Ok(result)
}
