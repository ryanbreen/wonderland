//! The functions of the script language that only look at what they are given: Vim's reference
//! manual, builtin.txt.
use super::{
    columns::Columns,
    expression::{place_of, OUTSIDE},
    value::{
        constant, counted, digits, fits, folded, number_of, parsed, still_wanted, Shared, Special,
        Value, FLOAT_NUMBER, MOST_NESTED, TOO_LARGE as LONG_RANGE,
    },
    Result,
};
use bu_bytes::{ByteSlice, Unit};
use std::{cmp::Ordering, collections::BTreeMap};
use Value::{Float, Number, Text};

pub(crate) const LIST: &str = "E714: List required";
pub(crate) const DICT: &str = "E715: Dictionary required";
pub(crate) const EITHER: &str = "E712: Argument must be a List or Dictionary";
const NO_LENGTH: &str = "E701: Invalid type for len()";
const FEW_FOR_FORMAT: &str = "E766: Insufficient arguments for printf()";
const MANY_FOR_FORMAT: &str = "E767: Too many arguments for printf()";
const NO_STRIDE: &str = "E726: Stride is zero";
const START_PAST: &str = "E727: Start past end";
const NO_DIRECTION: &str = "E475: Invalid argument: the direction of trim() is 0, 1, or 2";
const UNEVEN: &str = "E475: Invalid argument: the two texts of tr() are not equally long";
const NOT_JSON: &str = "E491: JSON decode error at";
/// The most items that a function makes by itself.
const MOST: i64 = 50_000_000;

/// An argument that can be missing.
pub(crate) fn number_at(given: &[Value], at: usize, usual: i64) -> Result<i64> {
    given.get(at).map_or(Ok(usual), Value::number)
}
pub(crate) fn text_at(given: &[Value], at: usize) -> Result<Vec<u8>> {
    given.get(at).map_or(Ok(Vec::new()), Value::text)
}
fn list_of(value: &Value) -> Result<Vec<Value>> {
    match value {
        Value::List(list) => Ok(list.items.borrow().clone()),
        _ => Err(LIST),
    }
}

/// What such a function makes of its arguments, whose count was right, or None for another one.
pub(crate) fn call(name: &[u8], given: &[Value]) -> Option<Result<Value>> {
    let known = in_text(name, given)
        .or_else(|| of_numbers(name, given))
        .or_else(|| of_lists(name, given))?;
    Some(known)
}

/// The bytes where the characters of a text start, and its end. With `whole` those that go on
/// top of another count with it.
fn starts(text: &[u8], whole: bool) -> Vec<usize> {
    let mut all = Vec::new();
    for (at, unit) in text.unit_indices() {
        let on_top = |c: char| bu_locale::wcwidth(c) == 0 && !c.is_control();
        match unit {
            Unit::Scalar(c) if whole && !all.is_empty() && !c.is_ascii() && on_top(c) => {}
            _ => all.push(at),
        }
    }
    all.push(text.len());
    all
}
fn slice_of(text: &[u8], start: i64, length: Option<i64>, whole: bool) -> Vec<u8> {
    let starts = starts(text, whole);
    let last = starts.len() as i64 - 1;
    let end = length
        .map_or(last, |length| start.saturating_add(length))
        .clamp(0, last);
    let start = start.clamp(0, last);
    text.get(starts[start as usize]..starts[end as usize])
        .unwrap_or_default()
        .to_vec()
}
/// The first place of a text in another one from an offset on, or the last one up to it.
fn place_in(text: &[u8], part: &[u8], from: i64) -> Option<usize> {
    let from = usize::try_from(from).unwrap_or(0);
    let rest = text.get(from..)?;
    if part.is_empty() {
        return Some(from);
    }
    rest.windows(part.len())
        .position(|w| w == part)
        .map(|at| at + from)
}

