//! `seq`. Unlike the command of that name, it can count down without a step, and it writes a
//! number that is not whole with six digits.
use super::{fail, has, options, value};
use bu_nls::Numbers;
use bu_num::{Number, Quad};
use bu_shell::loadable::{loadable, usage, Bytes, Flow, Loadable, Output, Shell};
use std::io::{self, Write};

pub const SEQ: Loadable = loadable(
    "seq",
    seq,
    "seq [-f format] [-s separator] [-w] [FIRST [INCR]] LAST",
    "Print numbers one after another.",
    "They go from FIRST to LAST in steps of INCR. Without INCR the step is 1, or -1 if\n\
     LAST is smaller. Without FIRST they start with 1. Whole numbers are exact, and\n\
     others have six digits.\n\n\
     Options:\n\
    \x20 -f FORMAT  Write each number with this conversion of printf, one of aefg\n\
    \x20 -s TEXT    Put TEXT between the numbers instead of an end of line\n\
    \x20 -w         Give all the same width, with zeros before them\n\n\
     Exit status:\n\
     0, or not 0 after a wrong number, option, or format.\n",
);

/// A number as it is given.
enum Given {
    Nan,
    Infinite(bool),
    /// And whether it has only digits.
    Exact(Number, bool),
}

impl Given {
    /// The sign and the size, to compare any two of them.
    fn compare(&self, other: &Self) -> Option<std::cmp::Ordering> {
        let far = |given: &Self| match given {
            Self::Infinite(negative) => Some(if *negative { -1 } else { 1 }),
            Self::Exact(..) => Some(0),
            Self::Nan => None,
        };
        match (self, other) {
            (Self::Exact(own, _), Self::Exact(other, _)) => Some(own.cmp(other)),
            _ => Some(far(self)?.cmp(&far(other)?)),
        }
    }
}

fn whole(number: u64) -> Given {
    Given::Exact(number.into(), true)
}

/// Read a number of the locale, in all forms that strtod(3) knows.
fn read(word: &[u8], numbers: &Numbers) -> Option<Given> {
    let text = std::str::from_utf8(word).ok()?;
    if text.is_empty() {
        return Some(whole(0));
    }
    let (found, length) = numbers.read(text, |plain| {
        let start = plain.trim_start();
        let Some((_, rest, _)) = Quad::read(start) else {
            return (None, 0);
        };
        let own = &start[..start.len() - rest.len()];
        let whole = word.iter().all(u8::is_ascii_digit);
        (exact(own, whole), plain.len() - rest.len())
    });
    found.filter(|_| length == text.len())
}

fn exact(text: &str, whole: bool) -> Option<Given> {
    let digits = text.trim_start_matches(['+', '-']);
    let negative = text.starts_with('-');
    match digits.as_bytes()[0].to_ascii_lowercase() {
        b'n' => return Some(Given::Nan),
        b'i' => return Some(Given::Infinite(negative)),
        _ => {}
    }
    Some(Given::Exact(::seq::decimal(text)?, whole))
}

/// The text around a conversion, and the conversion without the letter for a size.
struct Format {
    before: Bytes,
    conversion: String,
    after: Bytes,
}

fn parse_format(text: &[u8]) -> Result<Format, Bytes> {
    let wrong = |reason: &str| Err([b"format ", text, reason.as_bytes()].concat());
    let (mut before, mut part, mut conversion) = (Vec::new(), Vec::new(), None);
    let mut bytes = text.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            part.push(byte);
            continue;
        }
        if bytes.next_if_eq(&b'%').is_some() {
            part.push(b'%');
            continue;
        }
        if conversion.is_some() {
            return wrong(" has too many % directives");
        }
        before = std::mem::take(&mut part);
        let mut own = "%".to_owned();
        while let Some(byte) = bytes.next_if(|b| b"-+ #0'".contains(b)) {
            own.push(byte.into());
        }
        while let Some(byte) = bytes.next_if(u8::is_ascii_digit) {
            own.push(byte.into());
        }
        if bytes.next_if_eq(&b'.').is_some() {
            own.push('.');
            while let Some(byte) = bytes.next_if(u8::is_ascii_digit) {
                own.push(byte.into());
            }
        }
        bytes.next_if_eq(&b'L');
        let Some(kind) = bytes.next() else {
            return wrong(" ends in %");
        };
        own.push(kind.into());
        if !b"aAeEfFgG".contains(&kind) || bu_fmt::number(&own, "0").is_none() {
            let reason = [&b" has unknown `%"[..], &[kind], b"' directive"].concat();
            return Err([b"format ", text, &reason].concat());
        }
        conversion = Some(own);
    }
    match conversion {
        None => wrong(" has no % directive"),
        Some(conversion) => Ok(Format {
            before,
            conversion,
            after: part,
        }),
    }
}

