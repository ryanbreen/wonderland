//! Functions of the script language for bytes, encodings, other forms of a text, chance, and
//! dates: Vim's reference manual, builtin.txt. They only look at what they are given.
use super::{
    encoding::Encoding,
    json,
    maps::shown as shown_keys,
    texts::{about, in_utf16, number_at, text_at},
    value::{blob, fits, fits_items, still_wanted, Change, Value, MOST_NESTED},
    Result,
};
use bu_bytes::{ByteSlice, Unit};
use std::cell::Cell;
use Value::{Number, Text};

const BAD_ARGUMENT: &str = "E475: Invalid argument:";
const NOT_FROM: &str = "E1515: Unable to convert from '%s' encoding";
const NOT_TO: &str = "E1516: Unable to convert to '%s' encoding";
const NO_BYTE: &str = "E1239: Invalid value for blob:";
const NO_OPEN: &str = "E219: Missing {.";
const NO_CLOSE: &str = "E220: Missing }.";

/// What such a function makes of its arguments, whose kinds were right, or None for another one.
pub(crate) fn call(name: &[u8], given: &[Value]) -> Option<Result<Value>> {
    let text = |at| text_at(given, at);
    let run = || -> Result<Option<Value>> {
        Ok(Some(match (name, given.first()) {
            (b"base64_encode", Some(Value::Blob(bytes))) => {
                Text(base64(&bytes.items.borrow()).into_bytes())
            }
            (b"base64_decode", _) => {
                let text = text(0)?;
                blob(from_base64(&text).ok_or_else(|| about(&text, BAD_ARGUMENT))?)
            }
            (b"blob2list", Some(Value::Blob(bytes))) => {
                let bytes = bytes.items.borrow();
                fits_items(bytes.len())?;
                bytes
                    .iter()
                    .map(|&b| Number(b.into()))
                    .collect::<Vec<_>>()
                    .into()
            }
            (b"list2blob", Some(Value::List(list))) => {
                let byte = |item: &Value| -> Result<u8> {
                    let n = item.number()?;
                    u8::try_from(n).map_err(|_| about(n.to_string().as_bytes(), NO_BYTE))
                };
                blob(
                    list.items
                        .borrow()
                        .iter()
                        .map(byte)
                        .collect::<Result<_>>()?,
                )
            }
            (b"blob2str", Some(Value::Blob(bytes))) => {
                texts_in(&bytes.items.borrow(), &encoding_of(given.get(1))?)?
            }
            (b"str2blob", Some(Value::List(list))) => {
                blob(bytes_of(&list.items.borrow(), &encoding_of(given.get(1))?)?)
            }
            (b"charclass", _) => {
                let text = text(0)?;
                Number(match text.units().next() {
                    Some(Unit::Scalar(c)) => super::classes::class(c).into(),
                    Some(Unit::Invalid(_)) => 1,
                    None => 0,
                })
            }
            (b"strtrans", _) => Text(printable(&text(0)?)),
            (b"strutf16len", _) => {
                let each = in_utf16(&text(0)?, number_at(given, 1, 0)? != 0);
                each.iter().map(|(_, units)| units).sum::<usize>().into()
            }
            (b"utf16idx", _) => {
                let (text, at) = (text(0)?, number_at(given, 1, 0)?);
                let each = in_utf16(&text, number_at(given, 2, 0)? != 0);
                let by_number = number_at(given, 3, 0)? != 0;
                let length = if by_number { each.len() } else { text.len() };
                let Some(at) = usize::try_from(at).ok().filter(|&at| at <= length) else {
                    return Ok(Some(Number(-1)));
                };
                let before = match by_number || at == length {
                    true => at.min(each.len()),
                    false => each.partition_point(|&(start, _)| start <= at).max(1) - 1,
                };
                each[..before]
                    .iter()
                    .map(|(_, units)| units)
                    .sum::<usize>()
                    .into()
            }
            (b"js_encode", Some(value)) => Text(json::encoded(value, true)?),
            (b"json_encode", Some(value)) => Text(json::encoded(value, false)?),
            (b"js_decode", _) => json::decoded(&text(0)?, true)?,
            (b"json_decode", _) => json::decoded(&text(0)?, false)?,
            (b"keytrans", _) => {
                let text = text(0)?;
                let part = |part: &[u8]| {
                    if part.is_empty() {
                        Vec::new()
                    } else {
                        shown_keys(part)
                    }
                };
                let parts: Vec<_> = text.split(|b| *b == b'<').map(part).collect();
                Text(parts.join(&b"<lt>"[..]))
            }
            (b"gettext", _) => Text(text(0)?),
            // Nothing here is translated, so that the plural of English counts.
            (b"ngettext", _) => Text(text(usize::from(number_at(given, 2, 0)? != 1))?),
            (b"glob2regpat", _) => Text(pattern_of_names(&text(0)?)?),
            (b"iconv", _) => {
                let text = text(0)?;
                let made = converted(&text, &given[1].text()?, &given[2].text()?);
                // Measured: a text has no byte 0, so that one of 16 bits stays what it was.
                Text(made.filter(|made| !made.contains(&0)).unwrap_or(text))
            }
            (b"id", Some(value)) => Text(match value {
                Value::Function(_) => Vec::new(),
                value => value.place().map_or(Vec::new(), |place| {
                    format!("{:x}", place.addr()).into_bytes()
                }),
            }),
            (b"typename", Some(value)) => Text(kind_of(value, 0)?.into_bytes()),
            (b"sha256", _) => {
                let mut digest = bu_hash::new("sha256", None).ok_or(BAD_ARGUMENT)?;
                digest.update(&text(0)?);
                let digest = digest.finish();
                Text(
                    digest
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>()
                        .into(),
                )
            }
            (b"srand", None) => numbers(seeded(from_chance())),
            (b"srand", Some(seed)) => numbers(seeded(seed.number()? as u32)),
            (b"rand", seed) => rand(seed)?,
            (b"strptime", _) => {
                let (format, text) = (text(0)?, text(1)?);
                Number(time_in(&format, &text).unwrap_or(0))
            }
            (b"err_teapot", what) => {
                let away = matches!(what, Some(what) if what.is_true()?);
                return Err(match away {
                    true => "E503: Coffee is currently not available",
                    false => "E418: I'm a teapot",
                });
            }
            // What nothing refers to goes away by itself, but for values that hold each other.
            (b"garbagecollect", _) => {
                super::cycles::collect();
                Number(0)
            }
            // No event comes from outside.
            (b"eventhandler", _) => Number(0),
            _ => return Ok(None),
        }))
    };
    run().transpose()
}