fn in_text(name: &[u8], given: &[Value]) -> Option<Result<Value>> {
    let text = |at| text_at(given, at);
    let number = |at, usual| number_at(given, at, usual);
    let run = || -> Result<Option<Value>> {
        Ok(Some(match name {
            b"strlen" => text(0)?.len().into(),
            b"len" => match &given[0] {
                Value::List(list) => list.items.borrow().len().into(),
                Value::Dict(dict) => dict.items.borrow().len().into(),
                Number(_) | Text(_) => text(0)?.len().into(),
                _ => return Err(NO_LENGTH),
            },
            b"strchars" => (starts(&text(0)?, number(1, 0)? != 0).len() - 1).into(),
            b"strcharlen" => (starts(&text(0)?, true).len() - 1).into(),
            b"strcharpart" => {
                let length = given.get(2).map(Value::number).transpose()?;
                let start = number(1, 0)?;
                // What is before the start counts too.
                Text(slice_of(&text(0)?, start, length, number(3, 0)? != 0))
            }
            b"strgetchar" => {
                let text = text(0)?;
                let at = usize::try_from(number(1, 0)?).ok();
                let unit = at.and_then(|at| text.units().nth(at));
                Number(unit.map_or(-1, code))
            }
            b"strpart" => {
                let (text, start) = (text(0)?, number(1, 0)?);
                if number(3, 0)? != 0 {
                    let rest = text.get(start.max(0) as usize..).unwrap_or_default();
                    return Ok(Some(Text(slice_of(rest, 0, Some(number(2, 0)?), false))));
                }
                let last = text.len() as i64;
                let end = number(2, last)?.saturating_add(start).clamp(0, last);
                let start = start.clamp(0, last);
                Text(
                    text.get(start as usize..end as usize)
                        .unwrap_or_default()
                        .to_vec(),
                )
            }
            b"slice" => {
                let whole = |last: i64| -> Result<(i64, i64)> {
                    let at = |n: i64| counted(n, last as usize).clamp(0, last);
                    let (start, end) = (at(number(1, 0)?), at(number(2, last)?));
                    Ok((start, end - start))
                };
                match &given[0] {
                    Value::List(list) => {
                        let items = list.items.borrow();
                        let (start, count) = whole(items.len() as i64)?;
                        let some = items
                            .iter()
                            .skip(start as usize)
                            .take(count.max(0) as usize);
                        some.cloned().collect::<Vec<_>>().into()
                    }
                    value => {
                        let text = value.text()?;
                        let (start, count) = whole(starts(&text, true).len() as i64 - 1)?;
                        Text(slice_of(&text, start, Some(count.max(0)), true))
                    }
                }
            }
            b"stridx" => {
                let at = place_in(&text(0)?, &text(1)?, number(2, 0)?);
                Number(at.map_or(-1, |at| at as i64))
            }
            b"strridx" => {
                let (text, part) = (text(0)?, text(1)?);
                let last = number(2, text.len() as i64)?;
                let last = usize::try_from(last).ok();
                let at = last.and_then(|last| {
                    (0..=last.min(text.len()))
                        .rev()
                        .find(|&at| text[at..].starts_with(&part))
                });
                Number(at.map_or(-1, |at| at as i64))
            }
            b"split" => return split_text(given).map(Some),
            b"join" => {
                let between = if given.len() > 1 {
                    text(1)?
                } else {
                    b" ".to_vec()
                };
                let mut out = Vec::new();
                for (i, item) in list_of(&given[0])?.iter().enumerate() {
                    out.extend_from_slice(if i > 0 { &between } else { b"" });
                    out.extend(item.echoed()?);
                    fits(out.len())?;
                }
                Text(out)
            }
            b"printf" => Text(formatted(given)?),
            b"repeat" => {
                let count = number(1, 0)?.max(0);
                match &given[0] {
                    Value::List(list) => {
                        let items = list.items.borrow();
                        if count.saturating_mul(items.len() as i64) > MOST {
                            return Err(LONG_RANGE);
                        }
                        // An empty list is empty however often it comes.
                        let count = if items.is_empty() { 0 } else { count };
                        let all = (0..count).flat_map(|_| items.iter().cloned());
                        all.collect::<Vec<_>>().into()
                    }
                    value => {
                        let text = value.text()?;
                        if count.saturating_mul(text.len() as i64) > MOST * 20 {
                            return Err(LONG_RANGE);
                        }
                        Text(text.repeat(count as usize))
                    }
                }
            }
            b"tr" => {
                let (from, to) = (text(1)?, text(2)?);
                let (from, to): (Vec<_>, Vec<_>) = (from.units().collect(), to.units().collect());
                if from.len() != to.len() {
                    return Err(UNEVEN);
                }
                let mut out = bu_bytes::ByteString::default();
                for unit in text(0)?.units() {
                    let at = from.iter().position(|one| *one == unit);
                    out.push_unit(at.map_or(unit, |at| to[at]));
                }
                Text(out.0)
            }
            b"trim" => {
                let (text, mask, side) = (text(0)?, text(1)?, number(2, 0)?);
                if !(0..=2).contains(&side) {
                    return Err(NO_DIRECTION);
                }
                let mask: Vec<_> = mask.units().collect();
                let goes = |unit: Unit| match mask.is_empty() {
                    true => matches!(unit, Unit::Scalar(c) if c <= ' ' || c == '\u{a0}'),
                    false => mask.contains(&unit),
                };
                let (mut start, mut end) = (0, text.len());
                while let Some(unit) = text[start..end].units().next().filter(|_| side != 2) {
                    if !goes(unit) {
                        break;
                    }
                    start += unit.width();
                }
                while let Some(unit) = text[start..end].units().next_back().filter(|_| side != 1) {
                    if !goes(unit) {
                        break;
                    }
                    end -= unit.width();
                }
                Text(text[start..end].to_vec())
            }
            b"escape" => {
                let (text, chars) = (text(0)?, text(1)?);
                let escaped = |b: &u8| match chars.contains(b) {
                    true => vec![b'\\', *b],
                    false => vec![*b],
                };
                Text(text.iter().flat_map(escaped).collect())
            }
            b"shellescape" => {
                let text = super::names::quoted_for_shell(&text(0)?);
                if number(1, 0)? == 0 {
                    return Ok(Some(Text(text)));
                }
                // For :! and the like, where these stand for something.
                let special = |b: &u8| match b"!%#<\n".contains(b) {
                    true => vec![b'\\', *b],
                    false => vec![*b],
                };
                Text(text.iter().flat_map(special).collect())
            }
            b"fnameescape" => {
                let name = text(0)?;
                let mut out = Vec::new();
                if matches!(name[..], [b'>' | b'+', ..] | [b'-']) {
                    out.push(b'\\');
                }
                for b in name {
                    out.extend(if b" \t\n*?[{`$\\%#'\"|!<".contains(&b) {
                        &b"\\"[..]
                    } else {
                        b""
                    });
                    out.push(b);
                }
                Text(out)
            }
            b"char2nr" => Number(text(0)?.units().next().map_or(0, code)),
            b"nr2char" => {
                let c = u32::try_from(number(0, 0)?).ok().and_then(char::from_u32);
                Text(c.map_or(Vec::new(), |c| c.to_string().into_bytes()))
            }
            b"str2nr" => {
                let text = text(0)?;
                let text = text.trim_ascii_start();
                let (sign, rest) = match text {
                    [b'-', rest @ ..] => (-1, rest),
                    [b'+', rest @ ..] => (1, rest),
                    rest => (1, rest),
                };
                let radix = match number(1, 10)? {
                    radix @ (2 | 8 | 10 | 16) => radix as u32,
                    _ => return Err("E474: Invalid argument"),
                };
                let prefix = match (radix, rest) {
                    (16, [b'0', b'x' | b'X', ..])
                    | (2, [b'0', b'b' | b'B', ..])
                    | (8, [b'0', b'o' | b'O', ..]) => 2,
                    _ => 0,
                };
                Number(sign * digits(&mut &rest[..], radix, prefix).unwrap_or(0))
            }
            b"str2list" => {
                let text = text(0)?;
                text.units()
                    .map(|unit| Number(code(unit)))
                    .collect::<Vec<_>>()
                    .into()
            }
            b"list2str" => {
                let mut out = Vec::new();
                for item in list_of(&given[0])? {
                    let c = u32::try_from(item.number()?).ok().and_then(char::from_u32);
                    out.extend(c.map(|c| c.to_string().into_bytes()).unwrap_or_default());
                }
                Text(out)
            }
            b"string" => Text(given[0].written()?),
            b"tolower" => Text(String::from_utf8_lossy(&text(0)?).to_lowercase().into()),
            b"toupper" => Text(String::from_utf8_lossy(&text(0)?).to_uppercase().into()),
            b"byteidx" | b"byteidxcomp" => {
                let text = text(0)?;
                let starts = starts(&text, name == b"byteidx");
                let at = usize::try_from(number(1, 0)?)
                    .ok()
                    .and_then(|n| starts.get(n));
                Number(at.map_or(-1, |&at| at as i64))
            }
            b"charidx" => {
                let (text, at) = (text(0)?, number(1, 0)?);
                let starts = starts(&text, number(2, 0)? == 0);
                let inside = (0..text.len() as i64).contains(&at);
                let before = starts.iter().filter(|&&start| start as i64 <= at).count();
                Number(if inside { before as i64 - 1 } else { -1 })
            }
            b"pathshorten" => Text(shortened(&text(0)?, number(1, 1)?.max(1) as usize)),
            b"simplify" => Text(simplified(&text(0)?)),
            b"json_encode" => {
                let mut out = Vec::new();
                encode(&given[0], &mut Vec::new(), &mut out)?;
                Text(out)
            }
            b"json_decode" => {
                let text = text(0)?;
                let mut s = text.trim_ascii();
                let value = decode(&mut s, 0)?;
                if !s.trim_ascii().is_empty() {
                    return Err(NOT_JSON);
                }
                value
            }
            _ => return Ok(None),
        }))
    };
    run().transpose()
}