/// The width and the number of the places of a number with six digits.
fn extent(given: &Given) -> (usize, usize) {
    let text = match given {
        Given::Exact(number, _) => bu_fmt::number("%g", &number.to_string()).unwrap_or_default(),
        _ => "inf".to_owned(),
    };
    let end = text.find('e').unwrap_or(text.len());
    let places = text.find('.').map_or(0, |point| end - point - 1);
    (text.len(), places)
}

fn seq(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-f format] [-s separator] [-w] [FIRST [INCR]] LAST";
    // A number with a sign is no option.
    let is_number = |word: &Bytes| {
        let next = word.get(1).copied().unwrap_or(0);
        word[..].starts_with(b"-") && (next.is_ascii_digit() || next == b'.')
    };
    let mut start = 1;
    while let Some(word) = args.get(start) {
        if !word.starts_with(b"-") || word.len() < 2 || word == b"--" || is_number(word) {
            break;
        }
        // The value of the last letter can be the next word.
        let last = word.iter().position(|b| b"fs".contains(b));
        start += if last == Some(word.len() - 1) { 2 } else { 1 };
    }
    let start = start.min(args.len());
    let (options, more) = options!(shell, &args[..start], b"f:s:w", LINE);
    debug_assert!(more.is_empty());
    let mut words = &args[start..];
    if words.first().is_some_and(|word| word == b"--") {
        words = &words[1..];
    }
    if words.is_empty() || words.len() > 3 {
        usage(shell, "seq", LINE);
        return Ok(1);
    }
    let numbers = shell.numbers();
    let mut given = Vec::new();
    // The last one is read first.
    for word in words.iter().cycle().skip(words.len() - 1).take(words.len()) {
        let Some(own) = read(word, &numbers) else {
            let digits = word.strip_prefix(b"-").unwrap_or(word);
            let reason = match digits {
                [b'0', b'x' | b'X', ..] => ": invalid hex number",
                _ => ": invalid number",
            };
            return Ok(fail(shell, &[b"seq: ", word, reason.as_bytes()]));
        };
        given.push(own);
    }
    given.rotate_left(1);
    let mut given = given.into_iter();
    let (first, step, last) = match (given.next(), given.next(), given.next()) {
        (Some(first), Some(step), Some(last)) => (first, Some(step), last),
        (Some(first), Some(last), None) => (first, None, last),
        (last, ..) => (whole(1), None, last.unwrap_or(Given::Nan)),
    };
    let order = first.compare(&last);
    let step = match step {
        None => {
            let one = Number::from(1u64);
            let down = order.is_some_and(|order| order.is_gt());
            Given::Exact(
                if down {
                    Number::default().sub(&one)
                } else {
                    one
                },
                true,
            )
        }
        Some(step) => {
            let sign = step.compare(&whole(0));
            let up = order.is_some_and(|order| order.is_lt());
            let what = if up { "increment" } else { "decrement" };
            if sign.is_some_and(|sign| sign.is_eq()) {
                return Ok(fail(shell, &[b"seq: zero ", what.as_bytes()]));
            }
            if sign.is_some() && order == sign {
                return Ok(fail(shell, &[b"seq: incorrect ", what.as_bytes()]));
            }
            step
        }
    };
    let mut format = None;
    if let Some(text) = value(&options, b'f') {
        match parse_format(text) {
            Ok(own) => format = Some(own),
            Err(message) => return Ok(fail(shell, &[b"seq: ", &message])),
        }
    }
    let mut wide = has(&options, b'w');
    if wide && format.is_some() {
        let warning = b"seq: warning: -w ignored when the format string is specified";
        fail(shell, &[warning]);
        wide = false;
    }
    let sequence = Sequence {
        between: value(&options, b's').unwrap_or(b"\n"),
        numbers: &numbers,
        first,
        step,
        last,
        format,
        wide,
    };
    let mut out = Output::new(shell);
    let result = sequence.write(&mut out);
    out.finish(b"seq", result)
}

struct Sequence<'a> {
    between: &'a [u8],
    numbers: &'a Numbers,
    first: Given,
    step: Given,
    last: Given,
    format: Option<Format>,
    wide: bool,
}

/// So much is written at once.
const ROOM: usize = 1 << 13;

