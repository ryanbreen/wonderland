//! printf formats. A format is taken apart once and kept, and the plain
//! conversions are written without the general formatter.
use super::{
    exact::{self, Exact},
    raw, syntax, units,
    value::{float, integer, localize, number, point, whole, Text, Value},
    vm::Vm,
    ByteSlice, Res, Unit,
};
use bu_nls::Numbers;
use bu_num::{Context, Round};
use std::{borrow::Cow, io::Write, rc::Rc};
use Value::*;

#[derive(Debug, Default)]
enum Size {
    #[default]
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
    /// Widths that another one follows. Each still takes its value.
    unused: Vec<Size>,
    kind: u8,
    /// Nothing but the kind is given.
    bare: bool,
    /// Where KIND stands in the format.
    at: usize,
}

#[derive(Debug)]
enum Piece {
    Text(Vec<u8>),
    Spec(Spec),
    /// A directive that is text, or %. Its sizes still take their values, and its position
    /// has to be there.
    Idle(Vec<Size>, Option<usize>),
    /// The format is wrong from here on.
    Wrong(&'static str),
}

#[derive(Debug, Default)]
pub(super) struct Format {
    pieces: Vec<Piece>,
    text: String,
    /// The digits, for %.6g and its like.
    general: Option<usize>,
    /// What lint says of it. A letter for a size, by its number, is named once.
    pub(super) remarks: Vec<(Option<u32>, String)>,
}
/// What stands for the size of a number in C, and for nothing here.
const SIZES: &str = "hlLzjt";

const LIMIT: usize = 1_000_000;

const DOLLAR: &str = "`$' is not permitted in awk formats";
const COUNT: &str = "must use `count$' on all formats or none";
/// The same at a star after a position, in the words of the original.
const COUNT_TWICE: &str = "fatal: must use `count$' on all formats or none";

/// The position that a `$` ends, which awk's own formats, as opposed to
/// gawk's, must not have.
fn positional(input: &mut &str, traditional: bool) -> Res<Option<usize>> {
    let rest = input.trim_start_matches(|c: char| c.is_ascii_digit());
    let Some(tail) = rest.strip_prefix('$') else {
        return Ok(None);
    };
    if traditional {
        return Err(DOLLAR.into());
    }
    let n = input[..input.len() - rest.len()].parse();
    *input = tail;
    Ok(Some(n.unwrap_or(usize::MAX)))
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
        if position.is_none() && !traditional && input.starts_with(|c: char| c.is_ascii_digit()) {
            return Err("no `$' supplied for positional field width or precision".into());
        }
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
    pub(super) fn new(fmt: &[u8], traditional: bool, posix: bool) -> Res<Self> {
        let mut pieces = Vec::new();
        let mut text = Vec::new();
        let fmt = syntax(fmt);
        let mut input = fmt.as_str();
        // Whether the last % has no conversion.
        let (mut remarks, mut idle) = (Vec::new(), false);
        while let Some((prefix, rest)) = input.split_once('%') {
            text.extend(raw(prefix));
            input = rest;
            if let Some(rest) = input.strip_prefix('%') {
                text.push(b'%');
                input = rest;
                idle = false;
                continue;
            }
            let mut position = None;
            let (mut unused, mut wrong) = (Vec::new(), None);
            let len = fmt.len();
            let (mut flags, mut width, mut precision) = (String::new(), Size::None, Size::None);
            // Flags, the width, and the letters for the size of a C type stand in any
            // order, and only the point ends the first two. Each letter stands once.
            let (mut dotted, mut open, mut letters) = (false, false, String::new());
            let kind = loop {
                let Some(c) = input.chars().next() else {
                    break None;
                };
                match c {
                    // A negative precision is none.
                    '-' if open => {
                        input = input[1..].trim_start_matches(|c: char| c.is_ascii_digit());
                        (precision, open) = (Size::None, false);
                        continue;
                    }
                    // A place without a number, which only a star may stand before.
                    '*' if !traditional && input.starts_with("*$") && (open || !dotted) => {
                        wrong = Some(match (position, dotted) {
                            (Some(_), _) => COUNT_TWICE,
                            (_, true) => "`$' not permitted after period in format",
                            _ => COUNT,
                        });
                        break None;
                    }
                    '0'..='9' | '*' if open => {
                        let found = size(&mut input, len, traditional, !traditional)?;
                        (precision, open) = (found.unwrap_or(Size::None), false);
                        continue;
                    }
                    '$' if traditional => return Err(DOLLAR.into()),
                    // The number in front of it is no width then.
                    '$' => {
                        let n = match std::mem::take(&mut width) {
                            Size::Fixed(n) => n,
                            star => {
                                unused.push(star);
                                0
                            }
                        };
                        position = Some(n);
                        wrong = match n {
                            _ if dotted => Some("`$' not permitted after period in format"),
                            0 => Some("argument index with `$' must be > 0"),
                            _ => None,
                        };
                        if wrong.is_some() {
                            break None;
                        }
                    }
                    ' ' | '-' | '+' | '#' | '\'' if !dotted => flags.push(c),
                    '0' if !dotted && matches!(width, Size::None) => flags.push(c),
                    '0'..='9' | '*' if !dotted => {
                        if c == '0' {
                            flags.push(c);
                        }
                        let found = size(&mut input, len, traditional, true)?;
                        let before = std::mem::replace(&mut width, found.unwrap_or(Size::None));
                        if matches!(before, Size::Arg(..)) {
                            unused.push(before);
                        }
                        continue;
                    }
                    '.' if !dotted => (precision, dotted, open) = (Size::Fixed(0), true, true),
                    'h' | 'l' | 'L' | 'z' | 'j' | 't' if posix => {
                        return Err(format!("`{c}' is not permitted in POSIX awk formats").into())
                    }
                    'h' | 'l' | 'L' | 'z' | 'j' | 't' if !letters.contains(c) => {
                        let text = format!("`{c}' is meaningless in awk formats; ignored");
                        let number = SIZES.find(c).map(|i| i as u32);
                        remarks.push((number, text));
                        letters.push(c);
                    }
                    _ => break u8::try_from(c).ok(),
                }
                input = &input[1..];
            };
            idle = false;
            if let Some(wrong) = wrong {
                pieces.push(Piece::Wrong(wrong));
                input = "";
                break;
            }
            match kind {
                Some(b'%') => {
                    let what = match (matches!(width, Size::None), dotted) {
                        (false, false) => Some("field width is"),
                        (true, true) => Some("precision is"),
                        (false, true) => Some("field width and precision are"),
                        _ => None,
                    };
                    let text_of = |what| (None, format!("{what} ignored for `%%' specifier"));
                    remarks.extend(what.map(text_of));
                    unused.extend([width, precision]);
                    pieces.push(Piece::Idle(unused, position));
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
                        bare: flags.is_empty()
                            && position.is_none()
                            && !dotted
                            && matches!(width, Size::None),
                        flags,
                        width,
                        precision,
                        position,
                        unused,
                        kind,
                        at,
                    }));
                }
                // Unknown and incomplete directives are literal text. Leave
                // the next character for the outer scan.
                other => {
                    let sized = |c: char| SIZES.contains(c);
                    if let Some(c) = other.map(char::from) {
                        if c.is_ascii_alphabetic() && !sized(c) {
                            let what = "ignoring unknown format specifier character";
                            let text = format!("{what} `{c}': no argument converted");
                            remarks.push((None, text));
                        }
                    }
                    idle = true;
                    unused.extend([width, precision]);
                    pieces.push(Piece::Idle(unused, position));
                    text.push(b'%');
                    text.extend(raw(&rest[..rest.len() - input.len()]));
                }
            }
        }
        if idle {
            let text = "[s]printf: format specifier does not have control letter";
            remarks.push((None, text.to_owned()));
        }
        text.extend(raw(input));
        if !text.is_empty() {
            pieces.push(Piece::Text(text));
        }
        // Most of them take nothing.
        pieces.retain(|piece| match piece {
            Piece::Idle(sizes, None) => sizes.iter().any(|size| matches!(size, Size::Arg(..))),
            _ => true,
        });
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
        for at in 0..pieces.len() {
            let (kind, sizes, position) = match &pieces[at] {
                Piece::Spec(spec) => {
                    let sizes = [&spec.width, &spec.precision];
                    (
                        true,
                        spec.unused.iter().chain(sizes).collect(),
                        spec.position,
                    )
                }
                Piece::Idle(sizes, position) => {
                    (false, sizes.iter().collect::<Vec<_>>(), *position)
                }
                _ => continue,
            };
            let star = sizes.iter().any(|size| matches!(size, Size::Arg(None, _)));
            let twice = numbered && star;
            numbered |= position.is_some();
            ordered |= star || kind && position.is_none();
            if numbered && ordered {
                pieces.truncate(at);
                pieces.push(Piece::Wrong(if twice { COUNT_TWICE } else { COUNT }));
                break;
            }
        }
        let text = fmt;
        Ok(Self {
            pieces,
            text,
            general,
            remarks,
        })
    }
    /// The value at POSITION, or the next one, is missing at AT.
    #[cold]
    fn missing(&self, position: Option<usize>, supplied: usize, at: usize) -> String {
        match position {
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
                let format = Format::new(fmt, self.cfg.traditional, self.cfg.posix)?;
                let format = Rc::new(format);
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
        // ROUNDMODE is for these digits too.
        let nearest = self.exact.is_none_or(|c| c.round == Round::Nearest);
        if let (Some(digits), Num(n), true) = (format.general, v, nearest) {
            float(&mut out, *n, b'g', digits);
            localize(&mut out);
        } else {
            if self.lint {
                self.format_noted(format)?;
            }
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
        for piece in &format.pieces {
            let (spec, unused, position) = match piece {
                Piece::Text(s) => {
                    out.extend_from_slice(s);
                    continue;
                }
                Piece::Spec(spec) => {
                    if spec.bare && !plain && self.format_bare(out, spec.kind, args.get(index))? {
                        index += 1;
                        continue;
                    }
                    (Some(spec), &spec.unused, spec.position)
                }
                Piece::Idle(sizes, position) => (None, sizes, *position),
                Piece::Wrong(what) => return Err((*what).into()),
            };
            if position.is_some_and(|i| i > args.len()) {
                return Err(format.missing(position, args.len(), 0).into());
            }
            let mut get = |pos: Option<usize>| {
                let i = pos.unwrap_or_else(|| {
                    index += 1;
                    index
                });
                i.checked_sub(1).and_then(|i| args.get(i))
            };
            let mut size = |size: &Size| -> Res<Option<i64>> {
                Ok(match size {
                    Size::None => None,
                    Size::Fixed(n) => Some(*n as i64),
                    Size::Arg(Some(0), _) => None,
                    Size::Arg(pos, at) => match get(*pos) {
                        Some(v) => Some(self.rounded(v) as i64),
                        None => return Err(format.missing(None, args.len(), *at).into()),
                    },
                })
            };
            let mut left = false;
            for unused in unused {
                left |= size(unused)?.is_some_and(|n| n < 0);
            }
            let Some(spec) = spec else {
                continue;
            };
            left |= spec.flags.contains('-');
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
                _ if self.exact.is_some() => {
                    self.format_number::<true>(out, spec, v, width, precision, left)?;
                }
                _ => self.format_number::<false>(out, spec, v, width, precision, left)?,
            }
        }
        if self.lint && index < args.len() {
            self.remark("too many arguments supplied for format string")?;
        }
        Ok(())
    }

    /// Append V as KIND without flags and sizes, if that is no more than its digits or text.
    #[inline]
    fn format_bare(&self, out: &mut Vec<u8>, kind: u8, v: Option<&Value>) -> Res<bool> {
        let n = match (kind, v) {
            (b's', Some(v)) => {
                out.extend_from_slice(&self.text(v)?);
                return Ok(true);
            }
            (b'd' | b'i' | b'u' | b'x' | b'X' | b'o', Some(v)) => match v {
                Num(n) => whole(*n),
                _ if self.exact.is_none() => whole(v.num()),
                _ => None,
            },
            _ => None,
        };
        // The bits of a negative number are left to the general way.
        match (kind, n) {
            (b'd' | b'i', Some(n)) => out.extend_from_slice(&integer(n)),
            (b'u', Some(n @ 0..)) => out.extend_from_slice(&integer(n)),
            (b'x', Some(n @ 0..)) => write!(out, "{n:x}").map_err(|_| "invalid number")?,
            (b'X', Some(n @ 0..)) => write!(out, "{n:X}").map_err(|_| "invalid number")?,
            (b'o', Some(n @ 0..)) => write!(out, "{n:o}").map_err(|_| "invalid number")?,
            _ => return Ok(false),
        }
        Ok(true)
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
        if spec.kind == b'c' && v.numeric().is_some() && !matches!(v, Pattern(_)) {
            let n = self.exact.map_or_else(
                || v.num() as u64,
                |context| v.exact(context).code(context.round),
            ) as u32;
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

    /// EXACT is for -M, and costs nothing without it.
    fn format_number<const EXACT: bool>(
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
        let context = self.exact.filter(|_| EXACT);
        let round = context.map_or(Round::Nearest, |context| context.round);
        let integral = matches!(kind, b'd' | b'i' | b'u' | b'x' | b'X' | b'o');
        // A format of -M counts for a fraction, and for the bits of a negative number.
        let formatted = |context: &Context| {
            let signless = !matches!(kind, b'd' | b'i') && v.num() < 0.;
            context.is_format() && (!integral || signless)
        };
        let exact = match (context, v) {
            (Some(context), _) if formatted(&context) => {
                Some(Cow::Owned(v.exact(context).in_format(context)))
            }
            // A small whole number is exact as it is.
            (Some(_), Num(n)) if integral && whole(*n).is_some() => None,
            (context, _) => context.map(|context| v.exact(context)),
        };
        let n = exact.as_ref().map_or_else(|| v.num(), |n| n.to_f64());
        if !exact.as_ref().map_or(n.is_finite(), |n| n.is_finite()) {
            let mut text = number(n).to_vec();
            // A whole number that a format of -M has no room for is among them.
            let was_whole = |context| matches!(*v.exact(context), Exact::Whole { .. });
            let printed = self.cfg.posix || context.is_some_and(was_whole);
            if kind.is_ascii_uppercase() && !(printed && kind == b'X') {
                text.make_ascii_uppercase();
            }
            if printed {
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
        if integral {
            let found = match &exact {
                Some(n) => exact::based(n, kind, round),
                None => whole_digits(n, kind),
            };
            if let Some((negative, digits)) = found {
                // A fraction below one keeps its prefix, though its digits are 0. Not with -M.
                let zero = match exact {
                    Some(_) => *digits == *b"0",
                    None => n == 0.,
                };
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
                if zero && precision == Some(0) && !EXACT {
                    // The sign goes too.
                    text.clear();
                }
                whole_text(&mut text, &digits, zero, spec, width, precision, side);
                pad(out, &text, text.len(), width, side);
                return Ok(());
            }
        }
        // What is too large for an unsigned integer comes out as by %g.
        let general = !matches!(kind | 32, b'a' | b'e' | b'f' | b'g');
        let kind = if general { b'g' } else { kind };
        let places = precision.unwrap_or(6);
        let lower = kind.to_ascii_lowercase();
        if let Some(n) = &exact {
            let n = n.float();
            if !n.is_negative() {
                text.extend(sign);
            }
            let alternate = spec.flags.contains('#');
            exact::float(&mut text, &n, lower, places, round, alternate);
            if kind.is_ascii_uppercase() {
                text.make_ascii_uppercase();
            }
            let text = marked(text, numbers);
            if lower == b'a' && side == Pad::Zeros {
                // The zeros follow the prefix.
                let at = text.iter().position(|b| matches!(b, b'x' | b'X'));
                let (prefix, digits) = text.split_at(at.map_or(0, |at| at + 1));
                out.extend_from_slice(prefix);
                let width = width.saturating_sub(prefix.len());
                pad(out, digits, self.count(digits), width, side);
            } else {
                pad(out, &text, self.count(&text), width, side);
            }
            return Ok(());
        }
        if lower != b'a' && !special && places <= 1000 {
            if !n.is_sign_negative() {
                text.extend(sign);
            }
            float(&mut text, n, lower, places);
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

    /// V as a width, which -M rounds to a whole number.
    fn rounded(&self, v: &Value) -> f64 {
        let Some(context) = self.exact else {
            return v.num();
        };
        let n = v.exact(context);
        if n.has_fraction() {
            let size = Exact::Whole {
                negative: n.is_negative(),
                size: n.float().round(context.round),
            };
            return size.to_f64();
        }
        n.to_f64()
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

/// Whether the whole part of N is negative, and its digits in the base of KIND. None if it
/// needs %g.
fn whole_digits(n: f64, kind: u8) -> Option<(bool, Text<'static>)> {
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
    Some((false, digits(n)))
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