fn code(unit: Unit) -> i64 {
    match unit {
        Unit::Scalar(c) => u32::from(c).into(),
        Unit::Invalid(b) => b.into(),
    }
}
/// split() where the pattern is not one: blanks between words.
fn split_text(given: &[Value]) -> Result<Value> {
    let text = text_at(given, 0)?;
    let words = text.split(|b| b.is_ascii_whitespace());
    let words = words.filter(|word| !word.is_empty());
    Ok(words.map(Value::from).collect::<Vec<_>>().into())
}
/// Whether split() needs a pattern.
pub(crate) fn splits_by_pattern(given: &[Value]) -> Result<bool> {
    Ok(!text_at(given, 1)?.is_empty() || number_at(given, 2, 0)? != 0)
}

fn shortened(path: &[u8], length: usize) -> Vec<u8> {
    let parts: Vec<_> = path.split(|&b| b == b'/').collect();
    let last = parts.len() - 1;
    let short = parts.iter().enumerate().map(|(i, part)| {
        let dots = part.iter().take_while(|b| b".~".contains(b)).count();
        let ends: Vec<_> = part[dots..].unit_indices().map(|(at, _)| at).collect();
        match ends.get(length).filter(|_| i < last) {
            Some(end) => &part[..dots + end],
            None => part,
        }
    });
    short.collect::<Vec<_>>().join(&b'/')
}
fn simplified(path: &[u8]) -> Vec<u8> {
    let whole = path.starts_with(b"/");
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in path.split(|&b| b == b'/') {
        match part {
            b"" | b"." => {}
            b".." if parts.last().is_some_and(|last| *last != b"..") => drop(parts.pop()),
            b".." if whole => {}
            part => parts.push(part),
        }
    }
    let mut out = if whole { b"/".to_vec() } else { Vec::new() };
    if path.starts_with(b"./") && !parts.first().is_some_and(|part| *part == b"..") {
        out.extend(b"./");
    }
    out.extend(parts.join(&b'/'));
    if path.ends_with(b"/") && !out.ends_with(b"/") && !out.is_empty() {
        out.push(b'/');
    }
    if out.is_empty() && !path.is_empty() {
        out.push(b'.');
    }
    out
}