/// RFC 4648, 4: base 64, with its padding.
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for part in bytes.chunks(3) {
        let whole = part.iter().fold(0u32, |n, &b| n << 8 | u32::from(b));
        let whole = whole << (8 * (3 - part.len()));
        for at in 0..4 {
            out.push(match at <= part.len() {
                true => char::from(BASE64[(whole >> (18 - 6 * at) & 63) as usize]),
                false => '=',
            });
        }
    }
    out
}
fn from_base64(text: &[u8]) -> Option<Vec<u8>> {
    if text.len() % 4 != 0 {
        return None;
    }
    let end = text
        .iter()
        .rev()
        .take(2)
        .take_while(|b| **b == b'=')
        .count();
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    for part in text[..text.len() - end].chunks(4) {
        let mut whole = 0;
        for b in part {
            whole = whole << 6 | BASE64.iter().position(|known| known == b)? as u32;
        }
        whole <<= 6 * (4 - part.len());
        out.extend_from_slice(&whole.to_be_bytes()[1..part.len()]);
    }
    Some(out)
}

/// The name of an encoding in the options of blob2str() and str2blob(): "none" converts nothing.
fn encoding_of(options: Option<&Value>) -> Result<Vec<u8>> {
    let Some(Value::Dict(options)) = options else {
        return Ok(b"utf-8".to_vec());
    };
    let name = options
        .items
        .borrow()
        .get(&b"encoding"[..])
        .map(Value::text);
    name.unwrap_or(Ok(b"utf-8".to_vec()))
}
/// The texts between the line ends of some bytes, in which a byte 0 is a newline.
fn texts_in(bytes: &[u8], encoding: &[u8]) -> Result<Value> {
    if bytes.is_empty() {
        return Ok(Vec::new().into());
    }
    let wrong = || about(encoding, NOT_FROM);
    let known = Encoding::from_name(encoding);
    let mut items = Vec::new();
    for line in bytes
        .strip_suffix(b"\n")
        .unwrap_or(bytes)
        .split(|&b| b == b'\n')
    {
        let line: Vec<u8> = line
            .iter()
            .map(|&b| if b == 0 { b'\n' } else { b })
            .collect();
        items.push(Text(match known {
            _ if encoding == b"none" => line,
            None => return Err(wrong()),
            Some(known) if known.converts() => known.decode(&line).ok_or_else(wrong)?,
            Some(_) if std::str::from_utf8(&line).is_err() => return Err(wrong()),
            Some(_) => line,
        }));
    }
    Ok(items.into())
}
fn bytes_of(items: &[Value], encoding: &[u8]) -> Result<Vec<u8>> {
    let wrong = || about(encoding, NOT_TO);
    let mut out = Vec::new();
    for (i, item) in items.iter().enumerate() {
        // Measured: something else than a text leaves nothing.
        let Text(text) = item else {
            return Ok(Vec::new());
        };
        out.extend(if i > 0 { &b"\n"[..] } else { b"" });
        let text: Vec<u8> = text
            .iter()
            .map(|&b| if b == b'\n' { 0 } else { b })
            .collect();
        if std::str::from_utf8(&text).is_err() {
            return Err(wrong());
        }
        out.extend(match Encoding::from_name(encoding) {
            _ if encoding == b"none" => text,
            None => return Err(wrong()),
            Some(known) if known.converts() => known.encode(&text).map_err(|_| wrong())?,
            Some(_) => text,
        });
        fits(out.len())?;
    }
    Ok(out)
}
/// iconv(): a character that the other encoding cannot have is a question mark there. None for
/// an encoding that is not here.
fn converted(text: &[u8], from: &[u8], to: &[u8]) -> Option<Vec<u8>> {
    let known = |name: &[u8]| match name.eq_ignore_ascii_case(b"ascii") {
        true => Some(None),
        false => Encoding::from_name(name).map(Some),
    };
    let (from, to) = (known(from)?, known(to)?);
    let plain = match from {
        Some(from) if from.converts() => from.decode(text)?,
        _ => text.to_vec(),
    };
    let mut out = Vec::new();
    for unit in plain.units() {
        let Unit::Scalar(c) = unit else {
            out.push(b'?');
            continue;
        };
        let one = c.to_string().into_bytes();
        match to {
            None if c.is_ascii() => out.extend(one),
            Some(to) if !to.converts() => out.extend(one),
            Some(to) => out.extend(to.encode(&one).unwrap_or(b"?".to_vec())),
            None => out.push(b'?'),
        }
    }
    Some(out)
}

