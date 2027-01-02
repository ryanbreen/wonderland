//! The functions of the script language that only look at what they are given: Vim's reference
//! manual, builtin.txt.
use super::{
    columns::Columns,
    expression::{after_blanks, place_of, NO_KEY, OUTSIDE},
    value::{
        blob, counted, digits, fits, folded, parsed, room, still_wanted, Change, Value,
        MOST_NESTED, TOO_LARGE as LONG_RANGE,
    },
    Result,
};
use bu_bytes::{ByteSlice, Unit};
use std::{cell::RefCell, cmp::Ordering};
use Value::{Float, Number, Text};

pub(crate) const LIST: &str = "E714: List required";
pub(crate) const DICT: &str = "E715: Dictionary required";
const EITHER: &str = "E712: Argument of %s must be a List or Dictionary";
const ANY_ITEMS: &str = "E896: Argument of %s must be a List, Dictionary or Blob";
const NO_BYTE_THERE: &str = "E979: Blob index out of range:";
const BAD_ARGUMENT: &str = "E475: Invalid argument:";
const NO_LENGTH: &str = "E701: Invalid type for len()";
const FEW_FOR_FORMAT: &str = "E766: Insufficient arguments for printf()";
const MANY_FOR_FORMAT: &str = "E767: Too many arguments for printf()";
const MIXED_FORMAT: &str = "E1500: Cannot mix positional and non-positional arguments:";
const NOT_A_FORMAT: &str = "E1505: Invalid format specifier:";
const TOO_WIDE: &str = "E1510: Value too large:";
pub(crate) const MISTYPED: &str = "E1012: Type mismatch; %s";
const NO_STRIDE: &str = "E726: Stride is zero";
const START_PAST: &str = "E727: Start past end";
/// The most items that a function makes by itself.
const MOST: i64 = 50_000_000;
/// The largest size that printf() gives one item. Measured.
const WIDEST: i64 = 6400;

thread_local! {
    /// What the last error of a function that only sees its arguments is about.
    static ABOUT: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}