/// The text of printf(): Vim's reference manual.
fn formatted(given: &[Value]) -> Result<Vec<u8>> {
    let format = text_at(given, 0)?;
    let mut given = given[1..].iter();
    let mut out = Vec::new();
    let mut rest = &format[..];
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        if b != b'%' {
            out.push(b);
            continue;
        }
        let count = rest.iter().take_while(|b| b"-+ #0".contains(b)).count();
        let (flags, tail) = rest.split_at(count);
        rest = tail;
        let mut left = flags.contains(&b'-');
        let size = |rest: &mut &[u8], given: &mut std::slice::Iter<'_, Value>| {
            if let Some(tail) = rest.strip_prefix(b"*") {
                *rest = tail;
                return given.next().ok_or(FEW_FOR_FORMAT)?.number();
            }
            let count = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            let (number, tail) = rest.split_at(count);
            *rest = tail;
            Ok(parsed(number) as i64)
        };
        let mut width = size(&mut rest, &mut given)?;
        if width < 0 {
            (left, width) = (true, width.saturating_neg());
        }
        let most = match rest.strip_prefix(b".") {
            Some(tail) => {
                rest = tail;
                usize::try_from(size(&mut rest, &mut given)?).ok()
            }
            None => None,
        };
        if width > MOST || most.is_some_and(|most| most as i64 > MOST) {
            return Err(LONG_RANGE);
        }
        while let Some(tail) = rest.strip_prefix(b"l").or(rest.strip_prefix(b"h")) {
            rest = tail;
        }
        let Some((&kind, tail)) = rest.split_first() else {
            out.extend_from_slice(b"%");
            break;
        };
        rest = tail;
        if kind == b'%' {
            out.push(b'%');
            continue;
        }
        if !b"sScdiuxXobBpfFeEgG".contains(&kind) {
            // Measured: what is no item stays as it is.
            out.push(kind);
            continue;
        }
        let value = given.next().ok_or(FEW_FOR_FORMAT)?;
        let has = |flag| flags.contains(&flag);
        let plus = |negative: bool| match () {
            () if negative => "-",
            () if has(b'+') => "+",
            () if has(b' ') => " ",
            () => "",
        };
        let mut zeros = has(b'0') && !left;
        let mut cells = false;
        // The sign or the prefix goes in front of the zeros.
        let (before, text) = match kind {
            b's' | b'S' => {
                let mut text = match value {
                    Text(text) => text.clone(),
                    value => value.echoed()?,
                };
                if kind == b's' {
                    text.truncate(most.unwrap_or(usize::MAX).min(text.len()));
                } else if let Some(most) = most {
                    text = slice_of(&text, 0, Some(most as i64), false);
                }
                (zeros, cells) = (false, kind == b'S');
                (String::new(), text)
            }
            b'c' => {
                let c = u32::try_from(value.number()?).ok().and_then(char::from_u32);
                zeros = false;
                (
                    String::new(),
                    c.map_or(Vec::new(), |c| c.to_string().into_bytes()),
                )
            }
            b'f' | b'F' | b'e' | b'E' | b'g' | b'G' => {
                let x = value.float()?;
                let text = float_text(x.abs(), kind, most.unwrap_or(6), has(b'#'));
                zeros &= x.is_finite();
                (
                    plus(x.is_sign_negative() && !x.is_nan()).to_owned(),
                    text.into_bytes(),
                )
            }
            _ => {
                let n = value.number()?;
                let (sign, digits) = match kind {
                    b'd' | b'i' => (plus(n < 0), n.unsigned_abs().to_string()),
                    b'u' => ("", (n as u64).to_string()),
                    b'x' | b'p' => ("0x", format!("{n:x}")),
                    b'X' => ("0X", format!("{n:X}")),
                    b'o' => ("0", format!("{n:o}")),
                    b'b' => ("0b", format!("{n:b}")),
                    _ => ("0B", format!("{n:b}")),
                };
                let shows = matches!(kind, b'd' | b'i' | b'p') || has(b'#') && n != 0;
                zeros &= most.is_none();
                let least = most.unwrap_or(1);
                (
                    if shows { sign } else { "" }.to_owned(),
                    format!("{digits:0>least$}").into(),
                )
            }
        };
        let used = match cells {
            true => PLAIN.width(&text),
            false => text.len(),
        };
        let gap = (width as usize).saturating_sub(before.len() + used);
        let blanks = |on: bool, with: u8| vec![with; if on { gap } else { 0 }];
        out.extend(blanks(!left && !zeros, b' '));
        out.extend(before.bytes());
        out.extend(blanks(zeros, b'0'));
        out.extend(text);
        out.extend(blanks(left, b' '));
    }
    match given.next() {
        Some(_) => Err(MANY_FOR_FORMAT),
        None => Ok(out),
    }
}
const PLAIN: Columns = Columns {
    tabstop: 8,
    list: false,
};
fn float_text(x: f64, kind: u8, most: usize, whole: bool) -> String {
    let powered = |x: f64, most: usize| {
        let text = format!("{x:.most$e}");
        let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
        let power: i32 = power.parse().unwrap_or(0);
        (digits.to_owned(), power)
    };
    if !x.is_finite() {
        let text = if x.is_nan() { "nan" } else { "inf" };
        return if kind.is_ascii_uppercase() {
            text.to_uppercase()
        } else {
            text.to_owned()
        };
    }
    let with_power = |digits: &str, power: i32| {
        let sign = if power < 0 { '-' } else { '+' };
        format!("{digits}e{sign}{:02}", power.abs())
    };
    let text = match kind.to_ascii_lowercase() {
        b'f' => format!("{x:.most$}"),
        b'e' => {
            let (digits, power) = powered(x, most);
            with_power(&digits, power)
        }
        _ => {
            // Vim's reference manual, printf-g: like %f if it is not too small or too large.
            let most = most.max(1);
            let power = powered(x, most - 1).1;
            let short = |text: &str| match text.contains('.') && !whole {
                true => {
                    let text = text.trim_end_matches('0');
                    let last = if text.ends_with('.') { "0" } else { "" };
                    format!("{text}{last}")
                }
                false => text.to_owned(),
            };
            if x == 0.0 || (0.001..1e7).contains(&x) {
                let after = (most as i32 - 1 - power).max(0) as usize;
                short(&format!("{x:.after$}"))
            } else {
                let (digits, power) = powered(x, most - 1);
                with_power(&short(&digits), power)
            }
        }
    };
    if kind.is_ascii_uppercase() {
        text.to_uppercase()
    } else {
        text
    }
}

