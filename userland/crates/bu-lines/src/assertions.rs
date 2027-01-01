//! The functions of the script language with which scripts check themselves: Vim's reference
//! manual, testing.txt, assert-functions. What does not hold goes into v:errors.
use super::{
    builtin::path_of,
    interrupt::INTERRUPTED,
    pieces::Pieces,
    texts::{number_at, place_in, same, text_at},
    value::{Change, Special, Value},
    Editor, Result,
};
use bu_bytes::{ByteSlice, Unit};
use std::{collections::BTreeMap, io::Write};
use Value::{Float, Number, Text};

const TWO_TEXTS: &str =
    "E856: \"assert_fails()\" second argument must be a string or a list with one or two strings";
/// From how many on the same characters in a row are only counted. Measured.
const MANY_ALIKE: usize = 21;

/// What a message shows of a value.
fn shown(value: &Value) -> Result<Vec<u8>> {
    Ok(plain(&value.written()?))
}
/// A text with names for the characters that nobody sees, and long rows of one counted.
fn plain(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut units = text.units().peekable();
    while let Some(unit) = units.next() {
        let mut count = 1;
        while units.next_if_eq(&unit).is_some() {
            count += 1;
        }
        let mut one = bu_bytes::ByteString::default();
        match unit {
            Unit::Scalar('\n') => one.0.extend(b"\\n"),
            Unit::Scalar('\t') => one.0.extend(b"\\t"),
            Unit::Scalar('\r') => one.0.extend(b"\\r"),
            Unit::Scalar('\x08') => one.0.extend(b"\\b"),
            Unit::Scalar('\x0c') => one.0.extend(b"\\f"),
            Unit::Scalar('\x1b') => one.0.extend(b"\\e"),
            Unit::Scalar('\\') => one.0.extend(b"\\\\"),
            Unit::Scalar(c) if c.is_ascii_control() => {
                one.0.extend(format!("\\x{:02x}", u32::from(c)).bytes());
            }
            unit => one.push_unit(unit),
        }
        if count < MANY_ALIKE {
            out.extend(one.0.repeat(count));
        } else {
            out.extend(b"\\[");
            out.extend(&one.0);
            out.extend(format!(" occurs {count} times]").bytes());
        }
    }
    out
}

