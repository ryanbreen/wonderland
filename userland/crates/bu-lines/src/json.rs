//! JSON in the script language, and its form in JavaScript: Vim's reference manual, builtin.txt,
//! json_encode() and js_encode().
use super::{
    expression::encoded as add_character,
    texts::about,
    value::{digits, parsed, room, still_wanted, Shared, Special, Value, MOST_NESTED, PIECE},
    Result,
};
use std::collections::BTreeMap;
use Value::{Float, Number, Text};

pub(crate) const WRONG: &str = "E491: JSON decode error at '%s'";
const TWICE: &str = "E938: Duplicate key in JSON: \"%s\"";
const MORE: &str = "E488: Trailing characters:";

/// The JSON of a value.
pub(crate) fn encoded(value: &Value, js: bool) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    encode(value, js, &mut Vec::new(), &mut out)?;
    Ok(out)
}

fn quote(text: &[u8], out: &mut Vec<u8>) -> Result<()> {
    out.push(b'"');
    let mut asked = out.len();
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '"' | '\\' => out.extend([b'\\', c as u8]),
                '\n' => out.extend(b"\\n"),
                '\t' => out.extend(b"\\t"),
                '\r' => out.extend(b"\\r"),
                '\x08' => out.extend(b"\\b"),
                '\x0c' => out.extend(b"\\f"),
                c if c < ' ' => out.extend(format!("\\u{:04x}", c as u32).bytes()),
                c => out.extend(c.encode_utf8(&mut [0; 4]).bytes()),
            }
            if out.len() - asked >= PIECE {
                room(out, 0)?;
                asked = out.len();
            }
        }
        if !chunk.invalid().is_empty() {
            out.extend("\u{fffd}".bytes());
        }
    }
    out.push(b'"');
    Ok(())
}

/// `above` has the lists and dictionaries that the value is in. Measured: one that is in itself
/// is empty there.
fn encode(value: &Value, js: bool, above: &mut Vec<*const ()>, out: &mut Vec<u8>) -> Result<()> {
    room(out, 0)?;
    let place = value.place();
    let again = place.is_some_and(|place| above.contains(&place));
    if place.is_some() {
        if above.len() >= MOST_NESTED {
            return Err("E724: Variable nested too deep for displaying");
        }
    }
    above.extend(place);
    match value {
        Value::List(_) if again => out.extend(b"[]"),
        Value::Dict(_) if again => out.extend(b"{}"),
        Text(text) => quote(text, out)?,
        Value::List(list) => {
            let items = list.items.borrow();
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                out.extend(if i > 0 { &b","[..] } else { b"" });
                // Vim's reference manual, js_encode(): v:none is nothing between two commas.
                match item {
                    Value::Special(Special::None) if js => {
                        out.extend(if i + 1 == items.len() { &b","[..] } else { b"" });
                    }
                    item => encode(item, js, above, out)?,
                }
            }
            out.push(b']');
        }
        Value::Dict(dict) => {
            out.push(b'{');
            for (i, (key, item)) in dict.items.borrow().iter().enumerate() {
                out.extend(if i > 0 { &b","[..] } else { b"" });
                let word = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
                let first = key.first().is_some_and(|b| !b.is_ascii_digit());
                match js && first && key.iter().all(word) {
                    true => out.extend_from_slice(key),
                    false => quote(key, out)?,
                }
                out.push(b':');
                encode(item, js, above, out)?;
            }
            out.push(b'}');
        }
        Value::Special(special) => out.extend(match special {
            Special::True => &b"true"[..],
            Special::False => b"false",
            _ => b"null",
        }),
        Float(x) if x.is_nan() => out.extend(b"NaN"),
        Float(x) if x.is_infinite() => out.extend(match *x > 0.0 {
            true => &b"Infinity"[..],
            false => b"-Infinity",
        }),
        Value::Function(_) => return Err("E1161: Cannot json encode a func"),
        Value::Job(_) => return Err("E1161: Cannot json encode a job"),
        Value::Channel(_) => return Err("E1161: Cannot json encode a channel"),
        Value::Blob(blob) => {
            out.push(b'[');
            for (n, part) in blob.items.borrow().chunks(PIECE).enumerate() {
                room(out, 4 * part.len())?;
                for (at, b) in part.iter().enumerate() {
                    out.extend(if n + at > 0 { &b","[..] } else { b"" });
                    let digits = [b / 100, b / 10 % 10, b % 10];
                    let first = digits[..2].iter().take_while(|digit| **digit == 0).count();
                    out.extend(digits[first..].iter().map(|digit| b'0' + digit));
                }
            }
            out.push(b']');
        }
        value => out.extend(value.text()?),
    }
    if place.is_some() {
        above.pop();
    }
    Ok(())
}