fn of_numbers(name: &[u8], given: &[Value]) -> Option<Result<Value>> {
    let float = |f: fn(f64) -> f64| Some(given[0].float().map(|x| Float(f(x))));
    let both = |f: fn(f64, f64) -> f64| {
        let made = given[0]
            .float()
            .and_then(|a| Ok(Float(f(a, given[1].float()?))));
        Some(made)
    };
    let bits = |f: fn(i64, i64) -> i64| {
        let made = given[0]
            .number()
            .and_then(|a| Ok(Number(f(a, given[1].number()?))));
        Some(made)
    };
    match name {
        b"abs" => match &given[0] {
            Float(x) => Some(Ok(Float(x.abs()))),
            value => Some(value.number().map(|n| Number(n.wrapping_abs()))),
        },
        b"float2nr" => Some(match &given[0] {
            Float(x) => Ok(Number(*x as i64)),
            value => value.number().map(Number),
        }),
        b"str2float" => Some(given[0].text().map(|text| Float(float_in(&text)))),
        b"ceil" => float(f64::ceil),
        b"floor" => float(f64::floor),
        b"round" => float(f64::round),
        b"trunc" => float(f64::trunc),
        b"sqrt" => float(f64::sqrt),
        b"exp" => float(f64::exp),
        b"log" => float(f64::ln),
        b"log10" => float(f64::log10),
        b"sin" => float(f64::sin),
        b"cos" => float(f64::cos),
        b"tan" => float(f64::tan),
        b"asin" => float(f64::asin),
        b"acos" => float(f64::acos),
        b"atan" => float(f64::atan),
        b"sinh" => float(f64::sinh),
        b"cosh" => float(f64::cosh),
        b"tanh" => float(f64::tanh),
        b"atan2" => both(f64::atan2),
        b"pow" => both(f64::powf),
        b"fmod" => both(|a, b| a % b),
        b"isnan" => Some(Ok(matches!(given[0], Float(x) if x.is_nan()).into())),
        b"isinf" => Some(Ok(match given[0] {
            Float(x) if x.is_infinite() => Number(if x > 0.0 { 1 } else { -1 }),
            _ => Number(0),
        })),
        b"and" => bits(|a, b| a & b),
        b"or" => bits(|a, b| a | b),
        b"xor" => bits(|a, b| a ^ b),
        b"invert" => Some(given[0].number().map(|n| Number(!n))),
        _ => None,
    }
}
/// The floating-point number that a text starts with, with or without a point.
fn float_in(text: &[u8]) -> f64 {
    let text = text.trim_ascii_start();
    let (sign, digits) = match text {
        [b'-', digits @ ..] => (-1.0, digits),
        [b'+', digits @ ..] => (1.0, digits),
        digits => (1.0, digits),
    };
    for (name, value) in [(&b"inf"[..], f64::INFINITY), (b"nan", f64::NAN)] {
        if digits.len() >= 3 && digits[..3].eq_ignore_ascii_case(name) {
            return sign * value;
        }
    }
    let part = |b: &&u8| b.is_ascii_digit() || b".eE+-".contains(b);
    let end = digits.iter().take_while(part).count();
    let is_number = |end: &usize| {
        let text = std::str::from_utf8(&digits[..*end]).unwrap_or_default();
        text.parse::<f64>().is_ok()
    };
    let end = (1..=end).rev().find(is_number).unwrap_or(0);
    sign * parsed(&digits[..end])
}