/// Fail with something that the message names.
pub(crate) fn about(what: impl AsRef<[u8]>, error: &'static str) -> &'static str {
    ABOUT.replace(Some(what.as_ref().to_vec()));
    error
}
pub(crate) fn what_about() -> Option<Vec<u8>> {
    ABOUT.take()
}
/// Fail if new items have another type than Vim9 script declared for those of a list or a
/// dictionary. Measured: these functions ask that in the older language too.
pub(crate) fn accepts<'v, T: Default + super::value::Items>(
    holder: &super::value::Shared<T>,
    new: impl IntoIterator<Item = &'v Value>,
) -> Result<()> {
    let Some((want, have)) = holder.refuses(new) else {
        return Ok(());
    };
    let text = format!("expected {} but got {}", want.name(), have.name());
    Err(about(text, MISTYPED))
}
/// Fail for an argument of the wrong kind, where the message names the function.
fn blamed(name: &[u8], error: &'static str) -> &'static str {
    about([name, b"()"].concat(), error)
}
/// What a message shows of a value.
fn said(value: &Value) -> Vec<u8> {
    value.text().unwrap_or_default()
}
fn byte(value: &Value) -> Result<u8> {
    let n = value.number()?;
    u8::try_from(n).map_err(|_| about(n.to_string(), BAD_ARGUMENT))
}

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
/// The name of a file as a command takes it, with a backslash in front of what would mean
/// something there: Vim's reference manual, fnameescape().
pub fn name_escaped(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if matches!(name[..], [b'>' | b'+', ..] | [b'-']) {
        out.push(b'\\');
    }
    for &b in name {
        if b" \t\n*?[{`$\\%#'\"|!<".contains(&b) {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

pub(crate) fn call(name: &[u8], given: &[Value]) -> Option<Result<Value>> {
    in_text(name, given)
        .or_else(|| of_numbers(name, given))
        .or_else(|| of_lists(name, given))
        .or_else(|| super::library::call(name, given))
}

/// The bytes where the characters of a text start, and its end. With `whole` those that go on
/// top of another count with it.
pub(crate) fn starts(text: &[u8], whole: bool) -> Vec<usize> {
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
/// Where each character starts and how many units of UTF-16 it has. Without `each` one that goes
/// on top of another belongs to it, and does not count.
pub(crate) fn in_utf16(text: &[u8], each: bool) -> Vec<(usize, usize)> {
    let mut starts = starts(text, !each);
    starts.pop();
    let units = |at: usize| match text[at..].units().next() {
        Some(Unit::Scalar(c)) => c.len_utf16(),
        _ => 1,
    };
    starts.into_iter().map(|at| (at, units(at))).collect()
}
/// The character that has a unit of UTF-16, or how many there are for the end.
fn from_utf16(each: &[(usize, usize)], at: i64) -> Option<usize> {
    let mut left = usize::try_from(at).ok()?;
    for (i, (_, units)) in each.iter().enumerate() {
        if left < *units {
            return Some(i);
        }
        left -= units;
    }
    (left == 0).then_some(each.len())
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
pub(crate) fn place_in(text: &[u8], part: &[u8], from: i64) -> Option<usize> {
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
                Value::Blob(blob) => blob.items.borrow().len().into(),
                Text(text) => text.len().into(),
                Number(_) => text(0)?.len().into(),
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
                    let count = number(2, 0)?.saturating_add(start.min(0));
                    return Ok(Some(Text(slice_of(rest, 0, Some(count), true))));
                }
                let last = text.len() as i64;
                // Measured: without a length the start does not make the part shorter.
                let end = match given.get(2) {
                    Some(count) => count.number()?.saturating_add(start).clamp(0, last),
                    None => last,
                };
                let start = start.clamp(0, last);
                Text(
                    text.get(start as usize..end as usize)
                        .unwrap_or_default()
                        .to_vec(),
                )
            }
            b"slice" => {
                // Measured: from before the first item of a list there is nothing.
                let whole = |last: usize, strict: bool| -> Result<(usize, usize)> {
                    let start = counted(number(1, 0)?, last);
                    let end = match given.get(2) {
                        None => last as i64,
                        Some(end) => counted(end.number()?, last),
                    };
                    let limit = |n: i64| n.clamp(0, last as i64) as usize;
                    let end = if strict && start < 0 { 0 } else { limit(end) };
                    Ok((limit(start).min(end), end))
                };
                match &given[0] {
                    Value::List(list) => {
                        let items = list.items.borrow();
                        let (start, end) = whole(items.len(), true)?;
                        items[start..end].to_vec().into()
                    }
                    Value::Blob(bytes) => {
                        let bytes = bytes.items.borrow();
                        let (start, end) = whole(bytes.len(), false)?;
                        blob(bytes[start..end].to_vec())
                    }
                    Value::Dict(_) => given[0].clone(),
                    Value::Special(_) | Value::Function(_) | Float(_) => Number(0),
                    value => {
                        let text = value.text()?;
                        let (start, end) = whole(starts(&text, true).len() - 1, false)?;
                        Text(slice_of(
                            &text,
                            start as i64,
                            Some((end - start) as i64),
                            true,
                        ))
                    }
                }
            }
            b"stridx" => {
                let at = place_in(&text(0)?, &text(1)?, number(2, 0)?);
                Number(at.map_or(-1, |at| at as i64))
            }
            b"strridx" => {
                let (text, part) = (text(0)?, text(1)?);
                let last = usize::try_from(number(2, text.len() as i64)?).ok();
                if part.is_empty() {
                    return Ok(Some(Number(last.map_or(-1, |last| last as i64))));
                }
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
                    if i > 0 {
                        extend(&mut out, &between)?;
                    }
                    match item {
                        Text(item) => extend(&mut out, item)?,
                        item => extend(&mut out, &item.echoed()?)?,
                    }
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
                        let mut all = Vec::with_capacity(count as usize * items.len());
                        for _ in 0..count {
                            still_wanted()?;
                            all.extend_from_slice(&items);
                        }
                        all.into()
                    }
                    Value::Blob(bytes) => {
                        let bytes = bytes.items.borrow();
                        if count.saturating_mul(bytes.len() as i64) > MOST * 20 {
                            return Err(LONG_RANGE);
                        }
                        blob(repeated(&bytes, count)?)
                    }
                    value => {
                        let text = value.text()?;
                        if count.saturating_mul(text.len() as i64) > MOST * 20 {
                            return Err(LONG_RANGE);
                        }
                        Text(repeated(&text, count)?)
                    }
                }
            }
            b"tr" => {
                let (from, to) = (text(1)?, text(2)?);
                let whole = from.clone();
                let (from, to): (Vec<_>, Vec<_>) = (from.units().collect(), to.units().collect());
                let mut out = bu_bytes::ByteString::default();
                for unit in text(0)?.units() {
                    // Measured: that one of them is longer is wrong only where it is seen.
                    let made = match from.iter().position(|one| *one == unit) {
                        Some(at) => to.get(at).copied(),
                        None => Some(unit).filter(|_| from.len() == to.len()),
                    };
                    out.push_unit(made.ok_or_else(|| about(whole.clone(), BAD_ARGUMENT))?);
                }
                Text(out.0)
            }
            b"trim" => {
                let (text, mask, side) = (text(0)?, text(1)?, number(2, 0)?);
                if !(0..=2).contains(&side) {
                    return Err(about(side.to_string(), BAD_ARGUMENT));
                }
                let mask: Vec<_> = mask.units().collect();
                let goes = |unit: Unit| match mask.is_empty() {
                    true => {
                        matches!(unit, Unit::Scalar(c) if c <= ' ' || c == '\u{a0}')
                            || matches!(unit, Unit::Invalid(0xa0))
                    }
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
                // Measured: only characters of one byte.
                let mut out = Vec::with_capacity(text.len());
                for (at, unit) in text.unit_indices() {
                    let one = &text[at..at + unit.width()];
                    if one.len() == 1 && chars.contains(&one[0]) {
                        out.push(b'\\');
                    }
                    out.extend_from_slice(one);
                }
                Text(out)
            }
            b"shellescape" => {
                let text = super::names::quoted_for_shell(&text(0)?);
                if !given.get(1).is_some_and(Value::is_something) {
                    return Ok(Some(Text(text)));
                }
                // For :! and the like, where these stand for something.
                let special = |b: &u8| match b"!%#\n".contains(b) {
                    true => vec![b'\\', *b],
                    false => vec![*b],
                };
                Text(text.iter().flat_map(special).collect())
            }
            b"fnameescape" => Text(name_escaped(&text(0)?)),
            b"char2nr" => {
                let text = text(0)?;
                Number(match far_code(&text) {
                    Some(n) => n,
                    None => text.units().next().map_or(0, code),
                })
            }
            b"nr2char" => Text(character(number(0, 0)?)),
            b"str2nr" => {
                let radix = match number(1, 10)? {
                    radix @ (2 | 8 | 10 | 16) => radix as u32,
                    _ => return Err("E474: Invalid argument"),
                };
                let text = match number(2, 0)? {
                    0 => text(0)?,
                    _ => without_quotes(&text(0)?),
                };
                let (mut minus, rest) = signed(&text, after_blanks);
                // Measured: a second one counts too.
                let rest = match rest {
                    [b'-', after @ ..] => {
                        minus = !minus;
                        after
                    }
                    rest => rest,
                };
                let prefix = match (radix, rest) {
                    (16, [b'0', b'x' | b'X', ..])
                    | (2, [b'0', b'b' | b'B', ..])
                    | (8, [b'0', b'o' | b'O', ..]) => 2,
                    _ => 0,
                };
                let n = digits(&mut &rest[..], radix, prefix).unwrap_or(0);
                Number(if minus { -n } else { n })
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
                    out.extend(character(item.number()?));
                }
                Text(out)
            }
            b"string" => Text(given[0].written()?),
            b"tolower" => Text(in_case(&text(0)?, false)),
            b"toupper" => Text(in_case(&text(0)?, true)),
            b"byteidx" | b"byteidxcomp" => {
                let (text, at) = (text(0)?, number(1, 0)?);
                let mut starts = starts(&text, name == b"byteidx");
                let place = match number(2, 0)? {
                    0 => usize::try_from(at).ok(),
                    _ => {
                        let units = in_utf16(&text, name == b"byteidxcomp");
                        starts = units.iter().map(|&(start, _)| start).collect();
                        starts.push(text.len());
                        from_utf16(&units, at)
                    }
                };
                let at = place.and_then(|n| starts.get(n));
                Number(at.map_or(-1, |&at| at as i64))
            }
            b"charidx" => {
                let (text, at) = (text(0)?, number(1, 0)?);
                let each = number(2, 0)? != 0;
                if number(3, 0)? != 0 {
                    let place = from_utf16(&in_utf16(&text, each), at);
                    return Ok(Some(Number(place.map_or(-1, |at| at as i64))));
                }
                let starts = starts(&text, !each);
                let inside = (0..=text.len() as i64).contains(&at);
                let before = starts.partition_point(|&start| start as i64 <= at);
                Number(if inside { before as i64 - 1 } else { -1 })
            }
            b"pathshorten" => Text(shortened(&text(0)?, number(1, 1)?.max(1) as usize)),
            b"simplify" => Text(simplified(&text(0)?)),
            _ => return Ok(None),
        }))
    };
    run().transpose()
}