impl Editor {
    /// The functions whose names start with assert_. Each one gives 1 when it added an error.
    pub(crate) fn on_assertions(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let Some(name) = name.strip_prefix(b"assert_") else {
            return Ok(None);
        };
        let (about, wrong) = match name {
            b"equal" | b"notequal" => {
                let alike = same(&given[0], &given[1], false)?;
                let wrong = match (name, alike) {
                    (b"equal", false) => Some(unequal(&given[0], &given[1])?),
                    (b"notequal", true) => {
                        Some([b"Expected not equal to ", &shown(&given[0])?[..]].concat())
                    }
                    _ => None,
                };
                (given.get(2), wrong)
            }
            b"true" | b"false" => {
                let wanted = name == b"true";
                let holds = match &given[0] {
                    Number(n) => (*n != 0) == wanted,
                    Value::Special(Special::True) => wanted,
                    Value::Special(Special::False) => !wanted,
                    _ => false,
                };
                let word = if wanted { "True" } else { "False" };
                let start = format!("Expected {word} but got ").into_bytes();
                let wrong = match holds {
                    true => None,
                    false => Some([start, shown(&given[0])?].concat()),
                };
                (given.get(1), wrong)
            }
            b"match" | b"notmatch" => {
                let (pattern, text) = (given[0].text()?, given[1].text()?);
                // Measured: 'ignorecase' does not count here.
                let found = self.script_pattern(&pattern, false)?.find_text(&text, 0)?;
                let word = if name == b"match" {
                    &b" does not match "[..]
                } else {
                    b" does match "
                };
                let wrong = match found.is_some() == (name == b"match") {
                    true => None,
                    false => Some(
                        [
                            &b"Pattern "[..],
                            &shown(&given[0])?,
                            word,
                            &shown(&given[1])?,
                        ]
                        .concat(),
                    ),
                };
                (given.get(2), wrong)
            }
            b"inrange" => (given.get(3), out_of_range(&given[..3])?),
            b"report" => (None, Some(given[0].text()?)),
            b"exception" => {
                let caught = self.caught.as_ref().map(|caught| caught.text.clone());
                let wanted = given[0].text()?;
                let wrong = match caught {
                    None => Some(b"v:exception is not set".to_vec()),
                    Some(text) if place_in(&text, &wanted, 0).is_some() => None,
                    Some(text) => Some(unequal(&given[0], &Text(text))?),
                };
                (given.get(1), wrong)
            }
            b"equalfile" => {
                let mut texts = Vec::new();
                for name in &given[..2] {
                    let name = name.text()?;
                    let text = match Pieces::open(path_of(&name))? {
                        Ok(mut file) => file.all(u64::MAX)?,
                        Err(e) => Err(e),
                    };
                    texts.push(text.map_err(|_| name));
                }
                let wrong = match &texts[..] {
                    [Err(name), _] | [_, Err(name)] => {
                        Some([b"E485: Can't read file ", &name[..]].concat())
                    }
                    [Ok(a), Ok(b)] => difference(a, b),
                    _ => None,
                };
                (given.get(2), wrong)
            }
            b"fails" => return self.fails(given, out).map(Some),
            b"beeps" | b"nobeep" => {
                let command = given[0].text()?;
                let before = std::mem::take(&mut self.rang);
                let mut nobody = std::io::empty();
                let done = self.execute_text(&command, &mut super::Input::typed(&mut nobody), out);
                let rang = std::mem::replace(&mut self.rang, before);
                done?;
                let (wrong, how) = match name {
                    b"beeps" => (!rang, &b"command did not beep: "[..]),
                    _ => (rang, &b"command did beep: "[..]),
                };
                (None, wrong.then(|| [how, &command].concat()))
            }
            _ => return Ok(None),
        };
        let about = match about {
            Some(Text(text)) if text.is_empty() => None,
            Some(Text(text)) => Some(text.clone()),
            Some(value) => Some(value.written()?),
            None => None,
        };
        match wrong {
            Some(wrong) => self.assert_failed(about.as_deref(), &wrong),
            None => Ok(Number(0)),
        }
        .map(Some)
    }
    fn assert_failed(&mut self, about: Option<&[u8]>, wrong: &[u8]) -> Result<Value> {
        let mut text = self.trace();
        match self.sources.last() {
            Some(source) if source.row > 0 => {
                text.extend(format!(" line {}: ", source.row).bytes())
            }
            _ if !text.is_empty() => text.extend(b": "),
            _ => {}
        }
        if let Some(about) = about {
            text.extend_from_slice(about);
            text.extend(b": ");
        }
        text.extend_from_slice(wrong);
        let Some(Value::List(all)) = self.variable(b"v:errors") else {
            return Ok(Number(1));
        };
        // One that keeps the list from changing has not to hear of more.
        if all.allows(Change::Items).is_ok() {
            all.items.borrow_mut().push(Text(text));
        }
        Ok(Number(1))
    }
    /// assert_fails(): run a command that has to have an error.
    fn fails(&mut self, given: &[Value], out: &mut dyn Write) -> Result<Value> {
        let command = given[0].text()?;
        let wanted = match given.get(1) {
            None => Vec::new(),
            Some(Text(text)) => vec![text.clone()],
            Some(Value::List(list)) => {
                let items: Result<Vec<_>> = list.items.borrow().iter().map(Value::text).collect();
                let items = items?;
                if items.is_empty() || items.len() > 2 {
                    return Err(TWO_TEXTS);
                }
                items
            }
            Some(_) => return Err("E1222: String or List required for argument 2"),
        };
        let caught = self.caught.take();
        let before = (
            std::mem::take(&mut self.detail),
            self.thrown.take(),
            self.take_note(),
        );
        self.trying += 1;
        let mut nobody = std::io::empty();
        let done = self.execute_text(&command, &mut super::Input::typed(&mut nobody), out);
        self.trying -= 1;
        let thrown = self.thrown.take();
        self.caught = caught;
        (self.detail, self.thrown, _) = before;
        if let Err(error @ (super::REFUSED | INTERRUPTED | super::memory::FULL)) = done {
            return Err(error);
        }
        if thrown
            .as_ref()
            .is_some_and(|thrown| thrown.error == Some(INTERRUPTED))
        {
            return Err(INTERRUPTED);
        }
        let about = Some(text_at(given, 2)?).filter(|_| given.len() > 2);
        let end = |wrong: Vec<u8>| {
            // Measured: the command comes last, or what the call says in its place.
            [&wrong[..], b": ", about.as_deref().unwrap_or(&command)].concat()
        };
        let front = about.as_deref().filter(|about| !about.is_empty());
        let Some(thrown) = thrown.filter(|_| done.is_err()) else {
            let wrong = [b"command did not fail: ", &command[..]].concat();
            return self.assert_failed(front, &wrong);
        };
        // Measured: the editor ends with status 1 for an error that is wanted, too.
        self.failed = true;
        // The text of an error has no name of a command in front.
        let said = match (thrown.error, place_in(&thrown.text, b":E", 0)) {
            (Some(_), Some(at)) => thrown.text[at + 1..].to_vec(),
            _ => thrown.text.clone(),
        };
        if let Some(missing) = wanted
            .iter()
            .find(|wanted| place_in(&said, wanted, 0).is_none())
        {
            let wrong = unequal(&Text(missing.clone()), &Text(said))?;
            return self.assert_failed(front, &end(wrong));
        }
        let row = number_at(given, 3, -1)?;
        let there = thrown.place.windows(7).rposition(|part| part == b", line ");
        let there = there.map_or(0, |at| super::value::number_of(&thrown.place[at + 7..]));
        if row >= 0 && row != there {
            return self.assert_failed(front, &end(unequal(&Number(row), &Number(there))?));
        }
        if let Some(context) = given.get(4) {
            let context = context.text()?;
            if place_in(&thrown.place, &context, 0).is_none() {
                let wrong = unequal(&Text(context), &Text(thrown.place))?;
                return self.assert_failed(front, &end(wrong));
            }
        }
        Ok(Number(0))
    }
    /// getscriptinfo(): the scripts that ran, or some of them.
    pub(crate) fn scripts_known(&mut self, given: &[Value]) -> Result<Value> {
        let (mut wanted, mut pattern) = (None, None);
        if let Some(Value::Dict(how)) = given.first() {
            let how = how.items.borrow();
            if let Some(number) = how.get(&b"sid"[..]) {
                let n = match number {
                    Number(n) => *n,
                    _ => 0,
                };
                if n <= 0 {
                    let what = number.text()?;
                    return Err(self.blame(&what, "E475: Invalid value for argument sid:"));
                }
                wanted = Some(n as usize);
            } else if let Some(name) = how.get(&b"name"[..]) {
                pattern = Some(name.text()?);
            }
        }
        let pattern = match pattern {
            Some(pattern) => Some(self.script_pattern(&pattern, false)?),
            None => None,
        };
        let mut found = Vec::new();
        for (at, name) in self.scripts.clone().into_iter().enumerate() {
            let number = at + 1;
            if wanted.is_some_and(|wanted| wanted != number) {
                continue;
            }
            if let Some(pattern) = &pattern {
                if pattern.find_text(&name, 0)?.is_none() {
                    continue;
                }
            }
            let mut items = BTreeMap::new();
            let mut put =
                |name: &str, value: Value| drop(items.insert(name.as_bytes().to_vec(), value));
            put("name", Text(super::names::absolute(&name)));
            put("sid", number.into());
            put("autoload", Value::Special(Special::False));
            put("sourced", Number(0));
            put("version", Number(1));
            if wanted.is_some() {
                put(
                    "variables",
                    Value::Dict(self.scope_of(b's', number)).deep_copy(false)?,
                );
                let own = format!("<SNR>{number}_");
                let functions = self.functions.values();
                let functions = functions.filter(|function| function.script == number);
                let mut names: Vec<_> = functions.map(|function| function.name.clone()).collect();
                names.sort_by_key(|name| (name.starts_with(own.as_bytes()), name.clone()));
                put("functions", super::builtin::texts_of(names));
            }
            found.push(items.into());
        }
        Ok(found.into())
    }
}