fn of_lists(name: &[u8], given: &[Value]) -> Option<Result<Value>> {
    let run = || -> Result<Option<Value>> {
        Ok(Some(match name {
            b"copy" => given[0].copy(false)?,
            b"deepcopy" => given[0].copy(true)?,
            b"type" => Number(given[0].kind()),
            b"empty" => (!given[0].is_something()).into(),
            b"get" => {
                let usual = || given.get(2).cloned().unwrap_or(Number(0));
                match &given[0] {
                    Value::List(list) => {
                        let items = list.items.borrow();
                        let at = super::expression::place_of(given[1].number()?, items.len());
                        at.map_or_else(usual, |at| items[at].clone())
                    }
                    Value::Dict(dict) => {
                        let found = dict.items.borrow().get(&given[1].text()?).cloned();
                        found.unwrap_or_else(usual)
                    }
                    Value::Function(callee) => match &given[1].text()?[..] {
                        b"name" => Text(callee.name.clone()),
                        b"func" => Value::Function(callee.clone()),
                        b"args" => callee.given.clone().into(),
                        b"dict" => match &callee.own {
                            Some(own) => Value::Dict(own.clone()),
                            None => BTreeMap::new().into(),
                        },
                        _ => usual(),
                    },
                    _ => return Err("E896: Argument of get() must be a List, Dictionary or Blob"),
                }
            }
            b"has_key" => match &given[0] {
                Value::Dict(dict) => dict.items.borrow().contains_key(&given[1].text()?).into(),
                _ => return Err(DICT),
            },
            b"keys" | b"values" | b"items" => match &given[0] {
                Value::Dict(dict) => {
                    let items = dict.items.borrow();
                    let part = |(key, value): (&Vec<u8>, &Value)| match name {
                        b"keys" => Text(key.clone()),
                        b"values" => value.clone(),
                        _ => vec![Text(key.clone()), value.clone()].into(),
                    };
                    items.iter().map(part).collect::<Vec<_>>().into()
                }
                Value::List(list) if name == b"items" => {
                    let items = list.items.borrow();
                    let pairs = items.iter().enumerate();
                    let pairs = pairs.map(|(at, item)| vec![at.into(), item.clone()].into());
                    pairs.collect::<Vec<_>>().into()
                }
                _ => return Err(DICT),
            },
            b"max" | b"min" => {
                let items: Vec<_> = match &given[0] {
                    Value::List(list) => list.items.borrow().clone(),
                    Value::Dict(dict) => dict.items.borrow().values().cloned().collect(),
                    _ => return Err(EITHER),
                };
                let numbers: Result<Vec<_>> = items.iter().map(Value::number).collect();
                let numbers = numbers?.into_iter();
                let found = if name == b"max" {
                    numbers.max()
                } else {
                    numbers.min()
                };
                Number(found.unwrap_or(0))
            }
            b"range" => {
                let first = given[0].number()?;
                let (start, end, step) = match given.len() {
                    1 => (0, first.saturating_sub(1), 1),
                    _ => (first, given[1].number()?, number_at(given, 2, 1)?),
                };
                if step == 0 {
                    return Err(NO_STRIDE);
                }
                let count = (i128::from(end) - i128::from(start)) / i128::from(step) + 1;
                let past = if step > 0 { end < start } else { end > start };
                if past && (i128::from(end) - i128::from(start)).abs() > 1 {
                    return Err(START_PAST);
                }
                if count > i128::from(MOST) {
                    return Err(LONG_RANGE);
                }
                let mut next = Some(start).filter(|_| !past);
                let mut all = Vec::with_capacity(if past { 0 } else { count as usize });
                while let Some(n) = next.filter(|&n| if step > 0 { n <= end } else { n >= end }) {
                    all.push(Number(n));
                    next = n.checked_add(step);
                }
                all.into()
            }
            b"index" => {
                let items = list_of(&given[0])?;
                let start = counted(number_at(given, 2, 0)?, items.len());
                // Measured: nothing is found from before the first one.
                let start = usize::try_from(start).unwrap_or(usize::MAX);
                let any_case = number_at(given, 3, 0)? != 0;
                let mut found = -1;
                for (at, item) in items.iter().enumerate().skip(start) {
                    if same(item, &given[1], any_case)? {
                        found = at as i64;
                        break;
                    }
                }
                Number(found)
            }
            b"count" => {
                let any_case = number_at(given, 2, 0)? != 0;
                let items: Vec<_> = match &given[0] {
                    Text(text) => {
                        let (text, part) = (text.clone(), given[1].text()?);
                        let (text, part) = match any_case {
                            true => (folded(&text), folded(&part)),
                            false => (text, part),
                        };
                        let (mut at, mut count) = (0, 0);
                        while let Some(next) =
                            place_in(&text, &part, at).filter(|_| !part.is_empty())
                        {
                            (at, count) = ((next + part.len()) as i64, count + 1);
                        }
                        return Ok(Some(Number(count)));
                    }
                    Value::List(list) => {
                        let items = list.items.borrow();
                        let start = match given.get(3) {
                            None => 0,
                            Some(start) => place_of(start.number()?, items.len()).ok_or(OUTSIDE)?,
                        };
                        items[start..].to_vec()
                    }
                    Value::Dict(dict) => dict.items.borrow().values().cloned().collect(),
                    _ => return Err(EITHER),
                };
                let mut count = 0;
                for item in &items {
                    count += i64::from(same(item, &given[1], any_case)?);
                }
                Number(count)
            }
            b"flattennew" | b"flatten" => {
                let depth = number_at(given, 1, i64::MAX)?;
                let mut out = Vec::new();
                flatten(&list_of(&given[0])?, depth, &mut 0, &mut out)?;
                match (name, &given[0]) {
                    (b"flatten", Value::List(list)) => {
                        list.open()?;
                        let old = std::mem::replace(&mut *list.items.borrow_mut(), out);
                        drop(old);
                        given[0].clone()
                    }
                    _ => out.into(),
                }
            }
            b"add" => match &given[0] {
                Value::List(list) => {
                    list.open()?;
                    list.items.borrow_mut().push(given[1].clone());
                    given[0].clone()
                }
                _ => return Err("E897: List or Blob required"),
            },
            b"insert" => match &given[0] {
                Value::List(list) => {
                    list.open()?;
                    let place = gap(number_at(given, 2, 0)?, list.items.borrow().len())?;
                    list.items.borrow_mut().insert(place, given[1].clone());
                    list.moved(place, 0, 1);
                    given[0].clone()
                }
                _ => return Err("E899: Argument of insert() must be a List or Blob"),
            },
            b"extend" | b"extendnew" => {
                let whole = match name {
                    b"extend" => given[0].clone(),
                    _ => given[0].copy(false)?,
                };
                match (&whole, &given[1]) {
                    (Value::List(list), Value::List(more)) => {
                        list.open()?;
                        let more = more.items.borrow().clone();
                        let length = list.items.borrow().len();
                        if length.saturating_add(more.len()) > MOST as usize {
                            return Err(LONG_RANGE);
                        }
                        let place = gap(number_at(given, 2, length as i64)?, length)?;
                        list.moved(place, 0, more.len());
                        list.items.borrow_mut().splice(place..place, more);
                    }
                    (Value::Dict(dict), Value::Dict(more)) => {
                        dict.open()?;
                        let how = if given.len() > 2 {
                            given[2].text()?
                        } else {
                            b"force".to_vec()
                        };
                        // It can be the same dictionary.
                        let more = more.items.borrow().clone();
                        for (key, value) in more {
                            let there = dict.items.borrow().contains_key(&key);
                            match &how[..] {
                                b"keep" if there => continue,
                                b"error" if there => return Err("E737: Key already exists"),
                                b"keep" | b"error" | b"force" => {}
                                _ => return Err("E475: Invalid argument for extend()"),
                            }
                            let old = dict.items.borrow_mut().insert(key, value);
                            drop(old);
                        }
                    }
                    _ => return Err(EITHER),
                }
                whole
            }
            b"remove" => match &given[0] {
                Value::List(list) => {
                    list.open()?;
                    let length = list.items.borrow().len();
                    let place = |value: &Value| -> Result<usize> {
                        let at = super::expression::place_of(value.number()?, length);
                        at.ok_or(super::expression::OUTSIDE)
                    };
                    let from = place(&given[1])?;
                    match given.get(2) {
                        None => {
                            list.moved(from, 1, 0);
                            list.items.borrow_mut().remove(from)
                        }
                        Some(to) => {
                            let to = place(to)?;
                            if to < from {
                                return Err("E16: Invalid range");
                            }
                            list.moved(from, to + 1 - from, 0);
                            let gone: Vec<_> = list.items.borrow_mut().drain(from..=to).collect();
                            gone.into()
                        }
                    }
                }
                Value::Dict(dict) => {
                    dict.open()?;
                    let key = given[1].text()?;
                    let gone = dict.items.borrow_mut().remove(&key);
                    gone.ok_or(super::expression::NO_KEY)?
                }
                _ => return Err(EITHER),
            },
            b"reverse" => match &given[0] {
                Value::List(list) => {
                    list.open()?;
                    list.items.borrow_mut().reverse();
                    given[0].clone()
                }
                value => {
                    let text = value.text()?;
                    let mut parts: Vec<_> = text
                        .unit_indices()
                        .map(|(at, unit)| &text[at..at + unit.width()])
                        .collect();
                    parts.reverse();
                    Text(parts.concat())
                }
            },
            _ => return Ok(None),
        }))
    };
    run().transpose()
}
/// Whether an item is the one that index() or count() look for.
fn same(item: &Value, wanted: &Value, any_case: bool) -> Result<bool> {
    if item.kind() != wanted.kind() {
        return Ok(false);
    }
    item.compare(b"==", wanted, any_case)
}
/// The place between the items of a list that a number of a script means.
fn gap(n: i64, length: usize) -> Result<usize> {
    let place = usize::try_from(counted(n, length)).ok();
    let place = place.filter(|&place| place <= length);
    place.ok_or(super::expression::OUTSIDE)
}
/// `steps` counts the items that this went over: a list that holds itself, or one that is in
/// many others, has no end.
fn flatten(items: &[Value], depth: i64, steps: &mut i64, out: &mut Vec<Value>) -> Result<()> {
    still_wanted()?;
    for item in items {
        *steps += 1;
        if *steps > MOST {
            return Err(LONG_RANGE);
        }
        match item {
            Value::List(list) if depth > 0 => {
                let items = list.items.borrow().clone();
                flatten(&items, depth.min(MOST_NESTED as i64) - 1, steps, out)?;
            }
            item => out.push(item.clone()),
        }
    }
    Ok(())
}