/// Put more after a text that something writes piece by piece.
fn extend(out: &mut Vec<u8>, more: &[u8]) -> Result<()> {
    for part in more.chunks(1 << 20) {
        room(out, part.len())?;
        out.extend_from_slice(part);
    }
    Ok(())
}
fn repeated(text: &[u8], count: i64) -> Result<Vec<u8>> {
    let whole = count as usize * text.len();
    let mut out = Vec::with_capacity(whole);
    // The part that is there already is copied, and so twice as much each time.
    while out.len() < whole {
        let from = if out.is_empty() { text } else { &out };
        let part = from[..from.len().min(whole - out.len()).min(1 << 20)].to_vec();
        room(&out, part.len())?;
        out.extend(part);
    }
    Ok(out)
}

fn code(unit: Unit) -> i64 {
    match unit {
        Unit::Scalar(c) => u32::from(c).into(),
        Unit::Invalid(b) => b.into(),
    }
}
/// The number of a character that Unicode does not have, in as many bytes as nr2char() gives it.
fn far_code(text: &[u8]) -> Option<i64> {
    let first = *text.first()?;
    let count = first.leading_ones() as usize;
    let rest = text.get(1..count).filter(|_| (3..=6).contains(&count))?;
    let add = |n: i64, b: &u8| (b & 0xc0 == 0x80).then_some(n << 6 | i64::from(b & 0x3f));
    let n = rest
        .iter()
        .try_fold(i64::from(first) & (0x7f >> count), add)?;
    let known = u32::try_from(n).ok().and_then(char::from_u32);
    known.is_none().then_some(n)
}
/// The bytes of a character by its number. Measured: a text has no byte 0, and a number that no
/// character has still has bytes.
fn character(n: i64) -> Vec<u8> {
    let mut out = Vec::new();
    match n as u32 {
        0 => {}
        // Measured: there are characters up to here, and of others the last byte is left.
        n @ ..=0x7fff_ffff => super::expression::encoded(n, &mut out),
        n => out.extend(Some(n as u8).filter(|b| *b != 0)),
    }
    out
}
/// Whether a number has a minus in front, and what comes after its sign.
fn signed<'a>(text: &'a [u8], past: fn(&'a [u8]) -> &'a [u8]) -> (bool, &'a [u8]) {
    match past(text) {
        [b'-', rest @ ..] => (true, past(rest)),
        [b'+', rest @ ..] => (false, past(rest)),
        rest => (false, rest),
    }
}
/// A number without the quotation marks between its digits.
fn without_quotes(text: &[u8]) -> Vec<u8> {
    let digit = |b: Option<&u8>| b.is_some_and(u8::is_ascii_hexdigit);
    let stays = |(at, b): &(usize, &u8)| {
        let inside = *at > 0 && digit(text.get(at - 1)) && digit(text.get(at + 1));
        **b != b'\'' || !inside
    };
    text.iter()
        .enumerate()
        .filter(stays)
        .map(|(_, b)| *b)
        .collect()
}
/// A text in upper or lower case. Measured: every character becomes one character.
fn in_case(text: &[u8], upper: bool) -> Vec<u8> {
    let mut out = bu_bytes::ByteString::default();
    for unit in text.units() {
        out.push_unit(match unit {
            Unit::Scalar(c) if upper => {
                let mut made = c.to_uppercase();
                Unit::Scalar(if made.len() == 1 {
                    made.next().unwrap_or(c)
                } else {
                    c
                })
            }
            Unit::Scalar(c) => Unit::Scalar(c.to_lowercase().next().unwrap_or(c)),
            unit => unit,
        });
    }
    out.0
}
/// split() where the pattern is not one: blanks and control characters between words.
fn split_text(given: &[Value]) -> Result<Value> {
    let text = text_at(given, 0)?;
    let words = text.split(|b| *b <= b' ');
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
pub(crate) fn simplified(path: &[u8]) -> Vec<u8> {
    let slashes = path.iter().take_while(|b| **b == b'/').count();
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in path.split(|&b| b == b'/') {
        match part {
            b"" | b"." => {}
            b".." if parts.last().is_some_and(|last| *last != b"..") => drop(parts.pop()),
            b".." if slashes > 0 => {}
            part => parts.push(part),
        }
    }
    // Vim's reference manual, simplify(): exactly two slashes at the start stay.
    let mut out = if slashes == 2 {
        b"//".to_vec()
    } else {
        b"/"[..slashes.min(1)].to_vec()
    };
    if path.starts_with(b"./") && !parts.first().is_some_and(|part| *part == b"..") {
        out.extend(b"./");
    }
    out.extend(parts.join(&b'/'));
    let folder = path.ends_with(b"/");
    if folder && !out.ends_with(b"/") && !out.is_empty() {
        out.push(b'/');
    }
    if out.is_empty() && !path.is_empty() && !folder {
        out.push(b'.');
    }
    out
}

/// Where a width or a precision of printf() comes from.
enum Size {
    None,
    Known(Vec<u8>),
    Given(Option<usize>),
}
/// One item of a format.
struct Item {
    flags: Vec<u8>,
    width: Size,
    most: Size,
    kind: u8,
    /// Which argument it shows, where the format says that.
    which: Option<usize>,
}
/// What printf() calls an argument of a kind in its messages.
fn called(kind: u8) -> &'static str {
    match kind {
        b'd' | b'i' => "int",
        b'c' => "char",
        b's' | b'S' => "string",
        b'f' | b'F' | b'e' | b'E' | b'g' | b'G' => "float",
        b'%' => "percent",
        _ => "unsigned int",
    }
}
/// Read an item after its %, or None if the format ends in it.
fn item_of(format: &[u8], rest: &mut &[u8]) -> Result<Option<Item>> {
    let number = |rest: &mut &[u8]| {
        let count = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let (number, tail) = rest.split_at(count);
        *rest = tail;
        number.to_vec()
    };
    let malformed = || about(format, NOT_A_FORMAT);
    // Vim's reference manual, printf-$: 1$ is the first argument, for a size too.
    let argument = |rest: &mut &[u8]| {
        let mut after = *rest;
        let digits = number(&mut after);
        let tail = after
            .strip_prefix(b"$")
            .filter(|_| !digits.starts_with(b"0"));
        let which = tail.map(|_| parsed(&digits) as usize).filter(|&n| n > 0);
        if let (Some(tail), Some(_)) = (tail, which) {
            *rest = tail;
        }
        which
    };
    let which = argument(rest);
    let count = rest.iter().take_while(|b| b"-+ #0'".contains(b)).count();
    let (flags, tail) = rest.split_at(count);
    *rest = tail;
    let size = |rest: &mut &[u8]| -> Result<Size> {
        if let Some(tail) = rest.strip_prefix(b"*") {
            *rest = tail;
            return Ok(Size::Given(argument(rest)));
        }
        let digits = number(rest);
        if rest.starts_with(b"$") {
            return Err(malformed());
        }
        Ok(Size::Known(digits))
    };
    let width = size(rest)?;
    let most = match rest.strip_prefix(b".") {
        Some(tail) => {
            *rest = tail;
            size(rest)?
        }
        None => Size::None,
    };
    while let Some(tail) = rest.strip_prefix(b"l").or(rest.strip_prefix(b"h")) {
        *rest = tail;
    }
    let kind = rest.first().copied();
    *rest = rest.get(1..).unwrap_or_default();
    if which.is_some() && !kind.is_some_and(|kind| FORMAT_KINDS.contains(&kind)) {
        return Err(about(format, MIXED_FORMAT));
    }
    Ok(kind.map(|kind| Item {
        flags: flags.to_vec(),
        width,
        most,
        kind,
        which,
    }))
}
const FORMAT_KINDS: &[u8] = b"sScdiuxXobBpfFeEgG";
/// Fail where a format with numbered arguments does not fit them.
fn check_numbered(format: &[u8], items: &[Item], given: usize) -> Result<()> {
    let mut kinds: Vec<Option<&str>> = Vec::new();
    let mut numbered = None;
    let mut use_of = |which: Option<usize>, kind: &'static str| -> Result<()> {
        if *numbered.get_or_insert(which.is_some()) != which.is_some() {
            return Err(about(format, MIXED_FORMAT));
        }
        let Some(which) = which else { return Ok(()) };
        if which > given {
            let what = [format!("{which}").as_bytes(), b" out of bounds: ", format].concat();
            return Err(about(what, "E1503: Positional argument %s"));
        }
        kinds.resize(kinds.len().max(which), None);
        match kinds[which - 1].replace(kind) {
            Some(before) if before != kind => {
                let what = format!("{which} type used inconsistently: {kind}/{before}");
                Err(about(what, "E1504: Positional argument %s"))
            }
            _ => Ok(()),
        }
    };
    for item in items {
        if !FORMAT_KINDS.contains(&item.kind) {
            continue;
        }
        use_of(item.which, called(item.kind))?;
        for size in [&item.width, &item.most] {
            if let Size::Given(which) = size {
                use_of(*which, "int")?;
            }
        }
    }
    match kinds.iter().position(Option::is_none) {
        Some(at) => {
            let what = format!("{} unused in $-style format: ", at + 1);
            Err(about(
                [what.as_bytes(), format].concat(),
                "E1501: format argument %s",
            ))
        }
        None => Ok(()),
    }
}
/// The text of printf(): Vim's reference manual.
fn formatted(given: &[Value]) -> Result<Vec<u8>> {
    enum Piece {
        Plain(usize, usize),
        Item(Item),
    }
    let format = text_at(given, 0)?;
    let (mut pieces, mut items, mut rest) = (Vec::new(), Vec::new(), &format[..]);
    while !rest.is_empty() {
        let at = format.len() - rest.len();
        let count = rest.iter().take_while(|b| **b != b'%').count();
        if count > 0 {
            pieces.push(Piece::Plain(at, at + count));
            rest = &rest[count..];
            continue;
        }
        rest = &rest[1..];
        let Some(item) = item_of(&format, &mut rest)? else {
            break;
        };
        items.push(item);
        pieces.push(Piece::Plain(0, 0));
    }
    check_numbered(&format, &items, given.len() - 1)?;
    let mut items = items.into_iter();
    for piece in &mut pieces {
        if let Piece::Plain(0, 0) = piece {
            *piece = items.next().map_or(Piece::Plain(0, 0), Piece::Item);
        }
    }
    let (values, mut next, mut used) = (&given[1..], 0, 0);
    let mut value_of = |which: Option<usize>| {
        let at = which.map_or(next, |which| which - 1);
        next = at + 1;
        used = used.max(next);
        values.get(at).ok_or(FEW_FOR_FORMAT)
    };
    let mut out = Vec::new();
    for piece in &pieces {
        let item = match piece {
            Piece::Plain(from, to) => {
                extend(&mut out, &format[*from..*to])?;
                continue;
            }
            Piece::Item(item) => item,
        };
        let mut size = |size: &Size| -> Result<Option<i64>> {
            let (n, typed) = match size {
                Size::None => return Ok(None),
                Size::Known(digits) => (parsed(digits) as i64, &digits[..]),
                Size::Given(which) => (value_of(*which)?.number()?, &b""[..]),
            };
            match n.saturating_abs() > WIDEST {
                true => Err(about(typed, TOO_WIDE)),
                false => Ok(Some(n)),
            }
        };
        let mut left = item.flags.contains(&b'-');
        let width = size(&item.width)?.unwrap_or(0);
        left |= width < 0;
        let width = width.unsigned_abs() as usize;
        let most = size(&item.most)?.and_then(|most| usize::try_from(most).ok());
        let kind = item.kind;
        let blanks = |out: &mut Vec<u8>, count: usize, with: u8| {
            out.resize(out.len() + count, with);
        };
        if !FORMAT_KINDS.contains(&kind) {
            // Measured: what is no item stays as it is.
            let gap = if kind == b'%' {
                width.saturating_sub(1)
            } else {
                0
            };
            blanks(&mut out, if left { 0 } else { gap }, b' ');
            out.push(kind);
            blanks(&mut out, if left { gap } else { 0 }, b' ');
            continue;
        }
        let value = value_of(item.which)?;
        let has = |flag| item.flags.contains(&flag);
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
                if let Some(most) = most {
                    let end = match kind {
                        b's' => most.min(text.len()),
                        _ => {
                            let mut left = most;
                            let fits = |unit: &Unit| {
                                let rest = left.checked_sub(cells_alone(*unit));
                                left = rest.unwrap_or(left);
                                rest.is_some()
                            };
                            text.units().take_while(fits).map(Unit::width).sum()
                        }
                    };
                    text.truncate(end);
                }
                (zeros, cells) = (false, kind == b'S');
                (String::new(), text)
            }
            // Measured: one byte.
            b'c' => {
                zeros = false;
                (String::new(), vec![value.number()? as u8])
            }
            b'f' | b'F' | b'e' | b'E' | b'g' | b'G' => {
                if !matches!(value, Float(_) | Number(_)) {
                    return Err("E807: Expected Float argument for printf()");
                }
                let x = value.float()?;
                let text = float_text(x.abs(), kind, most);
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
            true => text.units().map(cells_alone).sum(),
            false => text.len(),
        };
        let gap = width.saturating_sub(before.len() + used);
        blanks(&mut out, if left || zeros { 0 } else { gap }, b' ');
        out.extend(before.bytes());
        blanks(&mut out, if zeros { gap } else { 0 }, b'0');
        extend(&mut out, &text)?;
        blanks(&mut out, if left { gap } else { 0 }, b' ');
    }
    if used < values.len() {
        return Err(MANY_FOR_FORMAT);
    }
    // A text has no byte 0, which %c can ask for.
    let end = out.iter().position(|b| *b == 0);
    out.truncate(end.unwrap_or(out.len()));
    Ok(out)
}
/// The cells of a character that is not in a line. Measured: a tab has one, and so has what a
/// terminal gives two cells to.
pub(crate) fn cells_alone(unit: Unit) -> usize {
    let columns = Columns {
        tabstop: crate::Stops::EIGHT,
        list: false,
    };
    match unit {
        Unit::Scalar(c) if c.is_ascii_control() => 1,
        Unit::Scalar(c) if c >= '\u{100}' && super::library::is_hidden(c.into()) => 6,
        unit => columns.cells(unit, 0),
    }
}
/// A floating-point number that is not below 0, by a letter of printf().
fn float_text(x: f64, kind: u8, most: Option<usize>) -> String {
    let places = most.unwrap_or(6);
    let powered = || {
        let text = format!("{x:.places$e}");
        let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
        let power: i32 = power.parse().unwrap_or(0);
        (digits.to_owned(), power)
    };
    // Measured: %g has the digits of %f or of %e, and no zeros at the end unless a precision
    // asks for them.
    let short = |text: String| match text.contains('.') && most.is_none() {
        true => {
            let text = text.trim_end_matches('0');
            let last = if text.ends_with('.') { "0" } else { "" };
            format!("{text}{last}")
        }
        false => text,
    };
    let text = match kind.to_ascii_lowercase() {
        _ if x.is_nan() => "nan".to_owned(),
        _ if x.is_infinite() => "inf".to_owned(),
        b'f' => format!("{x:.places$}"),
        b'e' => {
            let (digits, power) = powered();
            let sign = if power < 0 { '-' } else { '+' };
            format!("{digits}e{sign}{:02}", power.abs())
        }
        _ if x == 0.0 || (0.001..1e7).contains(&x) => short(format!("{x:.places$}")),
        _ => {
            let (digits, power) = powered();
            format!("{}e{power}", short(digits))
        }
    };
    match kind.is_ascii_uppercase() {
        true => text.to_uppercase(),
        false => text,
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
            // Measured: too small ones and too large ones have the same distance from 0.
            Float(x) => Ok(Number((*x as i64).max(-i64::MAX))),
            value => value.number().map(Number),
        }),
        b"str2float" => {
            let quoted = given.get(1).is_some_and(Value::is_something);
            Some(given[0].text().map(|text| match quoted {
                true => Float(float_in(&without_quotes(&text))),
                false => Float(float_in(&text)),
            }))
        }
        b"ceil" => float(f64::ceil),
        b"floor" => float(f64::floor),
        b"round" => float(|x| {
            // Measured: 0 has a sign then, and half a step up from the number counts.
            if x > 0.0 {
                (x + 0.5).floor()
            } else {
                (x - 0.5).ceil()
            }
        }),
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
    let (minus, digits) = signed(text, <[u8]>::trim_ascii_start);
    let sign = if minus { -1.0 } else { 1.0 };
    if let [b'0', b'x' | b'X', rest @ ..] = digits {
        return sign * from_hexadecimal(rest);
    }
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