/// Whether Vim shows a character by its number: those that only change how others look, and the
/// halves of a pair. Measured with every one up to U+20000.
pub(crate) fn is_hidden(n: u32) -> bool {
    matches!(
        n,
        0x80..=0x9f
            | 0x70f
            | 0x180b..=0x180e
            | 0x200b..=0x200f
            | 0x202a..=0x202e
            | 0x2060..=0x206f
            | 0xd800..=0xdfff
            | 0xfeff
            | 0xfff9..=0xfffb
            | 0xfffe
            | 0xffff
    )
}
/// strtrans(): a text whose control characters can be seen.
fn printable(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for (at, unit) in text.unit_indices() {
        match unit {
            Unit::Scalar(c) if c.is_ascii_control() => {
                out.extend([b'^', if c == '\n' { b'@' } else { c as u8 ^ 0x40 }]);
            }
            Unit::Scalar(c) if is_hidden(c.into()) => {
                out.extend(format!("<{:02x}>", u32::from(c)).bytes());
            }
            Unit::Invalid(b) => out.extend(format!("<{b:02x}>").bytes()),
            unit => out.extend_from_slice(&text[at..at + unit.width()]),
        }
    }
    out
}

/// glob2regpat(): the pattern that a pattern of file names stands for. Vim's reference manual,
/// file-pattern.
fn pattern_of_names(names: &[u8]) -> Result<Vec<u8>> {
    let stars = names.iter().take_while(|b| **b == b'*').count();
    if stars == names.len() && stars > 0 {
        return Ok(b".*".to_vec());
    }
    let mut out = if stars > 0 { Vec::new() } else { b"^".to_vec() };
    let mut rest = &names[stars..];
    let mut depth = 0;
    let mut open_end = false;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        open_end = false;
        match (b, rest) {
            (b'*', _) => {
                rest = &rest[rest.iter().take_while(|b| **b == b'*').count()..];
                open_end = rest.is_empty();
                out.extend(if open_end { &b""[..] } else { b".*" });
            }
            (b'?', _) => out.push(b'.'),
            (b'.' | b'~', _) => out.extend([b'\\', b]),
            (b'{', _) => {
                depth += 1;
                out.extend(b"\\(");
            }
            (b'}', _) => {
                depth -= 1;
                if depth < 0 {
                    return Err(NO_OPEN);
                }
                out.extend(b"\\)");
            }
            (b',', _) if depth > 0 => out.extend(b"\\|"),
            (b'\\', [b'\\', b'\\', b'{', tail @ ..]) => {
                out.extend(b"\\{");
                rest = tail;
            }
            (b'\\', [c @ (b'?' | b',' | b'{' | b'}' | b'%' | b'#' | b' '), tail @ ..]) => {
                out.push(*c);
                rest = tail;
            }
            (b'\\', [c, tail @ ..]) => {
                out.extend([b'\\', *c]);
                rest = tail;
            }
            _ => out.push(b),
        }
    }
    if depth > 0 {
        return Err(NO_CLOSE);
    }
    out.extend(if open_end { &b""[..] } else { b"$" });
    Ok(out)
}