/// How sort() and uniq() compare two items without a function.
pub(crate) enum Order {
    Text {
        any_case: bool,
    },
    /// The numbers of items that are numbers, and the others before them.
    Number,
    Digits,
    Float,
}
impl Order {
    pub fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"" | b"0" => Order::Text { any_case: false },
            b"1" | b"i" => Order::Text { any_case: true },
            b"l" => Order::Text { any_case: false },
            b"n" => Order::Number,
            b"N" => Order::Digits,
            b"f" => Order::Float,
            _ => return None,
        })
    }
    pub fn of(&self, a: &Value, b: &Value) -> Result<Ordering> {
        Ok(match self {
            Order::Text { any_case } => {
                // Vim's reference manual, sort(): numbers come after texts, and lists after them.
                let rank = |value: &Value| match value {
                    Text(_) => 0,
                    Number(_) | Float(_) => 1,
                    _ => 2,
                };
                let shown = |value: &Value| match value {
                    Text(text) => Ok(text.clone()),
                    value => value.written(),
                };
                let (one, two) = (shown(a)?, shown(b)?);
                let (one, two) = match any_case {
                    true => (folded(&one), folded(&two)),
                    false => (one, two),
                };
                rank(a).cmp(&rank(b)).then_with(|| one.cmp(&two))
            }
            Order::Number => {
                let number = |value: &Value| match value {
                    Number(n) => *n as f64,
                    Float(x) => *x,
                    _ => 0.0,
                };
                number(a).total_cmp(&number(b))
            }
            Order::Digits => {
                let number = |value: &Value| value.text().map(|text| number_of(&text));
                number(a)?.cmp(&number(b)?)
            }
            Order::Float => a.float()?.total_cmp(&b.float()?),
        })
    }
}