/// The value of some JSON. Measured: no text at all is v:none.
pub(crate) fn decoded(text: &[u8], js: bool) -> Result<Value> {
    let mut reader = Reader {
        whole: text,
        rest: text.trim_ascii(),
        js,
    };
    if reader.rest.is_empty() {
        return Ok(Value::Special(Special::None));
    }
    let value = reader.value(0)?;
    match reader.rest.trim_ascii_start() {
        b"" => Ok(value),
        rest => Err(about(rest, MORE)),
    }
}

struct Reader<'a> {
    whole: &'a [u8],
    rest: &'a [u8],
    js: bool,
}
impl Reader<'_> {
    /// Measured: where a text ends too early, all of it is wrong.
    fn fails<T>(&self) -> Result<T> {
        let at = self.rest.trim_ascii_start();
        Err(about(if at.is_empty() { self.whole } else { at }, WRONG))
    }
    fn take(&mut self, sign: u8) -> bool {
        self.rest = self.rest.trim_ascii_start();
        let there = self.rest.first() == Some(&sign);
        self.rest = &self.rest[usize::from(there)..];
        there
    }
    /// Whether more items come after one of a list or a dictionary, up to a sign.
    fn goes_on(&mut self, end: u8) -> Result<bool> {
        match self.take(b',') {
            true => Ok(!self.take(end)),
            false if self.take(end) => Ok(false),
            false => self.fails(),
        }
    }
    fn value(&mut self, depth: usize) -> Result<Value> {
        still_wanted()?;
        if depth >= MOST_NESTED {
            return self.fails();
        }
        self.rest = self.rest.trim_ascii_start();
        let words = [
            (&b"true"[..], Value::Special(Special::True)),
            (b"false", Value::Special(Special::False)),
            (b"null", Value::Special(Special::Null)),
            (b"NaN", Float(f64::NAN)),
            (b"Infinity", Float(f64::INFINITY)),
            (b"-Infinity", Float(f64::NEG_INFINITY)),
        ];
        for (word, value) in words {
            let start = self.rest.get(..word.len());
            if start.is_some_and(|start| start.eq_ignore_ascii_case(word)) {
                self.rest = &self.rest[word.len()..];
                return Ok(value);
            }
        }
        match self.rest {
            [b'[', ..] => {
                self.take(b'[');
                let mut items = Vec::new();
                let mut more = !self.take(b']');
                while more {
                    let empty = self.js && self.rest.trim_ascii_start().starts_with(b",");
                    items.push(match empty {
                        true => Value::Special(Special::None),
                        false => self.value(depth + 1)?,
                    });
                    more = self.goes_on(b']')?;
                }
                Ok(items.into())
            }
            [b'{', ..] => {
                self.take(b'{');
                let mut items = BTreeMap::new();
                let mut more = !self.take(b'}');
                while more {
                    let key = self.key(depth)?;
                    if !self.take(b':') {
                        return self.fails();
                    }
                    let value = self.value(depth + 1)?;
                    if items.contains_key(&key) {
                        return Err(about(&key, TWICE));
                    }
                    items.insert(key, value);
                    more = self.goes_on(b'}')?;
                }
                Ok(Value::Dict(Shared::new(items)))
            }
            [b'"', ..] => self.text().map(Text),
            [b'\'', ..] if self.js => self.text().map(Text),
            [b'0', b'x' | b'X', ..] => self.fails(),
            [b'-', b'0'..=b'9', ..] | [b'0'..=b'9', ..] => {
                let sign = usize::from(self.rest[0] == b'-');
                let digits_of = |s: &[u8]| s.iter().take_while(|b| b.is_ascii_digit()).count();
                let count = digits_of(&self.rest[sign..]);
                let all = &self.rest[sign..];
                let power = match all.get(count..) {
                    Some([b'e' | b'E', b'+' | b'-', rest @ ..]) => (digits_of(rest), 2),
                    Some([b'e' | b'E', rest @ ..]) => (digits_of(rest), 1),
                    _ => (0, 0),
                };
                let length = match power {
                    (0, _) => float_part(all),
                    (digits, start) => Some(count + start + digits),
                };
                Ok(match length {
                    Some(length) => {
                        let (number, rest) = self.rest.split_at(sign + length);
                        self.rest = rest;
                        Float(parsed(number))
                    }
                    None => {
                        let n = digits(&mut &all[..count], 10, 0).unwrap_or(0);
                        self.rest = &all[count..];
                        Number(if sign > 0 { -n } else { n })
                    }
                })
            }
            _ => self.fails(),
        }
    }
    /// The key of an item: in JavaScript it can do without quotation marks.
    fn key(&mut self, depth: usize) -> Result<Vec<u8>> {
        self.rest = self.rest.trim_ascii_start();
        let quoted = matches!(self.rest, [b'"' | b'\'', ..]);
        if self.js && !quoted {
            let part = |b: &&u8| **b > b' ' && !b":,{}[]\"'".contains(b);
            let count = self.rest.iter().take_while(part).count();
            if count == 0 {
                return self.fails();
            }
            let (key, rest) = self.rest.split_at(count);
            self.rest = rest;
            return Ok(key.to_vec());
        }
        let before = self.rest;
        match self.value(depth + 1)? {
            Value::List(_) | Value::Dict(_) => {
                self.rest = before;
                self.fails()
            }
            key => key.text(),
        }
    }
    fn text(&mut self) -> Result<Vec<u8>> {
        let whole = self.whole;
        let wrong = || about(whole, WRONG);
        let quote = self.rest[0];
        let mut out = Vec::new();
        let mut rest = &self.rest[1..];
        let mut asked = 0;
        loop {
            if out.len() - asked >= PIECE {
                room(&out, 0)?;
                asked = out.len();
            }
            let (&b, tail) = rest.split_first().ok_or_else(wrong)?;
            rest = tail;
            if b == quote {
                self.rest = rest;
                return Ok(out);
            }
            if b != b'\\' {
                out.push(b);
                continue;
            }
            let (&b, tail) = rest.split_first().ok_or_else(wrong)?;
            rest = tail;
            match b {
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'r' => out.push(b'\r'),
                b'b' => out.push(8),
                b'f' => out.push(12),
                b'u' => {
                    let mut unit = || -> Option<u32> {
                        let digit = |b: &u8| char::from(*b).to_digit(16);
                        let digits: Vec<_> = rest.iter().take(4).map_while(digit).collect();
                        rest = &rest[digits.len()..];
                        let ends = !rest.first().is_some_and(u8::is_ascii_alphanumeric);
                        let whole = digits.len() == 4 || ends && !digits.is_empty();
                        whole.then(|| digits.iter().fold(0, |n, d| n * 16 + d))
                    };
                    let first = unit().ok_or_else(wrong)?;
                    // One character past U+FFFF is two of these.
                    let second = match (first, &rest) {
                        (0xd800..0xdc00, [b'\\', b'u', tail @ ..]) => {
                            let digits = tail.get(..4).and_then(|s| std::str::from_utf8(s).ok());
                            let unit = digits.and_then(|s| u32::from_str_radix(s, 16).ok());
                            unit.filter(|unit| (0xdc00..0xe000).contains(unit))
                        }
                        _ => None,
                    };
                    let mut n = first;
                    if let Some(second) = second {
                        rest = &rest[6..];
                        n = 0x1_0000 + ((first - 0xd800) << 10) + (second - 0xdc00);
                    }
                    // Vim has no byte 0 in a text.
                    if n != 0 {
                        add_character(n, &mut out);
                    }
                }
                b => out.push(b),
            }
        }
    }
}

/// How long a number with a point is, whatever comes after it.
fn float_part(s: &[u8]) -> Option<usize> {
    let digits = |from: usize| s[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let point = digits(0);
    if s.get(point) != Some(&b'.') {
        return None;
    }
    let end = point + 1 + digits(point + 1);
    let sign = usize::from(matches!(s.get(end + 1), Some(b'+' | b'-')));
    let power = match s.get(end) {
        Some(b'e' | b'E') if s.len() > end + 1 + sign => digits(end + 1 + sign),
        _ => 0,
    };
    Some(end + usize::from(power > 0) * (1 + sign + power))
}