/// A floating-point number with hexadecimal digits: ISO C, strtod().
fn from_hexadecimal(text: &[u8]) -> f64 {
    let (mut value, mut power, mut point) = (0.0, 0i32, false);
    let mut rest = text;
    while let Some((&b, tail)) = rest.split_first() {
        match char::from(b).to_digit(16) {
            Some(digit) => {
                value = value * 16.0 + f64::from(digit);
                power -= i32::from(point) * 4;
            }
            None if b == b'.' && !point => point = true,
            None => break,
        }
        rest = tail;
    }
    if let [b'p' | b'P', rest @ ..] = rest {
        let (minus, digits_left) = match rest {
            [b'-', rest @ ..] => (true, rest),
            [b'+', rest @ ..] => (false, rest),
            rest => (false, rest),
        };
        let n = digits(&mut &digits_left[..], 10, 0)
            .unwrap_or(0)
            .min(100_000) as i32;
        power = power.saturating_add(if minus { -n } else { n });
    }
    value * 2f64.powi(power)
}

fn of_lists(name: &[u8], given: &[Value]) -> Option<Result<Value>> {
    let run = || -> Result<Option<Value>> {
        Ok(Some(match name {
            b"copy" => given[0].copy(),
            b"deepcopy" => {
                let apart = given.get(1).map_or(Ok(false), Value::is_true)?;
                given[0].deep_copy(apart)?
            }
            b"type" => Number(given[0].kind()),
            b"empty" => (!given[0].is_something()).into(),
            b"get" => {
                let usual = || given.get(2).cloned().unwrap_or(Number(0));
                match &given[0] {
                    Value::List(list) => {
                        let items = list.items.borrow();
                        let at = place_of(given[1].number()?, items.len());
                        at.map_or_else(usual, |at| items[at].clone())
                    }
                    Value::Dict(dict) => {
                        let found = dict.items.borrow().get(&given[1].text()?).cloned();
                        found.unwrap_or_else(usual)
                    }
                    Value::Blob(bytes) => {
                        let bytes = bytes.items.borrow();
                        let at = place_of(given[1].number()?, bytes.len());
                        match at {
                            Some(at) => Number(bytes[at].into()),
                            None => given.get(2).cloned().unwrap_or(Number(-1)),
                        }
                    }
                    Value::Function(callee) => match &given[1].text()?[..] {
                        b"name" => Text(callee.name.clone()),
                        b"func" => Value::Function(callee.clone()),
                        b"args" => callee.given.clone().into(),
                        b"dict" => match &callee.own {
                            Some(own) => Value::Dict(own.clone()),
                            None => Number(0),
                        },
                        // Only the editor knows what a function takes.
                        b"arity" => return Ok(None),
                        other => return Err(about(other, BAD_ARGUMENT)),
                    },
                    _ => return Err(blamed(name, ANY_ITEMS)),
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
                Text(text) if name == b"items" => {
                    let units = text.unit_indices().enumerate();
                    let pairs = units.map(|(n, (at, unit))| {
                        let one = text[at..at + unit.width()].to_vec();
                        vec![n.into(), Text(one)].into()
                    });
                    pairs.collect::<Vec<_>>().into()
                }
                _ => return Err(DICT),
            },
            b"max" | b"min" => {
                let items: Vec<_> = match &given[0] {
                    Value::List(list) => list.items.borrow().clone(),
                    Value::Dict(dict) => dict.items.borrow().values().cloned().collect(),
                    _ => return Err(blamed(name, EITHER)),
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
                let items = match &given[0] {
                    Value::List(list) => list.items.borrow().clone(),
                    Value::Blob(bytes) => {
                        let bytes = bytes.items.borrow();
                        bytes.iter().map(|&b| Number(b.into())).collect()
                    }
                    _ => return Err("E897: List or Blob required"),
                };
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
                            Some(start) => place_of(start.number()?, items.len())
                                .ok_or_else(|| about(said(start), OUTSIDE))?,
                        };
                        items[start..].to_vec()
                    }
                    Value::Dict(_) if given.len() > 3 => return Err("E474: Invalid argument"),
                    Value::Dict(dict) => dict.items.borrow().values().cloned().collect(),
                    _ => {
                        return Err(
                            "E706: Argument of count() must be a List, String or Dictionary",
                        )
                    }
                };
                let mut count = 0;
                for item in &items {
                    count += i64::from(same(item, &given[1], any_case)?);
                }
                Number(count)
            }
            b"flattennew" | b"flatten" => {
                let depth = number_at(given, 1, i64::MAX)?;
                if depth < 0 {
                    return Err("E900: maxdepth must be non-negative number");
                }
                let (mut out, mut from) = (Vec::new(), Vec::new());
                let mut steps = 0;
                for (at, item) in list_of(&given[0])?.iter().enumerate() {
                    flatten(std::slice::from_ref(item), depth, &mut steps, &mut out)?;
                    let same = !matches!(item, Value::List(_)) || depth == 0;
                    from.resize(out.len(), Some(at).filter(|_| same));
                }
                match (name, &given[0]) {
                    (b"flatten", Value::List(list)) => {
                        list.allows(Change::Items)?;
                        list.takes(&out);
                        let old = std::mem::replace(&mut *list.items.borrow_mut(), out);
                        drop(old);
                        list.reordered(&from);
                        given[0].clone()
                    }
                    _ => out.into(),
                }
            }
            b"add" => match &given[0] {
                Value::List(list) => {
                    list.allows(Change::Items)?;
                    accepts(&**list, [&given[1]])?;
                    list.takes([&given[1]]);
                    list.items.borrow_mut().push(given[1].clone());
                    given[0].clone()
                }
                Value::Blob(bytes) => {
                    bytes.allows(Change::Items)?;
                    let one = given[1].number()? as u8;
                    fits(bytes.items.borrow().len())?;
                    bytes.items.borrow_mut().push(one);
                    given[0].clone()
                }
                _ => return Err("E897: List or Blob required"),
            },
            b"insert" => match &given[0] {
                Value::Blob(bytes) => {
                    bytes.allows(Change::Items)?;
                    let at = number_at(given, 2, 0)?;
                    let length = bytes.items.borrow().len();
                    let place = usize::try_from(at).ok().filter(|&at| at <= length);
                    let place = place.ok_or_else(|| about(at.to_string(), BAD_ARGUMENT))?;
                    let one = byte(&given[1])?;
                    bytes.items.borrow_mut().insert(place, one);
                    given[0].clone()
                }
                Value::List(list) => {
                    list.allows(Change::Items)?;
                    let place = gap(number_at(given, 2, 0)?, list.items.borrow().len())?;
                    accepts(&**list, [&given[1]])?;
                    list.takes([&given[1]]);
                    list.items.borrow_mut().insert(place, given[1].clone());
                    list.moved(place, 0, 1);
                    given[0].clone()
                }
                _ => return Err("E899: Argument of insert() must be a List or Blob"),
            },
            b"extend" | b"extendnew" => {
                let whole = match name {
                    b"extend" => given[0].clone(),
                    _ => given[0].copy(),
                };
                match (&whole, &given[1]) {
                    (Value::List(list), Value::List(more)) => {
                        list.allows(Change::Items)?;
                        let more = more.items.borrow().clone();
                        let length = list.items.borrow().len();
                        if length.saturating_add(more.len()) > MOST as usize {
                            return Err(LONG_RANGE);
                        }
                        let place = gap(number_at(given, 2, length as i64)?, length)?;
                        accepts(&**list, &more)?;
                        list.moved(place, 0, more.len());
                        list.takes(&more);
                        list.items.borrow_mut().splice(place..place, more);
                    }
                    (Value::Dict(dict), Value::Dict(more)) => {
                        dict.allows(Change::Items)?;
                        let how = if given.len() > 2 {
                            given[2].text()?
                        } else {
                            b"force".to_vec()
                        };
                        if !matches!(&how[..], b"keep" | b"error" | b"force") {
                            return Err(about(how, BAD_ARGUMENT));
                        }
                        // It can be the same dictionary.
                        let more = more.items.borrow().clone();
                        if let Some((want, have)) = dict.refuses(more.values()) {
                            let (want, have) = (want.name(), have.name());
                            let text = format!("expected {want} but got {have} in extend()");
                            return Err(about(text, MISTYPED));
                        }
                        for (key, value) in more {
                            let there = dict.items.borrow().contains_key(&key);
                            match &how[..] {
                                b"keep" if there => continue,
                                b"error" if there => {
                                    return Err(about(key, "E737: Key already exists:"));
                                }
                                _ if there && dict.allows(Change::Key(&key)).is_err() => {
                                    return Err(about(
                                        &b"extend() argument"[..],
                                        super::value::FIXED,
                                    ));
                                }
                                _ => {}
                            }
                            dict.takes([&value]);
                            let old = dict.items.borrow_mut().insert(key, value);
                            drop(old);
                        }
                    }
                    _ => return Err(blamed(name, EITHER)),
                }
                whole
            }
            b"remove" => match &given[0] {
                Value::List(list) => {
                    list.allows(Change::Items)?;
                    let length = list.items.borrow().len();
                    let place = |value: &Value| -> Result<usize> {
                        let at = place_of(value.number()?, length);
                        at.ok_or_else(|| about(said(value), OUTSIDE))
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
                Value::Dict(_) if given.len() > 2 => {
                    return Err(blamed(name, super::functions::MANY));
                }
                Value::Dict(dict) => {
                    dict.allows(Change::Items)?;
                    let key = given[1].text()?;
                    dict.loosen(&key);
                    let gone = dict.items.borrow_mut().remove(&key);
                    let quoted = || [b"\"", &key[..], b"\""].concat();
                    gone.ok_or_else(|| about(quoted(), NO_KEY))?
                }
                Value::Blob(bytes) => {
                    bytes.allows(Change::Items)?;
                    let length = bytes.items.borrow().len();
                    let wrong = |value: &Value| about(said(value), NO_BYTE_THERE);
                    let place = |value: &Value| -> Result<usize> {
                        place_of(value.number()?, length).ok_or_else(|| wrong(value))
                    };
                    let from = place(&given[1])?;
                    match given.get(2) {
                        None => Number(bytes.items.borrow_mut().remove(from).into()),
                        Some(end) => {
                            let to = place(end)?;
                            if to < from {
                                return Err(wrong(end));
                            }
                            blob(bytes.items.borrow_mut().drain(from..=to).collect())
                        }
                    }
                }
                _ => return Err(blamed(name, ANY_ITEMS)),
            },
            b"reverse" => match &given[0] {
                Value::List(list) => {
                    list.allows(Change::Items)?;
                    list.items.borrow_mut().reverse();
                    let count = list.items.borrow().len();
                    list.reordered(&(0..count).rev().map(Some).collect::<Vec<_>>());
                    given[0].clone()
                }
                Value::Blob(bytes) => {
                    // Measured: a lock does not keep the bytes from this, nor from map().
                    bytes.items.borrow_mut().reverse();
                    given[0].clone()
                }
                Text(text) => {
                    let starts = starts(text, true);
                    let ends = starts.iter().skip(1);
                    let mut parts: Vec<_> = starts
                        .iter()
                        .zip(ends)
                        .map(|(&a, &b)| &text[a..b])
                        .collect();
                    parts.reverse();
                    Text(parts.concat())
                }
                _ => return Err("E1252: String, List or Blob required for argument 1"),
            },
            _ => return Ok(None),
        }))
    };
    run().transpose()
}
/// Whether an item is the one that index() or count() look for.
pub(crate) fn same(item: &Value, wanted: &Value, any_case: bool) -> Result<bool> {
    if item.kind() != wanted.kind() {
        return Ok(false);
    }
    item.compare(b"==", wanted, any_case)
}
/// The place between the items of a list that a number of a script means.
fn gap(n: i64, length: usize) -> Result<usize> {
    let place = usize::try_from(counted(n, length)).ok();
    let place = place.filter(|&place| place <= length);
    place.ok_or_else(|| about(n.to_string(), OUTSIDE))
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
    /// Texts in the order of a locale.
    Locale(bu_collate::Collation),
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
            b"n" => Order::Number,
            b"N" => Order::Digits,
            b"f" => Order::Float,
            _ => return None,
        })
    }
    pub fn of(&self, a: &Value, b: &Value) -> Result<Ordering> {
        Ok(match self {
            Order::Text { .. } | Order::Locale(_) => {
                // Measured: texts come first, and what string() makes of the others orders them.
                let rank = |value: &Value| u8::from(!matches!(value, Text(_)));
                let shown = |value: &Value| match value {
                    Text(text) => Ok(text.clone()),
                    value => value.written(),
                };
                let (one, two) = (shown(a)?, shown(b)?);
                rank(a).cmp(&rank(b)).then_with(|| match self {
                    Order::Text { any_case: true } => folded(&one).cmp(&folded(&two)),
                    Order::Locale(collation) => collation.compare(&one, &two),
                    _ => one.cmp(&two),
                })
            }
            Order::Number => {
                let number = |value: &Value| match value {
                    Number(n) => *n as f64,
                    Float(x) => *x,
                    _ => 0.0,
                };
                number(a).total_cmp(&number(b))
            }
            Order::Digits => a.number()?.cmp(&b.number()?),
            Order::Float => {
                // Measured: 0 and -0 are the same.
                let (a, b) = (a.as_float()?, b.as_float()?);
                a.partial_cmp(&b).unwrap_or_else(|| a.total_cmp(&b))
            }
        })
    }
}