/// typename(): the type of a value as Vim9 script names it. Items of more than one are "any".
fn kind_of(value: &Value, depth: usize) -> Result<String> {
    let kind = known_kind(value, depth)?;
    Ok(kind.replace('?', "any"))
}
/// The same with a question mark for items that are not there.
fn known_kind(value: &Value, depth: usize) -> Result<String> {
    still_wanted()?;
    let items = |items: &mut dyn Iterator<Item = &Value>| -> Result<String> {
        let mut common = "?".to_owned();
        for item in items {
            common = both(&common, &known_kind(item, depth + 1)?);
        }
        Ok(common)
    };
    Ok(match value {
        Value::List(_) | Value::Dict(_) if depth >= MOST_NESTED / 10 => "any".to_owned(),
        Value::List(list) => format!("list<{}>", items(&mut list.items.borrow().iter())?),
        Value::Dict(dict) => format!("dict<{}>", items(&mut dict.items.borrow().values())?),
        Value::Function(_) => "func(...): any".to_owned(),
        value => value.kind_name().to_owned(),
    })
}
fn both(a: &str, b: &str) -> String {
    let inner = |kind: &str, of: &str| -> Option<String> {
        Some(kind.strip_prefix(of)?.strip_suffix('>')?.to_owned())
    };
    if a == b || b == "?" {
        return a.to_owned();
    }
    if a == "?" {
        return b.to_owned();
    }
    for of in ["list<", "dict<"] {
        if let (Some(a), Some(b)) = (inner(a, of), inner(b, of)) {
            return format!("{of}{}>", both(&a, &b));
        }
    }
    "any".to_owned()
}