impl Sequence<'_> {
    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let down = matches!(&self.step, Given::Exact(step, _) if step.is_negative())
            || matches!(self.step, Given::Infinite(true) | Given::Nan);
        let first = match &self.first {
            Given::Nan => return Ok(()),
            Given::Infinite(_) => return self.repeat(out),
            Given::Exact(first, _) => first,
        };
        let last = match &self.last {
            Given::Nan => return Ok(()),
            Given::Infinite(_) => None,
            Given::Exact(last, _) => Some(last),
        };
        let whole = |given: &Given| matches!(given, Given::Exact(_, true));
        let whole = [&self.first, &self.step, &self.last].into_iter().all(whole);
        let mut width = 0;
        let mut own = None;
        if self.format.is_none() && whole {
            if self.wide {
                let length = |number: Option<&Number>| number.map_or(0, |n| n.to_string().len());
                width = length(Some(first)).max(length(last));
            }
            if let (Some(a), Given::Exact(step, _), Some(b)) = (small(first), &self.step, last) {
                if let (Some(step), Some(b)) = (small(step).filter(|&n| n > 0), small(b)) {
                    if a <= b {
                        return ::seq::count(out, self.between, (a, step, b), width);
                    }
                }
            }
        } else if self.format.is_none() {
            own = Some(Format {
                before: Vec::new(),
                conversion: if self.wide {
                    self.same_width()
                } else {
                    "%g".to_owned()
                },
                after: Vec::new(),
            });
        }
        let format = self.format.as_ref().or(own.as_ref());
        let mut text = Vec::new();
        let mut now = first.clone();
        let mut begun = false;
        loop {
            if last.is_some_and(|last| if down { now < *last } else { now > *last }) {
                break;
            }
            if begun {
                text.extend_from_slice(self.between);
            }
            begun = true;
            let number = now.to_string();
            match format {
                Some(format) => self.put(&mut text, format, &number)?,
                None => {
                    let digits = number.strip_prefix('-').unwrap_or(&number);
                    let sign = number.len() - digits.len();
                    text.extend_from_slice(&number.as_bytes()[..sign]);
                    text.resize(text.len() + width.saturating_sub(number.len()), b'0');
                    text.extend_from_slice(digits.as_bytes());
                }
            }
            if text.len() > ROOM {
                out.write_all(&text)?;
                text.clear();
            }
            match &self.step {
                Given::Exact(step, _) => now = now.add(step),
                _ => break,
            }
        }
        if begun {
            text.push(b'\n');
        }
        out.write_all(&text)
    }

    /// A sequence that starts without end stays there.
    fn repeat(&self, out: &mut impl Write) -> io::Result<()> {
        let sign = matches!(self.first, Given::Infinite(true));
        let number = if sign { "-inf" } else { "inf" };
        let usual = Format {
            before: Vec::new(),
            conversion: "%g".to_owned(),
            after: Vec::new(),
        };
        let mut text = Vec::new();
        self.put(&mut text, self.format.as_ref().unwrap_or(&usual), number)?;
        if matches!(self.step, Given::Nan) {
            text.push(b'\n');
            return out.write_all(&text);
        }
        text.extend_from_slice(self.between);
        let text = text.repeat(ROOM / text.len() + 1);
        loop {
            out.write_all(&text)?;
        }
    }

    fn put(&self, text: &mut Bytes, format: &Format, number: &str) -> io::Result<()> {
        let conversion = &format.conversion;
        // As long as a number has no more digits than a `long double` can tell apart, both
        // write the same.
        let field = match Quad::read(number) {
            Some((quad, ..)) if !conversion.ends_with(['a', 'A']) => {
                bu_fmt::real_in(conversion, &quad, self.numbers)
            }
            _ => bu_fmt::number_in(conversion, number, self.numbers),
        };
        let field = field.ok_or_else(|| io::Error::other("invalid conversion"))?;
        text.extend_from_slice(&format.before);
        text.extend_from_slice(&field);
        text.extend_from_slice(&format.after);
        Ok(())
    }

    /// The conversion that gives all of them the same width. That of the first and the last one
    /// is counted in the form with six digits.
    fn same_width(&self) -> String {
        let (first, places) = extent(&self.first);
        let (last, last_places) = extent(&self.last);
        let most = places.max(extent(&self.step).1);
        let width = |length: usize, places: usize| {
            let point = |places: usize| usize::from(places > 0);
            (length + most + point(most)).saturating_sub(places + point(places))
        };
        let width = width(first, places).max(width(last, last_places));
        format!("%0{width}.{most}f")
    }
}

fn small(number: &Number) -> Option<u64> {
    let whole = number.scale() == 0;
    let number = number.to_i64().filter(|_| whole)?;
    u64::try_from(number).ok()
}