/// The JSON of a value. `above` has the lists and dictionaries that it is in. Measured: one
/// that is in itself is empty there.
fn encode(value: &Value, above: &mut Vec<*const ()>, out: &mut Vec<u8>) -> Result<()> {
    fits(out.len())?;
    let place = value.place();
    let again = place.is_some_and(|place| above.contains(&place));
    if place.is_some() {
        still_wanted()?;
        if above.len() >= MOST_NESTED {
            return Err("E724: Variable nested too deep for displaying");
        }
    }
    above.extend(place);
    match value {
        Value::List(_) if again => out.extend(b"[]"),
        Value::Dict(_) if again => out.extend(b"{}"),
        Text(text) => {
            out.push(b'"');
            for c in String::from_utf8_lossy(text).chars() {
                match c {
                    '"' | '\\' => out.extend([b'\\', c as u8]),
                    '\n' => out.extend(b"\\n"),
                    '\t' => out.extend(b"\\t"),
                    '\r' => out.extend(b"\\r"),
                    '\x08' => out.extend(b"\\b"),
                    '\x0c' => out.extend(b"\\f"),
                    c if c < ' ' => out.extend(format!("\\u{:04x}", c as u32).bytes()),
                    c => out.extend(c.to_string().bytes()),
                }
            }
            out.push(b'"');
        }
        Value::List(list) => {
            out.push(b'[');
            for (i, item) in list.items.borrow().iter().enumerate() {
                out.extend(if i > 0 { &b","[..] } else { b"" });
                encode(item, above, out)?;
            }
            out.push(b']');
        }
        Value::Dict(dict) => {
            out.push(b'{');
            for (i, (key, item)) in dict.items.borrow().iter().enumerate() {
                out.extend(if i > 0 { &b","[..] } else { b"" });
                encode(&Text(key.clone()), above, out)?;
                out.push(b':');
                encode(item, above, out)?;
            }
            out.push(b'}');
        }
        Value::Special(special) => out.extend(match special {
            Special::True => &b"true"[..],
            Special::False => b"false",
            _ => b"null",
        }),
        Value::Function(_) => return Err("E1161: Cannot json encode a func"),
        value => out.extend(value.text()?),
    }
    if place.is_some() {
        above.pop();
    }
    Ok(())
}
fn decode(s: &mut &[u8], depth: usize) -> Result<Value> {
    if depth > 100 {
        return Err(NOT_JSON);
    }
    *s = s.trim_ascii_start();
    let take = |s: &mut &[u8], sign: &[u8]| {
        *s = s.trim_ascii_start();
        let rest = s.strip_prefix(sign);
        *s = rest.unwrap_or(s);
        rest.is_some()
    };
    for (word, value) in [
        (&b"true"[..], Special::True),
        (b"false", Special::False),
        (b"null", Special::Null),
    ] {
        if take(s, word) {
            return Ok(Value::Special(value));
        }
    }
    match s {
        [b'[', ..] => {
            take(s, b"[");
            let mut items = Vec::new();
            while !take(s, b"]") {
                if !items.is_empty() && !take(s, b",") {
                    return Err(NOT_JSON);
                }
                items.push(decode(s, depth + 1)?);
            }
            Ok(items.into())
        }
        [b'{', ..] => {
            take(s, b"{");
            let mut items = BTreeMap::new();
            while !take(s, b"}") {
                if !items.is_empty() && !take(s, b",") {
                    return Err(NOT_JSON);
                }
                let key = decode(s, depth + 1)?.text()?;
                if !take(s, b":") {
                    return Err(NOT_JSON);
                }
                items.insert(key, decode(s, depth + 1)?);
            }
            Ok(Value::Dict(Shared::new(items)))
        }
        [b'"', ..] => decode_text(s).map(Text),
        [b'-' | b'0'..=b'9', ..] => {
            let part = |b: &&u8| b.is_ascii_digit() || b"+-.eE".contains(b);
            let count = s.iter().take_while(part).count();
            let (number, rest) = s.split_at(count);
            *s = rest;
            Ok(match number.iter().any(|b| b".eE".contains(b)) {
                true => Float(parsed(number)),
                false => {
                    let digits = number.strip_prefix(b"-").unwrap_or(number);
                    let sign = if digits.len() < number.len() { -1 } else { 1 };
                    Number(sign * constant(&mut &digits[..]).unwrap_or(0))
                }
            })
        }
        _ => Err(NOT_JSON),
    }
}
fn decode_text(s: &mut &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = &s[1..];
    loop {
        let (&b, tail) = rest.split_first().ok_or(NOT_JSON)?;
        rest = tail;
        if b == b'"' {
            *s = rest;
            return Ok(out);
        }
        if b != b'\\' {
            out.push(b);
            continue;
        }
        let (&b, tail) = rest.split_first().ok_or(NOT_JSON)?;
        rest = tail;
        match b {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'u' => {
                let mut unit = || -> Option<u16> {
                    let text = std::str::from_utf8(rest.get(..4)?).ok()?;
                    let unit = u16::from_str_radix(text, 16).ok()?;
                    rest = &rest[4..];
                    Some(unit)
                };
                let first = unit().ok_or(NOT_JSON)?;
                let mut units = vec![first];
                if (0xd800..0xdc00).contains(&first) && rest.starts_with(b"\\u") {
                    rest = &rest[2..];
                    let text = rest
                        .get(..4)
                        .and_then(|text| std::str::from_utf8(text).ok());
                    units.extend(text.and_then(|text| u16::from_str_radix(text, 16).ok()));
                    rest = rest.get(4..).ok_or(NOT_JSON)?;
                }
                out.extend(String::from_utf16_lossy(&units).bytes());
            }
            b => out.push(b),
        }
    }
}
/// The error of a number that has to be a whole one.
pub(crate) fn whole(value: &Value) -> Result<i64> {
    match value {
        Float(_) => Err(FLOAT_NUMBER),
        value => value.number(),
    }
}