thread_local! {
    /// What rand() without an argument goes on from.
    static CHANCE: Cell<Option<[u32; 4]>> = const { Cell::new(None) };
}
fn numbers(state: [u32; 4]) -> Value {
    state.map(|n| Number(n.into())).to_vec().into()
}
fn from_chance() -> u32 {
    let mut bytes = [0; 4];
    let random = std::fs::File::open("/dev/urandom");
    let read = random.and_then(|mut file| std::io::Read::read_exact(&mut file, &mut bytes));
    match read {
        Ok(()) => u32::from_ne_bytes(bytes),
        Err(_) => std::process::id() ^ super::buffer::history::now() as u32,
    }
}
/// Vim's reference manual, srand(): a state of xoshiro128** (D. Blackman and S. Vigna), which
/// splitmix32 makes from one number.
fn seeded(mut seed: u32) -> [u32; 4] {
    [(); 4].map(|()| {
        seed = seed.wrapping_add(0x9e37_79b9);
        let mut z = seed;
        z = (z ^ z >> 16).wrapping_mul(0x85eb_ca6b);
        z = (z ^ z >> 13).wrapping_mul(0xc2b2_ae35);
        z ^ z >> 16
    })
}
fn next_of(state: &mut [u32; 4]) -> u32 {
    let result = state[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
    let shifted = state[1] << 9;
    state[2] ^= state[0];
    state[3] ^= state[1];
    state[1] ^= state[2];
    state[0] ^= state[3];
    state[2] ^= shifted;
    state[3] = state[3].rotate_left(11);
    result
}
fn rand(seed: Option<&Value>) -> Result<Value> {
    let Some(seed) = seed else {
        let mut state = CHANCE.take().unwrap_or_else(|| seeded(from_chance()));
        let result = next_of(&mut state);
        CHANCE.set(Some(state));
        return Ok(Number(result.into()));
    };
    let wrong = || match seed.text() {
        Ok(text) => about(&text, BAD_ARGUMENT),
        Err(error) => error,
    };
    let Value::List(list) = seed else {
        return Err(wrong());
    };
    let items = list.items.borrow().clone();
    let [Number(a), Number(b), Number(c), Number(d)] = items[..] else {
        return Err(wrong());
    };
    (0..4).try_for_each(|at| list.allows(Change::At(at)))?;
    let mut state = [a, b, c, d].map(|n| n as u32);
    let result = next_of(&mut state);
    *list.items.borrow_mut() = state.map(|n| Number(n.into())).to_vec();
    Ok(Number(result.into()))
}

/// What strptime() has read so far. Measured: what a format does not say is that of the day
/// before January 1, 1900.
#[derive(Default)]
struct Told {
    year: i64,
    /// The first two digits of the year, and whether its last two came.
    century: Option<i64>,
    month: Option<i64>,
    day: i64,
    clock: [i64; 3],
    /// An hour of twelve, and whether it is after noon.
    half: bool,
    noon: bool,
    of_year: Option<i64>,
    weekday: Option<i64>,
    /// The number of the week, and the day that it starts with.
    week: Option<(i64, i64)>,
    seconds: Option<i64>,
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// How many days there are from the first of 1970 to that of a month.
fn days_to(year: i64, month: i64) -> i64 {
    // The year starts in March, so that a leap day is its last.
    let year = if month < 2 { year - 1 } else { year };
    let from_march = (month + 10) % 12;
    let leaps = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    365 * year + leaps + (153 * from_march + 2) / 5 - 719_468
}

/// The time that a text tells in a form: strptime() of POSIX.1-2024.
fn time_in(format: &[u8], text: &[u8]) -> Option<i64> {
    let mut told = Told::default();
    read_time(format, &mut &text[..], &mut told, 0)?;
    if let Some(seconds) = told.seconds {
        return Some(seconds);
    }
    let year = 1900
        + match told.century {
            Some(century) => century * 100 - 1900 + told.year.rem_euclid(100),
            None => told.year,
        };
    let first = days_to(year, 0);
    let mut day = days_to(year, told.month.unwrap_or(0)) + told.day - 1;
    if told.month.is_none() && told.day == 0 {
        if let Some(of_year) = told.of_year {
            day = first + of_year;
        } else if let (Some((week, starts)), Some(weekday)) = (told.week, told.weekday) {
            let weekday_of_first = (first + 4).rem_euclid(7);
            let first_week = first + (starts - weekday_of_first).rem_euclid(7);
            day = first_week + (week - 1) * 7 + (weekday - starts).rem_euclid(7);
        }
    }
    let [mut hour, minute, second] = told.clock;
    if told.half {
        hour = hour % 12 + if told.noon { 12 } else { 0 };
    }
    let wall = day * 86_400 + hour * 3600 + minute * 60 + second;
    let zone = bu_time::Zone::load(std::env::var("TZ").ok().as_deref()).ok()?;
    zone.told(wall, None, &mut 0).ok()
}
fn read_time(format: &[u8], text: &mut &[u8], told: &mut Told, depth: usize) -> Option<()> {
    let mut rest = format;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        if b.is_ascii_whitespace() {
            *text = text.trim_ascii_start();
            continue;
        }
        if b != b'%' {
            *text = text.strip_prefix(&[b])?;
            continue;
        }
        let (mut kind, mut tail) = rest.split_first()?;
        if let b'E' | b'O' = kind {
            (kind, tail) = tail.split_first()?;
        }
        rest = tail;
        let mut number = |digits: usize, range: std::ops::RangeInclusive<i64>| -> Option<i64> {
            *text = text.trim_ascii_start();
            let count = text
                .iter()
                .take(digits)
                .take_while(|b| b.is_ascii_digit())
                .count();
            let (number, after) = text.split_at(count);
            let number: i64 = std::str::from_utf8(number).ok()?.parse().ok()?;
            *text = after;
            range.contains(&number).then_some(number)
        };
        match kind {
            b'd' | b'e' => told.day = number(2, 1..=31)?,
            b'm' => told.month = Some(number(2, 1..=12)? - 1),
            b'Y' => (told.year, told.century) = (number(4, 0..=9999)? - 1900, None),
            b'y' => {
                let year = number(2, 0..=99)?;
                told.year = if year < 69 { year + 100 } else { year };
            }
            b'C' => told.century = Some(number(2, 0..=99)?),
            b'H' | b'k' => (told.clock[0], told.half) = (number(2, 0..=23)?, false),
            b'I' | b'l' => (told.clock[0], told.half) = (number(2, 1..=12)?, true),
            b'M' => told.clock[1] = number(2, 0..=59)?,
            b'S' => told.clock[2] = number(2, 0..=61)?,
            b'j' => told.of_year = Some(number(3, 1..=366)? - 1),
            b'U' => told.week = Some((number(2, 0..=53)?, 0)),
            b'W' => told.week = Some((number(2, 0..=53)?, 1)),
            b'V' => drop(number(2, 0..=53)?),
            b'G' => drop(number(4, 0..=9999)?),
            b'g' => drop(number(2, 0..=99)?),
            b'u' => told.weekday = Some(number(1, 1..=7)? % 7),
            b'w' => told.weekday = Some(number(1, 0..=6)?),
            b's' => told.seconds = Some(number(20, 0..=i64::MAX)?),
            b'b' | b'B' | b'h' => told.month = Some(name_in(text, &MONTHS)?),
            b'a' | b'A' => told.weekday = Some(name_in(text, &DAYS)?),
            b'p' | b'P' => told.noon = name_in(text, &["AM ", "PM "])? == 1,
            b'n' | b't' => *text = text.trim_ascii_start(),
            b'%' => *text = text.strip_prefix(b"%")?,
            b'Z' => {}
            b'z' => {
                *text = text.trim_ascii_start();
                let (_, after) = text.split_first().filter(|(b, _)| b"+-".contains(b))?;
                let digits = after
                    .iter()
                    .take(5)
                    .take_while(|b| b.is_ascii_digit() || **b == b':');
                *text = &after[digits.count()..];
            }
            _ => {
                let whole: &[u8] = match kind {
                    b'c' => b"%a %b %e %H:%M:%S %Y",
                    b'D' | b'x' => b"%m/%d/%y",
                    b'F' => b"%Y-%m-%d",
                    b'R' => b"%H:%M",
                    b'r' => b"%I:%M:%S %p",
                    b'T' | b'X' => b"%H:%M:%S",
                    _ => return None,
                };
                (depth < 2).then_some(())?;
                read_time(whole, text, told, depth + 1)?;
            }
        }
    }
    Some(())
}
/// Which of some names a text goes on with: a whole one, or its first three letters.
fn name_in(text: &mut &[u8], names: &[&str]) -> Option<i64> {
    let starts = |name: &str| {
        let start = text.get(..name.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(name.as_bytes()))
    };
    for (at, name) in names.iter().enumerate() {
        for name in [name.trim_end(), name[..3].trim_end()] {
            if starts(name) {
                *text = &text[name.len()..];
                return Some(at as i64);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_counted_across_leap_years() {
        assert_eq!(days_to(1970, 0), 0);
        assert_eq!(days_to(2000, 2), 11_017);
        assert_eq!(days_to(1900, 0), -25_567);
    }
}