/// How two values differ. Of two dictionaries only the items that are not the same are shown.
fn unequal(wanted: &Value, got: &Value) -> Result<Vec<u8>> {
    let mut alike = 0;
    let (wanted, got) = match (wanted, got) {
        (Value::Dict(a), Value::Dict(b)) => {
            let (a, b) = (a.items.borrow(), b.items.borrow());
            let mut both = Vec::new();
            for (key, value) in &*a {
                if let Some(other) = b.get(key) {
                    if same(value, other, false)? {
                        both.push(key);
                    }
                }
            }
            alike = both.len();
            let rest = |all: &BTreeMap<Vec<u8>, Value>| -> Value {
                let left = all.iter().filter(|(key, _)| !both.contains(key));
                left.map(|(key, value)| (key.clone(), value.clone()))
                    .collect::<BTreeMap<_, _>>()
                    .into()
            };
            (rest(&a), rest(&b))
        }
        _ => (wanted.clone(), got.clone()),
    };
    let mut out = [
        &b"Expected "[..],
        &shown(&wanted)?,
        b" but got ",
        &shown(&got)?,
    ]
    .concat();
    if alike > 0 {
        let s = if alike == 1 { "" } else { "s" };
        out.extend(format!(" - {alike} equal item{s} omitted").bytes());
    }
    Ok(out)
}
fn out_of_range(given: &[Value]) -> Result<Option<Vec<u8>>> {
    let (least, most, value) = (&given[0], &given[1], &given[2]);
    let floats = given.iter().any(|value| matches!(value, Float(_)));
    let (inside, least, most) = if floats {
        let (a, b, x) = (least.float()?, most.float()?, value.float()?);
        (a <= x && x <= b, Float(a), Float(b))
    } else {
        let (a, b, n) = (least.number()?, most.number()?, value.number()?);
        ((a..=b).contains(&n), least.clone(), most.clone())
    };
    let parts = [&least, &most, value].map(|value| shown(value));
    let [least, most, value] = parts;
    let text = [
        &b"Expected range "[..],
        &least?,
        b" - ",
        &most?,
        b", but got ",
        &value?,
    ]
    .concat();
    Ok((!inside).then_some(text))
}
/// Where two files start to differ, if they do.
fn difference(a: &[u8], b: &[u8]) -> Option<Vec<u8>> {
    let at = a.iter().zip(b).position(|(a, b)| a != b);
    let Some(at) = at else {
        return match a.len().cmp(&b.len()) {
            std::cmp::Ordering::Less => Some(b"first file is shorter".to_vec()),
            std::cmp::Ordering::Greater => Some(b"second file is shorter".to_vec()),
            std::cmp::Ordering::Equal => None,
        };
    };
    let row = 1 + a[..at].iter().filter(|b| **b == b'\n').count();
    let start = a[..at]
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |at| at + 1);
    let mut text = format!("difference at byte {at}, line {row}").into_bytes();
    let part = |all: &[u8]| all[start..=at].to_vec();
    text.extend([b" after \"", &part(a)[..], b"\" vs \"", &part(b), b"\""].concat());
    Some(text)
}
