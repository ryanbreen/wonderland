//! The functions of the script language that have to do with the text, the files, the windows,
//! and the user: Vim's reference manual, builtin.txt. Those that only look at what they are
//! given are in texts.rs.
use super::{
    buffer::{RegisterShape, Text as Line},
    columns::Columns,
    expression::{is_name, own_script},
    files::expanded,
    folders::Folder,
    functions::{FEW, MANY, UNKNOWN},
    known::{has, is_known, known, Reach},
    locks::Changes,
    maps::WindowCommand,
    more,
    pattern::Found,
    script::THROWN,
    texts::{self, cells_alone, number_at, text_at, Order},
    value::{counted, fits, Change, Held, List, Still, Value},
    vim9::is_alone,
    Coming, Editor, Input, Result,
};
use bu_bytes::ByteSlice;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    rc::Rc,
};
use Value::{Number, Text};

/// How many arguments call() can give a function.
const MOST_ARGUMENTS: usize = 20;
const INVALID: &str = "E474: Invalid argument";
const NO_ORDER: &str = "E702: Sort compare function failed";

const NOTHING_TO_REDUCE: &str = "E998: Reduce of an empty %s with no initial value";
const EACH_KIND: &str = "E1250: Argument of %s must be a List, String, Dictionary or Blob";

/// The characters of a text, each one with those on top of it.
pub(crate) fn characters(text: &[u8]) -> Vec<Vec<u8>> {
    let starts = texts::starts(text, true);
    starts
        .windows(2)
        .map(|ends| text[ends[0]..ends[1]].to_vec())
        .collect()
}
/// A list of texts.
pub(crate) fn texts_of(items: impl IntoIterator<Item = Vec<u8>>) -> Value {
    let mut size = 0;
    let texts = items
        .into_iter()
        .inspect(|text| size += text.len())
        .map(Text);
    let texts: Vec<_> = texts.collect();
    crate::memory::takes(size);
    texts.into()
}
/// Whether a text is no name of a line, where Vim9 script minds.
fn is_no_line(text: &[u8]) -> bool {
    super::value::is_plain()
        && !matches!(text, b"." | b"$" | b"v" | b"w0" | b"w$" | [b'\'', _])
        && !text.first().is_some_and(u8::is_ascii_digit)
}
pub(crate) fn number(n: usize) -> Value {
    n.into()
}
pub(crate) fn numbers(items: &[usize]) -> Value {
    items.iter().map(|&n| number(n)).collect::<Vec<_>>().into()
}
pub(crate) fn path_of(name: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(name))
}
/// The lines that a value makes in the buffer.
fn lines_laid(value: &Value) -> Result<Vec<Line>> {
    let Value::List(list) = value else {
        return Ok(vec![one_line(value.laid()?)]);
    };
    // Each has the bytes of them all, as the lines of a file do.
    let items = list.items.borrow();
    let mut all = Vec::new();
    for item in items.iter() {
        let from = all.len();
        match item {
            Text(text) => all.extend_from_slice(text),
            item => all.extend(item.laid()?),
        }
        if bu_bytes::find_byte(&all[from..], b'\n').is_some() {
            for byte in all[from..].iter_mut().filter(|byte| **byte == b'\n') {
                *byte = 0;
            }
        }
        all.push(b'\n');
    }
    crate::memory::takes(all.len());
    let mut lines = Vec::with_capacity(items.len());
    lines.extend(Line::lines(all));
    Ok(lines)
}
/// The lines of something that is a text or a list of texts.
fn lines_in(value: &Value) -> Result<Vec<Vec<u8>>> {
    match value {
        Value::List(list) => list.items.borrow().iter().map(Value::text).collect(),
        value => Ok(vec![value.text()?]),
    }
}
/// The value that a line has for a script. Vim's reference manual, NL-used-for-Nul: a zero byte
/// in it is a newline there.
pub(crate) fn of_line(line: &[u8]) -> Vec<u8> {
    let byte = |&b: &u8| if b == 0 { b'\n' } else { b };
    line.iter().map(byte).collect()
}
/// A text of a script goes into one line, wherever that is, in the buffer or in a register.
/// Vim shows its newlines as those of a file's byte 0.
pub(crate) fn one_line(text: Vec<u8>) -> Line {
    let text = match text.contains(&b'\n') {
        true => text
            .iter()
            .map(|&b| if b == b'\n' { 0 } else { b })
            .collect(),
        false => text,
    };
    Line::from(text)
}

/// Items of a list that filter() takes out all at once, also where it ends with an error.
struct Gap<'a> {
    list: &'a super::value::List,
    /// How many items in front of `at` stay, if some do not.
    kept: Option<usize>,
    at: usize,
}
impl Drop for Gap<'_> {
    fn drop(&mut self) {
        if let Some(kept) = self.kept {
            let mut items = self.list.items.borrow_mut();
            let end = self.at.min(items.len());
            let gone: Vec<Value> = items.drain(kept.min(end)..end).collect();
            drop(items);
            drop(gone);
        }
    }
}

impl Editor {
    /// Call a function that Vim has. What it prints goes to `out`.
    pub(crate) fn builtin(
        &mut self,
        name: &[u8],
        given: Vec<Value>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        match known(name) {
            Some(known) => self.builtin_known(known, given, out),
            None => Err(self.blame(name, UNKNOWN)),
        }
    }
    /// The same for one that was found before.
    pub(crate) fn builtin_known(
        &mut self,
        &(name, least, most, kinds, changes, reach): &'static super::known::Known,
        given: Vec<Value>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let name = name.as_bytes();
        if given.len() < least {
            return Err(self.blame(name, FEW));
        }
        if given.len() > most {
            return Err(self.blame(name, MANY));
        }
        self.may(changes)?;
        if reach == Reach::Beyond {
            self.trusted()?;
        }
        super::known::check(name, kinds, &given).map_err(|error| self.blame_call(name, error))?;
        let by_pattern = name == b"split" && texts::splits_by_pattern(&given)?;
        if !by_pattern {
            if let Some(value) = texts::call(name, &given) {
                return value.map_err(|error| self.blame_call(name, error));
            }
        }
        for run in [
            Self::on_values,
            Self::on_patterns,
            Self::on_windowing,
            Self::on_lists,
            Self::on_signs,
            Self::on_popups,
            Self::on_events,
            Self::on_tag_stack,
            Self::on_further,
            Self::on_listeners,
            Self::on_properties,
            Self::on_spelling,
            Self::on_comparing,
            Self::on_editing,
            Self::on_text,
            Self::on_files,
            Self::on_windows,
            Self::on_histories,
            Self::on_looks,
            Self::on_fuzzy,
            Self::on_user,
            Self::on_assertions,
            Self::on_digraphs,
            Self::on_timing,
            Self::on_jobs,
            Self::on_terminals,
            Self::on_prompts,
            Self::on_completing,
        ] {
            let done = run(self, name, &given, out);
            if let Some(value) = done.map_err(|error| self.blame_call(name, error))? {
                return Ok(value);
            }
        }
        Err(self.blame(name, UNKNOWN))
    }
    /// Say what an error of a function is about, where Vim does.
    fn blame_call(&mut self, name: &[u8], error: &'static str) -> &'static str {
        match (texts::what_about(), error) {
            (Some(about), _) => self.detail = about,
            (None, super::value::FIXED | super::value::CONSTANT) if self.detail.is_empty() => {
                self.detail = [name, b"() argument"].concat();
            }
            _ => {}
        }
        error
    }

    /// Those that run expressions or other functions.
    fn on_values(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        Ok(Some(match name {
            b"call" => {
                let Value::List(list) = &given[1] else {
                    return Err(texts::LIST);
                };
                let args = list.items.borrow().clone();
                if args.len() > MOST_ARGUMENTS {
                    return Err("E699: Too many arguments");
                }
                match (&given[0], given.get(2)) {
                    (value, None) => self.call_value(value, args, out)?,
                    (value, Some(Value::Dict(own))) => {
                        let Value::Function(callee) = self.callee(&[value.clone()], false, out)?
                        else {
                            return Ok(None);
                        };
                        self.call(&callee, args, Some(own.clone()), out)?
                    }
                    _ => return Ok(None),
                }
            }
            b"get" => {
                // Vim's reference manual, get(): how many arguments a function takes.
                let Value::Function(callee) = &given[0] else {
                    return Ok(None);
                };
                let function = match &callee.function {
                    Some(function) => Some(function.clone()),
                    None => self.find_function(&callee.name, out)?,
                };
                let (least, most, more) = match (&function, known(&callee.name)) {
                    (Some(function), _) => {
                        let needed = function.params.iter().filter(|param| param.usual.is_none());
                        (needed.count(), function.params.len(), function.more)
                    }
                    (None, Some(&(_, least, most, ..))) => (least, most, false),
                    _ => (0, 0, true),
                };
                let bound = callee.given.len();
                let (least, most) = (least.saturating_sub(bound), most.saturating_sub(bound));
                let items = [
                    ("required", number(least)),
                    ("optional", number(most - least)),
                    ("varargs", Value::from_truth(more)),
                ];
                let items = items
                    .into_iter()
                    .map(|(name, n)| (name.as_bytes().to_vec(), n));
                items.collect::<BTreeMap<_, _>>().into()
            }
            b"function" | b"funcref" => self.callee(given, name == b"funcref", out)?,
            b"eval" => {
                let text = given[0].text()?;
                let (value, rest) = self.evaluate(&text, false, out)?;
                if !super::expression::after_blanks(rest).is_empty() {
                    self.detail = rest.to_vec();
                    return Err("E488: Trailing characters: %s");
                }
                value
            }
            b"execute" => Text(self.said_by(given, out)?),
            b"map" | b"mapnew" | b"filter" | b"foreach" => self.each_item(name, given, out)?,
            b"indexof" => {
                let item = |at: usize| match &given[0] {
                    Value::List(list) => list.items.borrow().get(at).cloned(),
                    Value::Blob(bytes) => bytes.items.borrow().get(at).map(|&b| number(b.into())),
                    _ => None,
                };
                let length = match &given[0] {
                    Value::List(list) => list.items.borrow().len(),
                    Value::Blob(bytes) => bytes.items.borrow().len(),
                    _ => 0,
                };
                let mut start = 0;
                if let Some(Value::Dict(how)) = given.get(2) {
                    if let Some(from) = how.items.borrow().get(&b"startidx"[..]) {
                        start = from.number()?;
                    }
                }
                let start = counted(start, length);
                if start < 0 {
                    return Ok(Some(Number(-1)));
                }
                let mut at = start as usize;
                loop {
                    let Some(item) = item(at) else {
                        break Value::Number(-1);
                    };
                    self.checkpoint()?;
                    let found = self.on_item(&given[1], number(at), item, false, out)?;
                    if found.is_true()? {
                        break number(at);
                    }
                    at += 1;
                }
            }
            b"reduce" => {
                let mut _held = None;
                let (items, kind) = match &given[0] {
                    Value::List(list) => {
                        // Measured: while the function runs, nothing of the list can change.
                        _held = Some(Held::new(&**list, true));
                        (list.items.borrow().clone(), "List")
                    }
                    Value::Blob(_) if !matches!(given.get(2), None | Some(Number(_))) => {
                        return Err("E1210: Number required for argument 3");
                    }
                    Value::Blob(bytes) => {
                        let bytes = bytes.items.borrow();
                        (bytes.iter().map(|&b| number(b.into())).collect(), "Blob")
                    }
                    Text(_) if !matches!(given.get(2), None | Some(Text(_))) => {
                        return Err("E1174: String required for argument 3");
                    }
                    Text(text) => (characters(text).into_iter().map(Text).collect(), "String"),
                    _ => return Err("E1098: String, List or Blob required"),
                };
                let mut items = items.into_iter();
                let mut value = match given.get(2) {
                    Some(value) => value.clone(),
                    None => items
                        .next()
                        .ok_or_else(|| texts::about(kind, NOTHING_TO_REDUCE))?,
                };
                for item in items {
                    self.checkpoint()?;
                    value = self.call_value(&given[1], vec![value, item], out)?;
                }
                value
            }
            b"sort" | b"uniq" => {
                let Value::List(list) = &given[0] else {
                    return Ok(None);
                };
                self.order(name == b"sort", list, given, out)?;
                given[0].clone()
            }
            _ => return Ok(None),
        }))
    }
    /// What some commands say: Vim's reference manual, execute().
    pub(crate) fn said_by(&mut self, given: &[Value], out: &mut dyn Write) -> Result<Vec<u8>> {
        let how = if given.len() > 1 {
            given[1].text()?
        } else {
            b"silent".to_vec()
        };
        let list = matches!(given[0], Value::List(_));
        // Measured: under :silent! only the answer has what is wrong in there.
        let deaf = self.muted.is_some_and(|tries| self.trying <= tries);
        let passes = |error| {
            let ends = [
                THROWN,
                super::REFUSED,
                super::interrupt::INTERRUPTED,
                super::memory::FULL,
            ];
            deaf && !ends.contains(&error)
        };
        let text = match lines_in(&given[0]) {
            Err(error) if list && passes(error) => return Ok(Vec::new()),
            lines => lines?.join(&b'\n'),
        };
        self.say_pending(out)?;
        let mut said = Vec::new();
        let mut nobody = io::empty();
        let note = self.take_note();
        let (muted, unheard) = (self.muted, self.unheard);
        self.unheard = how == b"silent!";
        if how == b"silent!" {
            self.muted = Some(self.trying);
        }
        let captures = std::mem::replace(&mut self.capturing, true);
        let echoes_on = self.echoes_on.take();
        let redirect = self.redirect.take();
        let input = &mut Input::typed(&mut nobody);
        let result = match list {
            // Measured: a list is a script, whose next lines run after one that is wrong.
            true => self.run_items(&text, input, &mut said),
            false => self.execute_text(&text, input, &mut said),
        };
        // Measured: an error that nothing catches is one of the things that they say.
        let result = match result {
            Err(error) if self.trying == 0 && error != THROWN && self.muted.is_none() => {
                self.report(error, &mut said)
            }
            Err(error) if passes(error) => self.pass_over(error, &mut said),
            result => result,
        };
        let _ = self.say_pending(&mut said);
        let mut told = self.take_note().into_bytes();
        if !told.is_empty() {
            told.push(b'\n');
            said.extend(told);
        }
        (self.muted, self.note, self.capturing) = (muted, note, captures);
        self.unheard = unheard;
        let goes_on = std::mem::replace(&mut self.echoes_on, echoes_on) == Some(true);
        self.redirect = redirect;
        if how != b"silent!" || result == Err(THROWN) {
            result?;
        }
        if said.is_empty() {
            return Ok(said);
        }
        // Each message starts a line there, but for one that goes on with the line before it.
        said.pop();
        if how.is_empty() {
            out.write_all(&said).map_err(|_| super::WRITE)?;
        }
        if !goes_on {
            said.insert(0, b'\n');
        }
        Ok(said)
    }
    /// Call a function with an item and its key, or work an expression with v:key and v:val out.
    pub(crate) fn on_item(
        &mut self,
        how: &Value,
        key: Value,
        value: Value,
        commands: bool,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let text = match how {
            Value::Function(_) => return self.call_value(how, vec![key, value], out),
            Text(text) => text,
            how => &how.text()?,
        };
        let mut put = |name: &[u8], value| self.own_variables.insert(name.to_vec(), value);
        let before = (put(b"key", key), put(b"val", value));
        let result = match commands {
            true => {
                let (mut nobody, text) = (io::empty(), text.to_vec());
                let input = &mut Input::typed(&mut nobody);
                self.execute_text(&text, input, out).map(|()| Number(0))
            }
            false => self.whole_value(text, out),
        };
        for (name, value) in [(&b"key"[..], before.0), (b"val", before.1)] {
            match value {
                Some(value) => self.own_variables.insert(name.to_vec(), value),
                None => self.own_variables.remove(name),
            };
        }
        result
    }
    /// map(), mapnew(), filter(), and foreach().
    fn each_item(&mut self, name: &[u8], given: &[Value], out: &mut dyn Write) -> Result<Value> {
        let whole = match name {
            b"mapnew" => given[0].copy(),
            _ => given[0].clone(),
        };
        let keeps = name == b"filter";
        let item = self.nine.maps.take();
        // Measured: also what mapnew() makes a copy of has to stay.
        let _held = match &given[0] {
            Value::List(list) if name == b"mapnew" => Some(Held::new(&**list, false)),
            Value::Dict(dict) if name == b"mapnew" => Some(Held::new(&**dict, false)),
            _ => None,
        };
        let how = match &given[1] {
            how @ Value::Function(_) => how.clone(),
            text => Text(text.text()?),
        };
        let mut run = |editor: &mut Self, key: Value, value: Value| -> Result<Value> {
            // Vim's reference manual, foreach(): a text is a command there.
            editor.on_item(&how, key, value, name == b"foreach", out)
        };
        match &whole {
            Value::List(list) => {
                let allowed = match name {
                    b"filter" => list.allows(Change::Items),
                    // The others change no item, or ask for each one.
                    _ => Ok(()),
                };
                if let Err(error) = allowed {
                    return Err(self.blame(&[name, b"() argument"].concat(), error));
                }
                // Measured: no item can come or go while the function runs. :unlockvar in it
                // changes that, so that the item is looked for again each time.
                let _held = Held::new(&**list, false);
                let mut at = 0;
                let mut key = 0;
                // Where nobody can look at the list meanwhile, the items that stay move once:
                // up to here are those, and then comes what goes at the end.
                let mut gap = Gap {
                    list,
                    kept: None,
                    at,
                };
                let mut alone = None;
                loop {
                    gap.at = at;
                    let old = list.items.borrow().get(at).cloned();
                    let Some(old) = old else { break };
                    self.checkpoint()?;
                    if name == b"map" {
                        let may = list.allows(Change::At(at));
                        may.map_err(|error| self.blame(b"map() argument", error))?;
                    }
                    let made = run(self, number(key), old)?;
                    key += 1;
                    match name {
                        b"foreach" => at += 1,
                        _ if !keeps => {
                            self.may_map(item.as_ref(), &made)?;
                            list.takes([&made]);
                            let old = list
                                .items
                                .borrow_mut()
                                .get_mut(at)
                                .map(|item| std::mem::replace(item, made));
                            drop(old);
                            at += 1;
                        }
                        _ if made.is_true()? => {
                            if let Some(kept) = &mut gap.kept {
                                list.items.borrow_mut().swap(*kept, at);
                                *kept += 1;
                            }
                            at += 1;
                        }
                        // The list is that of `given` and of `whole`.
                        _ if *alone.get_or_insert_with(|| is_alone(list, 2, &how)) => {
                            list.moved(*gap.kept.get_or_insert(at), 1, 0);
                            at += 1;
                        }
                        _ if at < list.items.borrow().len() => {
                            list.moved(at, 1, 0);
                            let gone = list.items.borrow_mut().remove(at);
                            drop(gone);
                        }
                        _ => {}
                    }
                }
            }
            Value::Dict(dict) => {
                let allowed = match name {
                    b"filter" => dict.allows(Change::Items),
                    _ => Ok(()),
                };
                if let Err(error) = allowed {
                    return Err(self.blame(&[name, b"() argument"].concat(), error));
                }
                let _held = Held::new(&**dict, false);
                let keys: Vec<_> = dict.items.borrow().keys().cloned().collect();
                for key in keys {
                    self.checkpoint()?;
                    // Measured: a value that the function changed counts as it is now.
                    let old = dict.items.borrow().get(&key).cloned();
                    let Some(old) = old else { continue };
                    if name == b"map" {
                        let may = dict.allows(Change::Key(&key));
                        may.map_err(|error| self.blame(b"map() argument", error))?;
                    }
                    let made = run(self, Text(key.clone()), old)?;
                    let old = match name {
                        b"foreach" => None,
                        _ if !keeps => {
                            self.may_map(item.as_ref(), &made)?;
                            dict.takes([&made]);
                            dict.items.borrow_mut().insert(key, made)
                        }
                        _ if made.is_true()? => None,
                        _ => {
                            dict.loosen(&key);
                            dict.items.borrow_mut().remove(&key)
                        }
                    };
                    drop(old);
                }
            }
            Value::Blob(bytes) => {
                if name == b"filter" {
                    bytes.allows(Change::Items)?;
                }
                let _held = Held::new(&**bytes, false);
                let (mut at, mut key) = (0, 0);
                loop {
                    let Some(byte) = bytes.items.borrow().get(at).copied() else {
                        break;
                    };
                    self.checkpoint()?;
                    let made = run(self, number(key), number(byte.into()))?;
                    key += 1;
                    let length = bytes.items.borrow().len();
                    match (name, made) {
                        (b"foreach", _) => {}
                        (b"filter", made) if made.is_true()? => {}
                        (b"filter", _) if at < length => {
                            bytes.items.borrow_mut().remove(at);
                            continue;
                        }
                        // Measured: only the lowest eight bits of a number count.
                        (_, made @ (Number(_) | Value::Special(_))) if at < length => {
                            // Measured: one that stays the same is not written, though the
                            // function may have put another one there.
                            let made = made.number()? as u8;
                            if made != byte {
                                bytes.items.borrow_mut()[at] = made;
                            }
                        }
                        (b"map" | b"mapnew", _) => return Err(super::value::NO_BLOBS),
                        _ => {}
                    }
                    at += 1;
                }
            }
            Text(text) => {
                let mut all = Vec::new();
                for (key, part) in characters(text).into_iter().enumerate() {
                    self.checkpoint()?;
                    let made = run(self, number(key), Text(part.clone()))?;
                    if name == b"foreach" {
                        continue;
                    }
                    match keeps {
                        true if made.is_true()? => all.extend(part),
                        true => {}
                        false => match made {
                            Text(made) => all.extend(made),
                            _ => return Err("E928: String required"),
                        },
                    }
                }
                if name != b"foreach" {
                    return Ok(Text(all));
                }
            }
            _ => return Err(texts::about([name, b"()"].concat(), EACH_KIND)),
        }
        Ok(whole)
    }
    /// sort() and uniq(). Each item keeps its place among equal ones.
    fn order(
        &mut self,
        sorts: bool,
        list: &Rc<List>,
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<()> {
        if let Err(error) = list.allows(Change::Items) {
            let name: &[u8] = if sorts {
                b"sort() argument"
            } else {
                b"uniq() argument"
            };
            return Err(self.blame(name, error));
        }
        let how = match given.get(1) {
            None => Some(Order::Text { any_case: false }),
            Some(Value::Function(_)) => None,
            Some(Number(0)) => Some(Order::Text { any_case: false }),
            Some(Number(1)) => Some(Order::Text { any_case: true }),
            Some(Number(_)) => return Err(INVALID),
            Some(how) => match &how.text()?[..] {
                b"l" => Some(Order::Locale(self.collation())),
                how => Order::named(how),
            },
        };
        if list.items.borrow().len() < 2 {
            return Ok(());
        }
        let own = match given.get(2) {
            Some(Value::Dict(own)) => Some(own.clone()),
            _ => None,
        };
        let callee = match (&how, given.get(1)) {
            (None, Some(value)) => match self.callee(&[value.clone()], false, out) {
                Ok(Value::Function(callee)) => Some(callee),
                // Measured: that it is not there is said as if it were called.
                Err(_) => {
                    let name = value.text()?;
                    return Err(self.blame(&name, UNKNOWN));
                }
                _ => None,
            },
            _ => None,
        };
        let mut compare = |editor: &mut Self, a: &Value, b: &Value| -> Result<i64> {
            editor.checkpoint()?;
            match (&how, &callee) {
                (Some(order), _) => order.of(a, b).map(|order| order as i64),
                (_, Some(callee)) => {
                    let given = vec![a.clone(), b.clone()];
                    editor.call(callee, given, own.clone(), out)?.number()
                }
                _ => Err(NO_ORDER),
            }
        };
        // What the function changes about the list is an error, and nothing of it gets lost.
        let still = Still::new(list);
        let items = list.items.borrow().clone();
        // The places that the items have now, in their new order.
        let mut places: Vec<usize> = (0..items.len()).collect();
        if !sorts {
            let mut kept: Vec<usize> = Vec::new();
            for at in places {
                match kept.last() {
                    Some(&last) if compare(self, &items[last], &items[at])? == 0 => {}
                    _ => kept.push(at),
                }
            }
            places = kept;
        } else {
            // Merge longer and longer runs, because a function that somebody wrote can say
            // anything.
            let mut width = 1;
            while width < places.len() {
                let mut merged = Vec::with_capacity(places.len());
                for pair in places.chunks(2 * width) {
                    let (mut a, mut b) = pair.split_at(width.min(pair.len()));
                    while let (Some((&x, more)), Some((&y, others))) =
                        (a.split_first(), b.split_first())
                    {
                        if compare(self, &items[x], &items[y])? <= 0 {
                            merged.push(x);
                            a = more;
                        } else {
                            merged.push(y);
                            b = others;
                        }
                    }
                    merged.extend_from_slice(a);
                    merged.extend_from_slice(b);
                }
                places = merged;
                width *= 2;
            }
        }
        drop(still);
        let mut items: Vec<_> = items.into_iter().map(Some).collect();
        let new = places.iter().filter_map(|&at| items[at].take()).collect();
        let old = std::mem::replace(&mut *list.items.borrow_mut(), new);
        drop(old);
        list.reordered(&places.into_iter().map(Some).collect::<Vec<_>>());
        Ok(())
    }

    /// Those with a pattern and a text.
    fn on_patterns(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let any_case = self.flag("ignorecase");
        Ok(Some(match name {
            b"substitute" => {
                let (text, pattern) = (given[0].text()?, given[1].text()?);
                let all = given[3].text()?.contains(&b'g');
                Text(self.replaced(&text, &pattern, &given[2], all, out)?)
            }
            b"split" => {
                let text = given[0].text()?;
                let pattern = match text_at(given, 1)? {
                    pattern if pattern.is_empty() => b"[\\x01- ]\\+".to_vec(),
                    pattern => pattern,
                };
                let keeps = number_at(given, 2, 0)? != 0;
                // Measured: 'ignorecase' does not count here.
                let pattern = self.script_pattern(&pattern, false)?;
                let (mut items, mut start, mut from) = (Vec::new(), 0, 0);
                while from <= text.len() {
                    // Measured: what is left is a text of its own, which has a start for ^.
                    let Some(found) = pattern.find_text(&text[start..], from - start)? else {
                        break;
                    };
                    let (first, last) = (start + found.from().col, start + found.to().col);
                    if first == last && first == start {
                        // One of no width parts the characters. Measured: with the empty items
                        // there is one at each place where it is.
                        if from >= text.len() {
                            break;
                        }
                        if keeps {
                            items.push(Text(Vec::new()));
                        }
                        from += texts::starts(&text[from..], true)[1];
                        continue;
                    }
                    if keeps || first > start || !items.is_empty() && last > first {
                        items.push(Text(text[start..first].to_vec()));
                    }
                    (start, from) = (last, last.max(from));
                }
                if keeps || start < text.len() {
                    items.push(Text(text[start..].to_vec()));
                }
                items.into()
            }
            b"match" | b"matchend" | b"matchlist" | b"matchstr" | b"matchstrpos" => {
                let pattern = given[1].text()?;
                let pattern = self.script_pattern(&pattern, any_case)?;
                let start = number_at(given, 2, 0)?;
                let mut count = number_at(given, 3, 1)?.max(1);
                let (mut at, mut text, mut found) = (-1, Vec::new(), None);
                if let Value::List(list) = &given[0] {
                    let items = list.items.borrow();
                    let start = counted(start, items.len()).max(0) as usize;
                    for (i, item) in items.iter().enumerate().skip(start) {
                        self.checkpoint()?;
                        let item = match item {
                            Text(text) => text.clone(),
                            item => item.echoed()?,
                        };
                        if let Some(there) = pattern.find_text(&item, 0)? {
                            count -= 1;
                            if count == 0 {
                                (at, text, found) = (i as i64, item, Some(there));
                                break;
                            }
                        }
                    }
                } else {
                    text = given[0].text()?;
                    let mut from = start.max(0) as usize;
                    // Without a count the text starts there, for ^ too.
                    let cut = if given.len() < 4 {
                        from.min(text.len())
                    } else {
                        0
                    };
                    let past = from > text.len();
                    if cut > 0 {
                        text.drain(..cut);
                        from = 0;
                    }
                    while !past && from <= text.len() {
                        self.checkpoint()?;
                        let Some(there) = pattern.find_text(&text, from)? else {
                            break;
                        };
                        count -= 1;
                        if count == 0 {
                            found = Some(there);
                            break;
                        }
                        let began = there.from().col;
                        from = began + text[began..].units().next().map_or(1, |unit| unit.width());
                    }
                    at = cut as i64;
                }
                let of_list = matches!(given[0], Value::List(_));
                let part = |found: &Found, group: usize| {
                    let span = found.groups[group];
                    span.map_or(Vec::new(), |(from, to)| text[from.col..to.col].to_vec())
                };
                match (name, &found) {
                    (b"match" | b"matchend", None) => Number(-1),
                    (b"match" | b"matchend", Some(_)) if of_list => Number(at),
                    (b"match", Some(found)) => Number(at + found.from().col as i64),
                    (b"matchend", Some(found)) => Number(at + found.to().col as i64),
                    (b"matchstr", _) => Text(found.map_or(Vec::new(), |found| part(&found, 0))),
                    (b"matchlist", None) => Vec::new().into(),
                    (b"matchlist", Some(found)) => {
                        texts_of((0..10).map(|group| part(found, group)))
                    }
                    (_, found) => {
                        let add = if of_list { 0 } else { at };
                        let (text, from, to) = match found {
                            Some(found) => (
                                part(found, 0),
                                add + found.from().col as i64,
                                add + found.to().col as i64,
                            ),
                            None => (Vec::new(), -1, -1),
                        };
                        let mut items = vec![Text(text), Number(from), Number(to)];
                        if of_list {
                            items.insert(1, Number(at));
                        }
                        items.into()
                    }
                }
            }
            b"matchstrlist" => {
                let Value::List(list) = &given[0] else {
                    return Ok(None);
                };
                let (pattern, groups) = (given[1].text()?, wants_groups(given.get(2))?);
                let pattern = self.script_pattern(&pattern, any_case)?;
                let mut found = Vec::new();
                for (at, item) in list.items.borrow().iter().enumerate() {
                    if let Text(text) = item {
                        self.all_matches(&pattern, text, ("idx", at), groups, &mut found)?;
                    }
                }
                found.into()
            }
            b"matchbufline" => {
                let Some(file) = self.buffer_named(&given[0])? else {
                    let name = given[0].text()?;
                    return Err(self.blame(&name, "E94: No matching buffer for %s"));
                };
                let (pattern, groups) = (given[1].text()?, wants_groups(given.get(4))?);
                let pattern = self.script_pattern(&pattern, any_case)?;
                let look = |editor: &mut Self| -> Result<Vec<Value>> {
                    let first = editor.row_there(&given[2])?;
                    if first == 0 {
                        return Err("E475: Invalid value for argument lnum");
                    }
                    let last = editor.row_there(&given[3])?;
                    if last < first {
                        return Err("E475: Invalid value for argument end_lnum");
                    }
                    let mut found = Vec::new();
                    for row in first..=last.min(editor.buffer.len()) {
                        let line = editor.buffer.line(row).unwrap_or_default().to_vec();
                        editor.all_matches(&pattern, &line, ("lnum", row), groups, &mut found)?;
                    }
                    Ok(found)
                };
                match file == self.number {
                    true => look(self)?.into(),
                    false => self.within(file, look).unwrap_or(Ok(Vec::new()))?.into(),
                }
            }
            b"submatch" => {
                let group = usize::try_from(given[0].number()?).unwrap_or(10);
                let text = self.groups.get(group).cloned().unwrap_or_default();
                match number_at(given, 1, 0)? {
                    0 => Text(text),
                    _ => texts_of(text.split(|&b| b == b'\n').map(<[u8]>::to_vec)),
                }
            }
            _ => return Ok(None),
        }))
    }
    /// All matches in a text, as matchstrlist() and matchbufline() have them.
    fn all_matches(
        &self,
        pattern: &super::Pattern,
        text: &[u8],
        place: (&str, usize),
        groups: bool,
        all: &mut Vec<Value>,
    ) -> Result<()> {
        let mut from = 0;
        while let Some(found) = pattern.find_text(text, from)? {
            self.checkpoint()?;
            let part = |group: usize| {
                let span = found.groups[group];
                Text(span.map_or(Vec::new(), |(from, to)| text[from.col..to.col].to_vec()))
            };
            let (first, last) = (found.from().col, found.to().col);
            let mut items = BTreeMap::new();
            items.insert(place.0.as_bytes().to_vec(), number(place.1));
            items.insert(b"byteidx".to_vec(), number(first));
            items.insert(b"text".to_vec(), part(0));
            if groups {
                let parts: Vec<_> = (1..10).map(part).collect();
                items.insert(b"submatches".to_vec(), parts.into());
            }
            all.push(items.into());
            // Measured: one that is empty is the last one.
            if first == last || last >= text.len() {
                break;
            }
            from = last;
        }
        Ok(())
    }
    /// substitute(), whose replacement can be an expression after \=, or a function.
    pub(crate) fn replaced(
        &mut self,
        text: &[u8],
        pattern: &[u8],
        with: &Value,
        all: bool,
        out: &mut dyn Write,
    ) -> Result<Vec<u8>> {
        let any_case = self.flag("ignorecase");
        let pattern = self.script_pattern(pattern, any_case)?;
        let plain = match with {
            Value::Function(_) => None,
            value => Some(value.text()?).filter(|text| !text.starts_with(b"\\=")),
        };
        if let Some(plain) = plain {
            return super::replace::Made::for_text(&plain).replace_in(&pattern, text, all);
        }
        let (mut made, mut copied) = (Vec::new(), 0);
        super::replace::each_match(&pattern, text, all, |found| {
            self.checkpoint()?;
            made.extend_from_slice(&text[copied..found.from().col]);
            let part = |span: &Option<(super::pattern::Place, super::pattern::Place)>| {
                span.map_or(Vec::new(), |(from, to)| text[from.col..to.col].to_vec())
            };
            let groups = found.groups.iter().map(part).collect();
            made.extend(self.made_by(with, groups, out)?);
            copied = found.to().col;
            fits(made.len())
        })?;
        made.extend_from_slice(&text[copied..]);
        Ok(made)
    }
    /// What an expression after \= or a function makes of a match.
    pub(crate) fn made_by(
        &mut self,
        with: &Value,
        groups: Vec<Vec<u8>>,
        out: &mut dyn Write,
    ) -> Result<Vec<u8>> {
        let before = std::mem::replace(&mut self.groups, groups);
        let value = match with {
            Value::Function(_) => {
                let groups = texts_of(self.groups.clone());
                self.call_value(with, vec![groups], out)
            }
            text => {
                let text = text.text()?;
                let expression = text.strip_prefix(b"\\=").unwrap_or(&text);
                self.whole_value(expression, out)
            }
        };
        self.groups = before;
        match with {
            Value::Function(_) => value?.text(),
            _ => value?.lines_laid(),
        }
    }

    /// How far a place that has a name is past its text: the option virtualedit.
    fn past(&self, what: &Value, place: (usize, usize)) -> usize {
        let names: [&[u8]; 4] = [b".", b"v", b"'<", b"'>"];
        let Text(text) = what else { return 0 };
        let at = names.iter().position(|name| *name == &text[..]);
        let known = at.and_then(|at| self.beyond.get(at));
        known
            .filter(|known| known.0 == place)
            .map_or(0, |known| known.1)
    }
    /// The place that line(), col(), and getpos() name, or None if there is no such place.
    pub(crate) fn place_named(&self, value: &Value) -> Result<Option<(usize, usize)>> {
        let rows = self.buffer.len().max(1);
        let here = (self.buffer.dot.max(1), self.cursor);
        if let Value::List(list) = value {
            let items = list.items.borrow();
            let row = items.first().map_or(Ok(0), Value::number)?;
            let row = usize::try_from(row)
                .ok()
                .filter(|row| (1..=rows).contains(row));
            let Some(row) = row else {
                return Ok(None);
            };
            let length = self.buffer.line(row).unwrap_or_default().len();
            let col = match items.get(1) {
                Some(Text(text)) if text == b"$" => length as i64 + 1,
                Some(col) => col.number()?,
                None => 0,
            };
            let col = usize::try_from(col.saturating_sub(1))
                .ok()
                .filter(|&col| col <= length);
            return Ok(col.map(|col| (row, col)));
        }
        let text = value.text()?;
        Ok(match &text[..] {
            b"." => Some(here),
            b"v" => Some(self.selected_from.unwrap_or(here)),
            b"$" => {
                let line = self.buffer.line(here.0).unwrap_or_default();
                Some((rows, line.len()))
            }
            b"w0" => self.layout().map(|layout| (layout.top, 0)),
            b"w$" => self.layout().map(|layout| (layout.bottom, 0)),
            [b'\'', mark] => self.buffer.marked(*mark).ok(),
            text => {
                let row = usize::try_from(super::value::number_of(text)).ok();
                row.filter(|row| (1..=rows).contains(row))
                    .map(|row| (row, 0))
            }
        })
    }
    /// The number of a line that an argument names, or 0.
    pub(crate) fn row_named(&self, value: &Value) -> Result<usize> {
        match value {
            Text(text) => match self.place_named(value)? {
                Some((row, _)) => Ok(row),
                None if is_no_line(text) => super::value::wrong(super::value::NO_LINE, text),
                None => Ok(0),
            },
            value => Ok(usize::try_from(value.number()?).unwrap_or(0)),
        }
    }
    /// The same in a file that need not be the current one, where only $ stands for a line.
    fn row_there(&self, value: &Value) -> Result<usize> {
        let row = match value {
            Text(text) if text == b"$" => return Ok(self.buffer.rows().max(1)),
            value => value.number()?,
        };
        Ok(usize::try_from(row).unwrap_or(0))
    }
    /// Go to a place, and keep a command from another one.
    pub(crate) fn stand_at(&mut self, row: usize, col: usize) {
        self.buffer.focus(row);
        let line = self.buffer.line(self.buffer.dot).unwrap_or_default();
        let mut words = self.value("virtualedit").split(|&b| b == b',');
        let past = words.any(|word| word == b"onemore");
        let selects = self.mode.starts_with(['v', 'V', '\x16', 's', 'S', '\x13'])
            && self.value("selection") != b"old";
        let last = match past || selects || self.mode.starts_with(['i', 'R']) {
            true => line.len(),
            false => line.len() - line.units().next_back().map_or(0, |unit| unit.width()),
        };
        let mut col = col.min(last);
        while !line.is_boundary(col) {
            col -= 1;
        }
        (self.cursor, self.typed) = (col, true);
        self.went = None;
    }
    /// Change the text, and leave the cursor in its line.
    pub(crate) fn change(&mut self, at: usize, remove: usize, lines: Vec<Line>) -> Result<()> {
        self.modifiable()?;
        let (dot, col) = (self.buffer.dot.max(1), self.cursor);
        let id = self.buffer.line_id(dot);
        let near = match at < dot {
            true => (dot + lines.len()).saturating_sub(remove),
            false => dot,
        };
        self.buffer.replace_each(at, remove, lines);
        let there = id.and_then(|id| self.buffer.position_near(id, near));
        self.stand_at(there.unwrap_or(dot), col);
        Ok(())
    }
    fn is_blank(&self, row: usize) -> bool {
        let line = self.buffer.line(row).unwrap_or_default();
        line.trim_ascii().is_empty()
    }
    /// Those with the lines of the text and places in it.
    pub(crate) fn on_text(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let columns = Columns {
            tabstop: self.stops(),
            list: false,
        };
        Ok(Some(match name {
            b"getline" => {
                let row = self.row_named(&given[0])?;
                let line = |row| of_line(self.buffer.line(row).unwrap_or_default());
                if matches!((&given[0], given.get(1)), (Number(..0), Some(_))) {
                    // Measured: 0 is the first line, and one below that has none.
                    return Ok(Some(Vec::new().into()));
                }
                match given.get(1) {
                    None => Text(line(row)),
                    Some(last) => {
                        let last = self.row_named(last)?.min(self.buffer.len().max(1));
                        texts_of((row.max(1)..=last).map(line))
                    }
                }
            }
            b"getbufline" => {
                let Some(file) = self.buffer_named(&given[0])? else {
                    return Ok(Some(Vec::new().into()));
                };
                let lines = |editor: &mut Self| -> Result<Vec<Value>> {
                    let first = editor.row_there(&given[1])?;
                    let last = given
                        .get(2)
                        .map_or(Ok(first), |last| editor.row_there(last))?;
                    let rows = first.max(1)..=last.min(editor.buffer.rows().max(1));
                    Ok(rows
                        .map(|row| Text(of_line(editor.buffer.line(row).unwrap_or_default())))
                        .collect())
                };
                match file == self.number {
                    true => lines(self)?.into(),
                    false => self.within(file, lines).unwrap_or(Ok(Vec::new()))?.into(),
                }
            }
            b"setline" => {
                let row = self.row_named(&given[0])?;
                let lines = lines_laid(&given[1])?;
                // Measured: an empty text has an empty line for both of these.
                self.buffer.lend();
                let last = self.buffer.rows();
                if row == 0 || row > last + 1 || lines.is_empty() {
                    return Ok(Some(number(usize::from(!lines.is_empty()))));
                }
                let remove = lines.len().min(last + 1 - row);
                self.change(row - 1, remove, lines)?;
                self.buffer.leave_ends();
                Number(0)
            }
            b"append" => {
                let row = self.row_named(&given[0])?;
                let lines = lines_laid(&given[1])?;
                self.buffer.lend();
                if row > self.buffer.rows() {
                    return Ok(Some(Number(1)));
                }
                if !lines.is_empty() {
                    self.change(row, 0, lines)?;
                    self.buffer.leave_ends();
                }
                Number(0)
            }
            b"deletebufline" => {
                let Some(file) = self.buffer_named(&given[0])? else {
                    return Ok(Some(Number(1)));
                };
                let delete = |editor: &mut Self| -> Result<Value> {
                    let first = editor.row_there(&given[1])?;
                    let last = given
                        .get(2)
                        .map_or(Ok(first), |last| editor.row_there(last))?;
                    let last = last.min(editor.buffer.len());
                    if first == 0 || first > last {
                        return Ok(Number(1));
                    }
                    editor.change(first - 1, last + 1 - first, Vec::new())?;
                    Ok(Number(0))
                };
                match file == self.number {
                    true => delete(self)?,
                    false => self.within(file, delete).unwrap_or(Ok(Number(1)))?,
                }
            }
            b"line" => {
                if given.len() > 1 {
                    let id = given[1].number()?;
                    let all = self.windows_now(out)?;
                    let all = all.iter().chain(&self.popup_shapes);
                    let there = all.clone().find(|window| window.id as i64 == id);
                    let Some(window) = there else {
                        return Ok(Some(Number(0)));
                    };
                    let row = match &given[0].text()?[..] {
                        b"." => window.place.0,
                        b"w0" => window.top,
                        b"w$" => window.bottom,
                        b"$" => window.lines,
                        _ => 0,
                    };
                    return Ok(Some(number(row)));
                }
                if let b"w0" | b"w$" = &given[0].text().unwrap_or_default()[..] {
                    self.windows_now(out)?;
                }
                number(self.place_named(&given[0])?.map_or(0, |(row, _)| row))
            }
            b"col" => match self.place_named(&given[0])? {
                Some((row, col)) if matches!(&given[0], Text(text) if text.starts_with(b"'")) => {
                    let line = self.buffer.line(row).unwrap_or_default();
                    number(col.min(line.len()) + 1)
                }
                place => number(place.map_or(0, |(_, col)| col + 1)),
            },
            b"virtcol" => match match &given[0] {
                // Vim's reference manual: the end of the line of the cursor.
                Text(name) if name == b"$" => Some((self.buffer.dot.max(1), usize::MAX)),
                place => self.place_named(place)?,
            } {
                Some((row, col)) => {
                    let line = self.buffer.line(row).unwrap_or_default();
                    let free = self.mode.starts_with('\x16') && line.get(col) == Some(&b'\t');
                    let free = free && self.value("virtualedit").contains(&b'b');
                    number(match self.past(&given[0], (row, col)) {
                        0 if free => columns.width(&line[..col]) + 1,
                        0 => self.shown_column(row, col.min(line.len()), columns) + 1,
                        past => columns.width(&line[..col.min(line.len())]) + past + 1,
                    })
                }
                None => Number(0),
            },
            b"getpos" | b"getcurpos" => {
                let place = match given.first().filter(|_| name == b"getpos") {
                    Some(what) => self.place_named(what)?,
                    None => Some((self.buffer.dot.max(1), self.cursor)),
                };
                let (row, mut col) = place.map_or((0, 0), |(row, col)| (row, col + 1));
                let lines = self.last_selection == "V" && row > 0;
                if lines && matches!(given.first(), Some(Text(name)) if name == b"'>") {
                    // Vim's reference manual, getpos(): whole lines have no last column.
                    col = i32::MAX as usize;
                }
                let what = match given.first().filter(|_| name == b"getpos") {
                    Some(what) => what.clone(),
                    None => Text(b".".to_vec()),
                };
                let past = match place {
                    Some(place) => self.past(&what, place),
                    None => 0,
                };
                let mut all = vec![0, row, col, past];
                if name == b"getcurpos" {
                    let line = self.buffer.line(row).unwrap_or_default();
                    let at = (col.max(1) - 1).min(line.len());
                    all.push(match past {
                        0 => columns.column(line, at) + 1,
                        past => columns.width(&line[..at]) + past + 1,
                    });
                }
                numbers(&all)
            }
            b"setpos" | b"cursor" => {
                let list = match (name, given) {
                    (b"cursor", [Value::List(list)]) | (b"setpos", [_, Value::List(list)]) => {
                        list.items.borrow().clone()
                    }
                    (b"cursor", [_, _, ..]) => given.to_vec(),
                    _ => return Err(texts::LIST),
                };
                let at = usize::from(name == b"setpos");
                if at == 0 {
                    let whole = |value: &Value| matches!(value, Number(_) | Text(_));
                    if list.len() < 2 || !list[..2].iter().all(whole) {
                        return Err(INVALID);
                    }
                }
                let row = match list.get(at) {
                    // Only where it is an argument of its own.
                    Some(Text(text)) if text == b"$" && given.len() > 1 && at == 0 => {
                        self.buffer.rows() as i64
                    }
                    Some(Text(text)) if is_no_line(text) => {
                        return super::value::wrong(super::value::NO_LINE, text);
                    }
                    row => row.map_or(Ok(0), Value::number)?,
                };
                let col = list.get(at + 1).map_or(Ok(0), Value::number)?;
                if row < 0 || col < 0 {
                    if at == 0 {
                        let about = row.min(col).to_string();
                        return Err(self.blame(about.as_bytes(), "E475: Invalid argument:"));
                    }
                    return Ok(Some(Number(-1)));
                }
                let (row, col) = (row as usize, col as usize);
                let what = if at == 1 {
                    given[0].text()?
                } else {
                    b".".to_vec()
                };
                match &what[..] {
                    b"." => {
                        let row = if row == 0 {
                            self.buffer.dot.max(1)
                        } else {
                            row
                        };
                        let col = if col == 0 && at == 0 {
                            self.cursor
                        } else {
                            col.max(1) - 1
                        };
                        self.stand_at(row, col);
                        Number(0)
                    }
                    [b'\'', mark] => {
                        self.may(Changes::Marks)?;
                        let done = self.buffer.mark(*mark, row, col.max(1) - 1);
                        Number(if done.is_ok() { 0 } else { -1 })
                    }
                    _ => return Err(INVALID),
                }
            }
            b"indent" => {
                let row = self.row_named(&given[0])?;
                match self.buffer.line(row) {
                    None if row > 1 || row == 0 => Number(-1),
                    line => {
                        let line = line.unwrap_or_default();
                        let blank = |b: &&u8| matches!(b, b' ' | b'\t');
                        number(columns.width(&line[..line.iter().take_while(blank).count()]))
                    }
                }
            }
            b"foldclosed" | b"foldclosedend" | b"foldlevel" | b"foldtext" | b"foldtextresult" => {
                let row = match given.first() {
                    Some(row) => Some(self.row_named(row)?),
                    None => None,
                };
                self.fold_function(name, row)?
            }
            b"shiftwidth" => {
                let col = super::texts::number_at(given, 0, 0)?;
                number(self.shift_stops().apart(col.max(0) as usize))
            }
            b"nextnonblank" => {
                let row = self.row_named(&given[0])?.max(1);
                let mut rows = row..=self.buffer.len();
                number(rows.find(|&row| !self.is_blank(row)).unwrap_or(0))
            }
            b"prevnonblank" => {
                let row = self.row_named(&given[0])?;
                let row = if row > self.buffer.len() { 0 } else { row };
                number(
                    (1..=row)
                        .rev()
                        .find(|&row| !self.is_blank(row))
                        .unwrap_or(0),
                )
            }
            b"line2byte" => {
                let row = self.row_named(&given[0])?;
                if row == 0 || row > self.buffer.len() + 1 {
                    return Ok(Some(Number(-1)));
                }
                number(self.buffer.bytes_before(row) + 1)
            }
            b"strwidth" => number(given[0].text()?.units().map(cells_alone).sum()),
            b"strdisplaywidth" => {
                let start = number_at(given, 1, 0)?.max(0) as usize;
                let end = columns.width_from(&given[0].text()?, start);
                number(end.saturating_sub(start))
            }
            b"getreg" | b"getregtype" => {
                let register = match given.first() {
                    Some(name) => name.text()?.first().copied().unwrap_or(b'"'),
                    None => b'"',
                };
                if name == b"getreg" {
                    let text = self.register_text(register);
                    return Ok(Some(match number_at(given, 2, 0)? {
                        0 => Text(of_line(&text)),
                        _ if text.is_empty() => Vec::new().into(),
                        _ => {
                            let text = text.strip_suffix(b"\n").unwrap_or(&text);
                            texts_of(text.split(|&b| b == b'\n').map(of_line))
                        }
                    }));
                }
                let register = if register == b'@' { b'"' } else { register };
                Text(match self.buffer.register(register) {
                    None => Vec::new(),
                    Some((_, RegisterShape::Lines)) => b"V".to_vec(),
                    Some((_, RegisterShape::Chars)) => b"v".to_vec(),
                    Some((_, RegisterShape::Block(width))) => format!("\x16{width}").into_bytes(),
                })
            }
            b"setreg" => {
                let mut register = given[0].text()?.first().copied().unwrap_or(b'"');
                let how = text_at(given, 2)?;
                let shape = how.iter().rev().find(|b| b"vclVb\x16".contains(b));
                let whole = matches!(given[1], Value::List(_));
                let mut lines = lines_in(&given[1])?;
                let more = how.iter().any(|b| matches!(b, b'a' | b'A'));
                if !whole {
                    let mut text = lines.pop().unwrap_or_default();
                    if more || register.is_ascii_uppercase() {
                        register.make_ascii_lowercase();
                        // One text goes right after the other.
                        text.splice(..0, self.register_text(register));
                    }
                    let ends = text.ends_with(b"\n") && !matches!(shape, Some(b'v' | b'c'));
                    let text = if ends { &text[..text.len() - 1] } else { &text };
                    lines = text.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
                    if ends && shape.is_none() {
                        return self
                            .put_register(register, lines, RegisterShape::Lines, false)
                            .map(Some);
                    }
                }
                let shape = match shape {
                    Some(b'l' | b'V') => RegisterShape::Lines,
                    Some(sign @ (b'b' | 0x16)) => {
                        // Vim's reference manual, setreg(): the width can come after the sign.
                        let after = how.iter().rposition(|b| b == sign).unwrap_or(0) + 1;
                        let width = super::value::number_of(&how[after..]);
                        let widths = lines.iter().map(|line| columns.width(line));
                        let width = usize::try_from(width).ok().filter(|width| *width > 0);
                        RegisterShape::Block(width.or(widths.max()).unwrap_or(0))
                    }
                    Some(_) => RegisterShape::Chars,
                    None if whole => RegisterShape::Lines,
                    None => RegisterShape::Chars,
                };
                self.put_register(register, lines, shape, more && whole)?
            }
            b"search" | b"searchpos" => {
                let pattern = given[0].text()?;
                let flags = text_at(given, 1)?;
                let stop = number_at(given, 2, 0)?.max(0) as usize;
                let pattern = self.script_search(&pattern)?;
                let found = self.search_text(&pattern, &flags, stop, given.get(4), out)?;
                match (name, found) {
                    (b"search", found) => number(found.map_or(0, |(row, ..)| row)),
                    (_, found) => {
                        let (row, col, group) =
                            found.map_or((0, 0, 0), |(row, col, group)| (row, col + 1, group));
                        match flags.contains(&b'p') {
                            true => numbers(&[row, col, group]),
                            false => numbers(&[row, col]),
                        }
                    }
                }
            }
            b"searchpair" | b"searchpairpos" => {
                let found = self.search_pair(given, out)?;
                match name {
                    b"searchpair" => number(found.map_or(0, |(row, _)| row)),
                    _ => numbers(&found.map_or([0, 0], |(row, col)| [row, col + 1])),
                }
            }
            _ => return Ok(None),
        }))
    }
    fn put_register(
        &mut self,
        name: u8,
        lines: Vec<Vec<u8>>,
        shape: RegisterShape,
        more: bool,
    ) -> Result<Value> {
        if name == b'/' {
            self.last_pattern = lines.concat();
            self.pattern_given = Some(self.last_pattern.clone());
            return Ok(Number(0));
        }
        if name == b'#' {
            // Vim's reference manual, quote_#: a number or a name of a file.
            self.other = self.named_buffer(&lines.concat())?;
            return Ok(Number(0));
        }
        let name = match name {
            b'@' => b'"',
            name if more => name.to_ascii_uppercase(),
            name => name,
        };
        if !name.is_ascii_alphanumeric() && !b"\"-*+_".contains(&name) {
            return Ok(Number(1));
        }
        let lines = lines.into_iter().map(one_line).collect();
        self.buffer.set_register(name, lines, shape);
        Ok(Number(0))
    }
    /// The text of a register, for an expression.
    pub(crate) fn register_text(&self, name: u8) -> Vec<u8> {
        match name {
            b'/' => return self.last_pattern.clone(),
            b':' => return self.last_command.clone(),
            b'%' => return self.name.clone(),
            b'#' => return self.alternate_name().to_vec(),
            b'.' => return self.last_insertion.clone(),
            _ => {}
        }
        let name = if name == b'@' { b'"' } else { name };
        let Some((lines, shape)) = self.buffer.register(name) else {
            return Vec::new();
        };
        let mut text = lines.join(&b'\n');
        if shape == RegisterShape::Lines {
            text.push(b'\n');
        }
        text
    }
    pub(crate) fn fill_register(&mut self, name: u8, text: &[u8]) -> Result<()> {
        if name == b'/' {
            self.last_pattern = text.to_vec();
            self.pattern_given = Some(self.last_pattern.clone());
            return Ok(());
        }
        if !name.is_ascii_alphanumeric() && !b"\"@-_#".contains(&name) {
            return Err(self.blame(&[name], "Invalid register"));
        }
        let (text, shape) = match text.strip_suffix(b"\n") {
            Some(text) => (text, RegisterShape::Lines),
            None => (text, RegisterShape::Chars),
        };
        let lines = text.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
        self.put_register(name, lines, shape, false).map(drop)
    }

    /// The pattern of search(), for which the options count.
    fn script_search(&mut self, pattern: &[u8]) -> Result<Rc<super::Pattern>> {
        match pattern.is_empty() {
            true => {
                let last = self.last_pattern.clone();
                self.pattern(&last, None)
            }
            false => Ok(Rc::new(self.compile_with(pattern, None, true)?)),
        }
    }
    /// search(): where the next match is, or the one before, and the group that matched. The
    /// cursor goes there without the flag n.
    fn search_text(
        &mut self,
        pattern: &super::Pattern,
        flags: &[u8],
        stop: usize,
        skip: Option<&Value>,
        out: &mut dyn Write,
    ) -> Result<Option<(usize, usize, usize)>> {
        let has = |flag| flags.contains(&flag);
        let back = has(b'b');
        let start = (self.buffer.dot.max(1), self.cursor);
        let end = self.buffer.len().max(1);
        // Measured: a last line keeps it from going around the end of the text.
        let around = stop == 0 && (has(b'w') || !has(b'W') && self.flag("wrapscan"));
        let mut rows: Vec<(usize, usize)> = Vec::new();
        match back {
            false => {
                rows.push((start.0, end));
                rows.extend(around.then_some((1, start.0)));
            }
            true => {
                rows.push((start.0, 1));
                rows.extend(around.then_some((end, start.0)));
            }
        }
        // Those on the other side of the cursor come only after the end of the text.
        let fits = |place: (usize, usize), turn: usize| match (back, turn) {
            (false, 0) => place > start || has(b'c') && place == start,
            (true, 0) => place < start || has(b'c') && place == start,
            (false, _) => place <= start,
            (true, _) => place >= start,
        };
        let home = self.number;
        for (turn, (first, last)) in rows.into_iter().enumerate() {
            let mut row = first;
            loop {
                self.checkpoint()?;
                if stop > 0 && (!back && row > stop || back && row < stop) {
                    return Ok(None);
                }
                let mut hits = Vec::new();
                // Measured: none starts inside another, counted from the start of the line.
                let mut from = 0;
                while let Some(found) = pattern.find_from(&self.buffer, row, from)? {
                    self.checkpoint()?;
                    let place = if has(b'e') { found.to() } else { found.from() };
                    let mut place = (place.row, place.col);
                    if has(b'e') && place.1 > 0 {
                        let line = self.buffer.line(place.0).unwrap_or_default();
                        let before = line[..place.1.min(line.len())].units().next_back();
                        place.1 -= before.map_or(0, |unit| unit.width());
                    } else if has(b'e') && place.0 > found.from().row {
                        // The match ends with the end of the line before.
                        let line = self.buffer.line(place.0 - 1).unwrap_or_default();
                        let last = line.units().next_back().map_or(0, |unit| unit.width());
                        place = (place.0 - 1, line.len() - last);
                    }
                    let group = (1..10)
                        .find(|&n| found.groups[n].is_some())
                        .map_or(1, |n| n + 1);
                    if fits(place, turn) {
                        let hit = (place.0, place.1, group);
                        if back {
                            hits.push(hit);
                        } else if !self.is_skipped(skip, hit, out)? {
                            hits.push(hit);
                            break;
                        }
                    } else if back && turn == 0 && !has(b'e') && place.0 == row {
                        // Those behind it are even farther.
                        break;
                    }
                    if self.number != home || row > self.buffer.rows() {
                        // The expression took the line away, or went to another file.
                        return Ok(None);
                    }
                    let line = self.buffer.line(row).unwrap_or_default();
                    let (first, end) = (found.from(), found.to());
                    if first.row != row || end.row != row {
                        break;
                    }
                    let rest = line.get(end.col..).unwrap_or_default();
                    match rest.units().next() {
                        Some(_) if end.col > first.col => from = end.col,
                        Some(unit) => from = end.col + unit.width(),
                        None => break,
                    }
                }
                for hit in hits.into_iter().rev() {
                    if back && self.is_skipped(skip, hit, out)? {
                        if self.number != home || hit.0 > self.buffer.rows() {
                            return Ok(None);
                        }
                        continue;
                    }
                    if self.number != home || hit.0 > self.buffer.rows() {
                        return Ok(None);
                    }
                    if has(b's') && !has(b'n') {
                        let _ = self.buffer.mark(b'\'', start.0, start.1);
                    }
                    if !has(b'n') {
                        self.stand_at(hit.0, hit.1);
                    }
                    return Ok(Some(hit));
                }
                if row == last {
                    break;
                }
                row = if back { row - 1 } else { row + 1 };
                if row > self.buffer.rows() {
                    return Ok(None);
                }
            }
        }
        Ok(None)
    }
    /// Whether an expression at a match says that it does not count.
    fn is_skipped(
        &mut self,
        skip: Option<&Value>,
        hit: (usize, usize, usize),
        out: &mut dyn Write,
    ) -> Result<bool> {
        let Some(skip) = skip else {
            return Ok(false);
        };
        if let Text(text) = skip {
            if text.is_empty() {
                return Ok(false);
            }
        }
        let before = (self.buffer.dot, self.cursor);
        self.stand_at(hit.0, hit.1);
        let value = match skip {
            Value::Function(_) => self.call_value(skip, Vec::new(), out),
            text => {
                let text = text.text()?;
                self.whole_value(&text, out)
            }
        };
        self.stand_at(before.0, before.1);
        value?.is_true()
    }
    /// searchpair(): the other end of a pair, with those between them left out.
    fn search_pair(
        &mut self,
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<(usize, usize)>> {
        let (start, middle, end) = (given[0].text()?, given[1].text()?, given[2].text()?);
        let flags = text_at(given, 3)?;
        let stop = number_at(given, 5, 0)?.max(0) as usize;
        let has = |flag| flags.contains(&flag);
        let back = has(b'b');
        let mut parts = vec![
            [b"\\m\\(", &start[..], b"\\m\\)"].concat(),
            [b"\\m\\(", &end[..], b"\\m\\)"].concat(),
        ];
        if !middle.is_empty() {
            parts.push([b"\\m\\(", &middle[..], b"\\m\\)"].concat());
        }
        let any = self.script_search(&parts.join(&b"\\|"[..]))?;
        let opens = self.script_search(&start)?;
        let closes = self.script_search(&end)?;
        let home = (self.buffer.dot.max(1), self.cursor);
        let is = |editor: &Self, pattern: &super::Pattern, at: (usize, usize)| -> Result<bool> {
            let found = pattern.find_from(&editor.buffer, at.0, at.1)?;
            Ok(found.is_some_and(|found| (found.from().row, found.from().col) == at))
        };
        let mut way = if back { b"bW".to_vec() } else { b"W".to_vec() };
        way.extend(has(b'c').then_some(b'c'));
        let (mut depth, mut result) = (1, None);
        while let Some((row, col, _)) = self.search_text(&any, &way, stop, given.get(4), out)? {
            way.retain(|&b| b != b'c');
            let place = (row, col);
            let (first, last) = (is(self, &opens, place)?, is(self, &closes, place)?);
            let (deeper, ends) = if back { (last, first) } else { (first, last) };
            // Vim's reference manual, searchpair(): the end of a pair can start like its start.
            if ends && !(deeper && !back) {
                depth -= 1;
            } else if deeper {
                depth += 1;
            } else if depth != 1 {
                continue;
            } else {
                depth = 0;
            }
            if depth == 0 {
                result = Some(place);
                if !has(b'r') {
                    break;
                }
                depth = 1;
            }
        }
        let (row, col) = result.filter(|_| !has(b'n')).unwrap_or(home);
        self.stand_at(row, col);
        if has(b's') && result.is_some() && !has(b'n') {
            let _ = self.buffer.mark(b'\'', home.0, home.1);
        }
        Ok(result)
    }

    /// The number of the file that an argument names: a number, a name, or a sign.
    pub(crate) fn buffer_named(&self, value: &Value) -> Result<Option<usize>> {
        let there = |number: usize| self.name_of(number).map(|_| number);
        if let Number(n) = value {
            return Ok(match n {
                0 => self.alternate(),
                n => usize::try_from(*n).ok().and_then(there),
            });
        }
        let text = value.text()?;
        Ok(match &text[..] {
            b"" | b"%" => Some(self.number),
            b"#" => self.alternate(),
            b"$" => Some(self.last_number),
            text => {
                let name = expanded(text);
                let exact = self.number_of(&name);
                exact.or_else(|| {
                    let listed = self.listed();
                    let others = (1..=self.last_number).filter(|number| !listed.contains(number));
                    let others: Vec<_> = others.filter(|n| self.name_of(*n).is_some()).collect();
                    let found = self.named_like(&name, &listed);
                    let found = found.and_then(|found| match found {
                        None => self.named_like(&name, &others),
                        found => Ok(found),
                    });
                    found.ok().flatten()
                })
            }
        })
    }
    /// The same for what takes the name of a file as it is, and no pattern.
    fn buffer_exactly(&self, value: &Value) -> Result<Option<usize>> {
        match value {
            Number(_) => self.buffer_named(value),
            text => Ok(self.number_of(&expanded(&text.text()?))),
        }
    }
    /// Ask the screen where the windows are.
    pub(crate) fn windows_now(&mut self, out: &mut dyn Write) -> Result<Vec<Shape>> {
        self.shapes.clear();
        self.popup_shapes.clear();
        self.placed.clear();
        let went = self.went;
        if self.ask && self.aside.is_none() && self.typist.is_some() {
            self.window_command(WindowCommand::Describe, out)?;
        }
        self.went = went;
        if self.shapes.is_empty() {
            let rows = self.buffer.len().max(1);
            self.shapes.push(Shape {
                id: self.window_id,
                number: 1,
                page: 1,
                current: true,
                file: self.number,
                height: self.rows.unwrap_or(24).saturating_sub(1),
                width: self.cols.unwrap_or(80),
                top: 1,
                bottom: rows,
                lines: rows,
                place: (self.buffer.dot.max(1), self.cursor),
                arguments: self.argument_at(),
                ..Default::default()
            });
        }
        Ok(self.shapes.clone())
    }
    /// The window with the cursor, as it was described last.
    fn layout(&self) -> Option<&Shape> {
        self.shapes.iter().find(|shape| shape.current)
    }
    /// Those with files that are open, windows, tab pages, and variables of these.
    pub(crate) fn on_windows(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let page = self.tab.max(1);
        Ok(Some(match name {
            b"bufnr" => {
                let usual = Text(b"%".to_vec());
                let what = given.first().unwrap_or(&usual);
                match self.buffer_named(what)? {
                    Some(number) => Value::from(number),
                    None if number_at(given, 1, 0)? != 0 => {
                        self.may(Changes::Outside)?;
                        self.trusted()?;
                        self.add_buffer(&what.text()?)?;
                        number(self.last_number)
                    }
                    None => Number(-1),
                }
            }
            b"bufname" => {
                let usual = Text(b"%".to_vec());
                let file = self.buffer_named(given.first().unwrap_or(&usual))?;
                Text(
                    file.and_then(|file| self.name_of(file))
                        .unwrap_or_default()
                        .to_vec(),
                )
            }
            b"bufexists" => self.buffer_exactly(&given[0])?.is_some().into(),
            b"buflisted" | b"bufloaded" => {
                let file = self.buffer_exactly(&given[0])?;
                let known = match name {
                    b"buflisted" => self.listed(),
                    _ => self.loaded(),
                };
                file.is_some_and(|file| known.contains(&file)).into()
            }
            b"bufwinnr" | b"bufwinid" => {
                let file = self.buffer_named(&given[0])?;
                let all = self.windows_now(out)?;
                let there = |shape: &&Shape| shape.page == page && Some(shape.file) == file;
                let found = all.iter().find(there);
                Number(found.map_or(-1, |shape| match name {
                    b"bufwinnr" => shape.number as i64,
                    _ => shape.id as i64,
                }))
            }
            b"winbufnr" | b"winheight" | b"winwidth" => {
                let shape = self.window_named(&given[0], out)?;
                let part = |shape: Shape| match name {
                    b"winbufnr" => shape.file as i64,
                    b"winheight" => shape.height as i64,
                    _ => shape.width as i64,
                };
                Number(shape.map_or(-1, part))
            }
            // Measured: all of it twice, because one window can be in another one's way.
            b"winrestcmd" => {
                let mut all = Vec::new();
                for shape in self
                    .windows_now(out)?
                    .iter()
                    .filter(|shape| shape.page == page)
                {
                    let (n, height, width) = (shape.number, shape.height, shape.width);
                    all.extend(format!(":{n}resize {height}|vert :{n}resize {width}|").bytes());
                }
                Text(all.repeat(2))
            }
            b"winnr" => {
                let what = text_at(given, 0)?;
                let all = self.windows_now(out)?;
                let here = all.iter().filter(|shape| shape.page == page);
                match &what[..] {
                    b"$" => number(here.count()),
                    b"#" => number(
                        here.clone()
                            .find(|shape| shape.last)
                            .map_or(0, |shape| shape.number),
                    ),
                    b"" if self.in_popup() => Number(0),
                    b"" => number(
                        here.clone()
                            .find(|shape| shape.current)
                            .map_or(1, |shape| shape.number),
                    ),
                    _ => return Err(self.blame(&what, "E15: Invalid expression:")),
                }
            }
            b"tabpagenr" => match &text_at(given, 0)?[..] {
                b"$" => number(self.tabs.max(1)),
                b"#" => number(self.last_tab),
                _ => number(page),
            },
            b"tabpagewinnr" | b"tabpagebuflist" => {
                let page = number_at(given, 0, page as i64)?;
                let all = self.windows_now(out)?;
                let here: Vec<_> = all
                    .iter()
                    .filter(|shape| shape.page as i64 == page)
                    .collect();
                match name {
                    b"tabpagebuflist" if here.is_empty() => Number(0),
                    b"tabpagebuflist" => {
                        numbers(&here.iter().map(|shape| shape.file).collect::<Vec<_>>())
                    }
                    _ if text_at(given, 1)? == b"$" => number(here.len()),
                    _ => {
                        let last = text_at(given, 1)? == b"#";
                        let is = |shape: &&&Shape| match last {
                            true => shape.last && here.len() > 1,
                            false => shape.current || shape.waits,
                        };
                        number(here.iter().find(is).map_or(0, |shape| shape.number))
                    }
                }
            }
            b"win_getid" => {
                let all = self.windows_now(out)?;
                let current = |shape: &&Shape| shape.current;
                let found = match given.first() {
                    None if self.in_popup() => return Ok(Some(number(self.window_id))),
                    None => all.iter().find(current),
                    Some(at) => {
                        let (at, page) = (at.number()?, number_at(given, 1, page as i64)?);
                        all.iter()
                            .find(|shape| shape.number as i64 == at && shape.page as i64 == page)
                    }
                };
                number(found.map_or(0, |shape| shape.id))
            }
            b"win_id2win" => {
                let id = given[0].number()?;
                let all = self.windows_now(out)?;
                let found = all
                    .iter()
                    .find(|shape| shape.id as i64 == id && shape.page == page);
                number(found.map_or(0, |shape| shape.number))
            }
            b"win_gotoid" => {
                let id = given[0].number()?;
                let all = self.windows_now(out)?;
                let Some(shape) = all.iter().find(|shape| shape.id as i64 == id) else {
                    return Ok(Some(Number(0)));
                };
                if shape.current {
                    return Ok(Some(Number(1)));
                }
                self.go_to_window(&shape.clone(), out)?;
                Number(1)
            }
            b"winline" | b"wincol" => {
                self.windows_now(out)?;
                let cell = self.layout().map_or((0, 0), |shape| shape.cell);
                number(1 + if name == b"winline" { cell.0 } else { cell.1 })
            }
            b"winsaveview" => {
                self.windows_now(out)?;
                let shape = self.layout().cloned().unwrap_or_default();
                let (row, col) = (self.buffer.dot.max(1), self.cursor);
                let line = self.buffer.line(row).unwrap_or_default();
                let columns = Columns {
                    tabstop: self.stops(),
                    list: false,
                };
                let items: [(&str, usize); 8] = [
                    ("lnum", row),
                    ("col", col),
                    ("coladd", 0),
                    ("curswant", columns.column(line, col.min(line.len()))),
                    ("topline", shape.top),
                    ("topfill", shape.fill),
                    ("leftcol", shape.left),
                    ("skipcol", 0),
                ];
                let items = items
                    .into_iter()
                    .map(|(name, n)| (name.as_bytes().to_vec(), number(n)));
                items.collect::<BTreeMap<_, _>>().into()
            }
            b"winrestview" => {
                let Value::Dict(dict) = &given[0] else {
                    return Err(texts::DICT);
                };
                let part = |name: &str| -> Result<Option<usize>> {
                    let value = dict.items.borrow().get(name.as_bytes()).map(Value::number);
                    Ok(value.transpose()?.map(|n| n.max(0) as usize))
                };
                let (row, col) = (part("lnum")?, part("col")?);
                self.stand_at(row.unwrap_or(self.buffer.dot), col.unwrap_or(self.cursor));
                if let Some(top) = part("topline")? {
                    let (fill, left) = (part("topfill")?, part("leftcol")?);
                    self.view = Some((top.max(1), fill.unwrap_or(0), left.unwrap_or(0)));
                }
                Number(0)
            }
            b"getbufvar" | b"getwinvar" | b"gettabvar" => {
                let usual = given.get(2).cloned().unwrap_or(Text(Vec::new()));
                let wanted = given[1].text()?;
                let (letter, number) = match name {
                    b"getbufvar" => (b'b', self.buffer_named(&given[0])?),
                    b"getwinvar" => (
                        b'w',
                        self.window_named(&given[0], out)?.map(|shape| shape.id),
                    ),
                    _ => (b't', usize::try_from(given[0].number()?).ok()),
                };
                let Some(number) = number else {
                    return Ok(Some(usual));
                };
                if let Some(option) = wanted.strip_prefix(b"&") {
                    let scope = usize::from(option.starts_with(b"l:")) * 2;
                    let option = &option[scope..];
                    let value = match letter {
                        b'b' if number == self.number => self.option_in(b"", option),
                        b'b' => self
                            .see_options_of(number, |editor| editor.option_in(b"", option))
                            .flatten(),
                        b'w' => match self.window_named(&Value::from(number), out)? {
                            Some(shape) => self.option_there(&shape, option, out)?,
                            None => None,
                        },
                        _ => None,
                    };
                    return Ok(Some(value.unwrap_or(usual)));
                }
                let scope = self.scope_of(letter, number);
                if wanted.is_empty() {
                    return Ok(Some(Value::Dict(scope)));
                }
                if letter == b'b' && wanted == b"changedtick" {
                    let ticks = self.change_tick_of(number);
                    return Ok(Some(ticks.map_or(usual, Number)));
                }
                let found = scope.items.borrow().get(&wanted).cloned();
                found.unwrap_or(usual)
            }
            b"setbufvar" | b"setwinvar" | b"settabvar" => {
                let wanted = given[1].text()?;
                let (letter, number) = match name {
                    b"setbufvar" => (b'b', self.buffer_named(&given[0])?),
                    b"setwinvar" => (
                        b'w',
                        self.window_named(&given[0], out)?.map(|shape| shape.id),
                    ),
                    _ => (b't', usize::try_from(given[0].number()?).ok()),
                };
                let Some(number) = number else {
                    // Measured: that there is no such file or window is no error.
                    return Ok(Some(Number(0)));
                };
                if let Some(option) = wanted.strip_prefix(b"&") {
                    let name = [b"l:", option].concat();
                    match letter {
                        b'b' if number == self.number => self.set_value(&name, &given[2])?,
                        b'b' => {
                            let set = |editor: &mut Self| editor.set_value(&name, &given[2]);
                            self.with_options_of(number, set).unwrap_or(Ok(()))?;
                        }
                        b'w' => {
                            if let Some(shape) = self.window_named(&Value::from(number), out)? {
                                self.set_option_there(&shape, option, &given[2], out)?;
                            }
                        }
                        _ => {}
                    }
                    return Ok(Some(Number(0)));
                }
                self.set_variable_of((letter, number), &wanted, given[2].clone())?;
                Number(0)
            }
            b"argc" => match number_at(given, 0, -1)? {
                0 => number(self.arguments.len()),
                -1 => number(self.names_of_list(0).len()),
                _ => match self.window_named(&given[0], out)? {
                    Some(shape) => number(self.names_of_list(shape.arguments.0).len()),
                    None => Number(-1),
                },
            },
            b"arglistid" => {
                let page = number_at(given, 1, 0)?;
                let shape = match given.first() {
                    None => return Ok(Some(number(self.argument_list()))),
                    Some(window) if page == 0 => self.window_named(window, out)?,
                    Some(window) => self.window_on(page, window, out)?,
                };
                shape.map_or(Number(-1), |shape| number(shape.arguments.0))
            }
            b"argidx" => number(self.index),
            b"argv" => match given.first() {
                None => texts_of(self.arguments.clone()),
                Some(at) => {
                    let list = match given.get(1) {
                        None => Some(self.argument_list()),
                        Some(window) if window.number()? == -1 => Some(0),
                        Some(window) => {
                            let shape = self.window_named(window, out)?;
                            shape.map(|shape| shape.arguments.0)
                        }
                    };
                    let names = list.map_or(&[][..], |list| self.names_of_list(list));
                    match (at.number()?, given.get(1)) {
                        (-1, Some(_)) => texts_of(names.to_vec()),
                        (at, _) => {
                            let at = usize::try_from(at).ok();
                            let name = at.and_then(|at| names.get(at)).cloned();
                            Text(name.unwrap_or_default())
                        }
                    }
                }
            },
            _ => return Ok(None),
        }))
    }
    /// The window that a number or an identity names: 0 is the current one.
    pub(crate) fn window_named(
        &mut self,
        value: &Value,
        out: &mut dyn Write,
    ) -> Result<Option<Shape>> {
        self.window_on(0, value, out)
    }
    /// The same on a tab page, where 0 is the current one too.
    pub(crate) fn window_on(
        &mut self,
        page: i64,
        value: &Value,
        out: &mut dyn Write,
    ) -> Result<Option<Shape>> {
        let wanted = value.number()?;
        let page = match page {
            0 => self.tab.max(1),
            page => usize::try_from(page).unwrap_or(0),
        };
        let mut all = self.windows_now(out)?;
        if wanted >= FIRST_WINDOW as i64 || wanted == 0 && self.in_popup() {
            all.extend(self.popup_shapes.iter().cloned());
        }
        if wanted == 0 && self.in_popup() {
            return Ok(all.into_iter().find(|shape| shape.id == self.window_id));
        }
        Ok(all.into_iter().find(|shape| match wanted {
            0 => shape.page == page && (shape.current || shape.waits),
            1000.. => shape.id as i64 == wanted,
            wanted => shape.page == page && shape.number as i64 == wanted,
        }))
    }

    /// Those that say what is here, and those that ask the user.
    fn on_user(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        Ok(Some(match name {
            b"has" => {
                let feature = given[0].text()?;
                match &feature[..] {
                    b"vim_starting" => (self.starting || self.opening).into(),
                    b"syntax_items" => (!self.value("syntax").is_empty()).into(),
                    feature => has(feature).into(),
                }
            }
            b"typename" => Text(super::vim9::type_name(self, &given[0]).into_bytes()),
            b"exists" => {
                let what = given[0].text()?;
                number(self.exists(&what, out)?)
            }
            b"exists_compiled" => {
                return Err("E1233: exists_compiled() can only be used in a :def function");
            }
            b"mode" => {
                let whole = number_at(given, 0, 0)? != 0;
                // A terminal can have come, or have ended, since the last key.
                let own = match (self.mode, self.phase()) {
                    ("n" | "nt" | "t", Some(super::Phase::Runs)) => "t",
                    ("n" | "nt" | "t", Some(super::Phase::Rests)) => "nt",
                    ("nt" | "t", _) => "n",
                    (mode, _) => mode,
                };
                let mode = match (own, whole) {
                    ("", _) => "c",
                    // One letter says the most of it.
                    (mode, false) => &mode[..1],
                    (mode, _) => mode,
                };
                Text(mode.into())
            }
            b"visualmode" => Text(self.last_selection.into()),
            b"hlexists" | b"highlight_exists" => self.colors.knows(&given[0].text()?).into(),
            b"pumvisible" => self.menu.into(),
            b"wildmenumode" => self.wild.into(),
            // The keys that wait are not read for input().
            b"inputsave" | b"inputrestore" => {
                if let Some(coming) = &self.coming {
                    coming.hold(name == b"inputsave");
                }
                Number(0)
            }
            b"isabsolutepath" => {
                let name = given[0].text()?;
                (name.starts_with(b"/") || name.starts_with(b"~")).into()
            }
            b"islocked" => {
                let name = given[0].text()?;
                Number(self.is_locked(&name, out)?)
            }
            b"getscriptinfo" => self.scripts_known(given)?,
            b"fullcommand" => {
                let line = given[0].text()?;
                let line = line.trim_ascii_start();
                let line = line.strip_prefix(b":").unwrap_or(line);
                Text(super::script::full_name(line))
            }
            b"did_filetype" => self.has_type().into(),
            b"reg_recording" => Text(self.macros[0].into_iter().collect()),
            b"reg_executing" => Text(self.macros[1].into_iter().collect()),
            b"findfile" | b"finddir" => {
                let path = match given.get(1) {
                    Some(path) => path.text()?,
                    None => self.value("path").to_vec(),
                };
                let nth = number_at(given, 2, 1)?;
                let folders = name == b"finddir";
                let mut found = self
                    .find_named(&given[0].text()?, &path, folders)
                    .into_iter();
                match usize::try_from(nth) {
                    Err(_) => texts_of(found),
                    Ok(nth) => Text(found.nth(nth.max(1) - 1).unwrap_or_default()),
                }
            }
            b"getbufinfo" => self.buffers_known(given.first(), out)?,
            b"getcmdline" => Text(
                self.typing
                    .as_ref()
                    .map_or(Vec::new(), |typing| typing.1.clone()),
            ),
            b"getcmdpos" => number(self.typing.as_ref().map_or(0, |typing| typing.2 + 1)),
            b"getcmdtype" => {
                let kind = self.typing.as_ref().map(|typing| typing.0);
                Text(kind.into_iter().collect())
            }
            b"maparg" | b"mapcheck" | b"hasmapto" => self.about_maps(name, given)?,
            b"menu_info" => {
                let modes = given.get(1).map_or(Ok(Vec::new()), Value::text)?;
                self.menu_info(&given[0].text()?, &modes)
            }
            b"maplist" => self.maps_known(number_at(given, 0, 0)? != 0),
            b"mapset" => self.set_map(given)?,
            b"getcompletion" => self.completions(given, out)?,
            b"feedkeys" => {
                let how = if given.len() > 1 {
                    given[1].text()?
                } else {
                    b"m".to_vec()
                };
                if how.contains(&b'x') {
                    // Those would run at once.
                    self.unlocked()?;
                }
                let keys = given[0].text()?;
                let (mapped, first) = (!how.contains(&b'n'), how.contains(&b'i'));
                let typed = how.contains(&b't');
                let at = if first { 0 } else { self.keys_to_type.len() };
                self.keys_to_type.insert(
                    at,
                    super::Feed {
                        keys,
                        mapped,
                        first,
                        typed,
                        ..Default::default()
                    },
                );
                if how.contains(&b'x') {
                    self.type_now(out)?;
                }
                Number(0)
            }
            b"input" | b"inputsecret" | b"inputdialog" | b"inputlist" | b"getchar"
            | b"getcharstr" | b"confirm" => {
                self.say_pending(out)?;
                if let Some(value) = self.answer_ahead(name, given)? {
                    return Ok(Some(value));
                }
                let Some(asker) = self.asker.clone().filter(|_| self.ask) else {
                    return Ok(Some(match name {
                        b"input" | b"inputsecret" | b"inputdialog" | b"getcharstr" => {
                            Text(Vec::new())
                        }
                        _ => Number(0),
                    }));
                };
                let answer = match name {
                    b"inputsecret" => {
                        let text = asker.read_secret(&given[0].text()?, &text_at(given, 1)?);
                        Text(text.unwrap_or_default())
                    }
                    b"inputlist" => {
                        let mut question = lines_in(&given[0])?;
                        question.push(CHOICE.to_vec());
                        let text = asker.read(&question.join(&b'\n'), b"").unwrap_or_default();
                        // Measured: nothing but digits can be typed there.
                        let digits: Vec<u8> = text.into_iter().filter(u8::is_ascii_digit).collect();
                        self.answers.extend([&digits[..], b"\r"].concat());
                        Number(super::value::number_of(&digits))
                    }
                    b"input" | b"inputdialog" => {
                        let question = given[0].text()?;
                        let start = text_at(given, 1)?;
                        // The third argument of input() is a kind of names.
                        let usual = given.get(2).filter(|_| name == b"inputdialog");
                        let usual = usual.map(Value::text).transpose()?;
                        let text = asker.read(&question, &start);
                        if let Some(text) = &text {
                            self.answers
                                .extend(text.strip_prefix(&start[..]).unwrap_or(text));
                        }
                        self.answers.push(if text.is_some() { b'\r' } else { 27 });
                        self.answered = text.as_ref().map(|text| [&question, &text[..]].concat());
                        if let Some(text) = text.as_ref().filter(|text| !text.is_empty()) {
                            let kind = super::histories::INPUT;
                            self.with_histories(out, |all| all[kind].add(text))?;
                        }
                        Text(text.or(usual).unwrap_or_default())
                    }
                    b"confirm" => Number(self.confirmed(&*asker, given)?),
                    _ if number_at(given, 0, -1)? == 1 => Number(0),
                    _ => {
                        let key = asker.key(number_at(given, 0, -1)? == -1);
                        self.answers.extend_from_slice(&key);
                        self.key_signs = signs_of(&key);
                        key_value(name, key)
                    }
                };
                if asker.stopped() {
                    // Ctrl-C ends all that runs, or else nobody can answer any more.
                    self.checkpoint()?;
                    self.aborted = true;
                    return Err(super::REFUSED);
                }
                answer
            }
            _ => return Ok(None),
        }))
    }
    /// The next key that is there already, of those that something else than the user typed.
    fn key_ahead(&mut self) -> Coming {
        let Some(ahead) = self.coming.clone() else {
            return Coming::Nothing;
        };
        let end = match ahead.take() {
            end @ (Coming::End | Coming::Nothing) if !self.keys_to_type.is_empty() => end,
            coming => return coming,
        };
        let feed = self.keys_to_type.remove(0);
        let (first, rest) = ahead.split(&[&feed.before[..], &feed.keys].concat());
        if !rest.is_empty() {
            let rest = super::Feed {
                before: Vec::new(),
                keys: rest,
                first: true,
                ..feed
            };
            self.keys_to_type.insert(0, rest);
        }
        match first.is_empty() {
            true => end,
            false => Coming::Key(first),
        }
    }
    /// What the keys that are there already answer for getchar(), input(), and the like. Measured:
    /// :normal ends a line as if by Enter, and otherwise types Escape.
    fn answer_ahead(&mut self, name: &[u8], given: &[Value]) -> Result<Option<Value>> {
        if name.starts_with(b"getchar") {
            // Vim's reference manual, getchar(): with 1 the key stays there.
            if number_at(given, 0, -1)? == 1 {
                return Ok(None);
            }
            return Ok(match self.key_ahead() {
                Coming::Key(key) => {
                    self.key_signs = signs_of(&key);
                    Some(key_value(name, key))
                }
                Coming::End => Some(key_value(name, vec![27])),
                _ => None,
            });
        }
        if name == b"confirm" {
            return Ok(None);
        }
        let mut line = match name {
            b"inputlist" => Vec::new(),
            _ => text_at(given, 1)?,
        };
        let mut any = false;
        loop {
            match (self.key_ahead(), &mut any) {
                (Coming::Key(key), any) => {
                    *any = true;
                    match &key[..] {
                        b"\r" | b"\n" => break,
                        b"\x1b" | b"\x03" => {
                            line.clear();
                            break;
                        }
                        b"\x15" => line.clear(),
                        b"\x08" | b"\x7f" | b"\x80kb" => {
                            line.pop();
                        }
                        [0x80, _, ..] => (),
                        key => line.extend_from_slice(key),
                    }
                }
                (Coming::End, true) => break,
                (_, false) => return Ok(None),
                (_, true) => {
                    // The user goes on with it.
                    let Some(asker) = self.asker.clone().filter(|_| self.ask) else {
                        break;
                    };
                    let question = match name {
                        b"inputlist" => lines_in(&given[0])?.join(&b'\n'),
                        _ => given[0].text()?,
                    };
                    line = asker.read(&question, &line).unwrap_or_default();
                    break;
                }
            }
        }
        Ok(Some(match name {
            b"inputlist" => Number(super::value::number_of(&line)),
            _ => Text(line),
        }))
    }
    /// getbufinfo(): what is known of the buffers, or of one.
    fn buffers_known(&mut self, which: Option<&Value>, out: &mut dyn Write) -> Result<Value> {
        let (listed, loaded) = (self.listed(), self.loaded());
        let mut all: Vec<usize> = self.others.iter().map(|other| other.number).collect();
        all.push(self.number);
        all.sort_unstable();
        match which {
            Some(Value::Dict(wanted)) => {
                let wanted = wanted.items.borrow();
                let is = |name: &str| {
                    wanted
                        .get(name.as_bytes())
                        .is_some_and(|value| value.number() != Ok(0))
                };
                let (only_listed, only_loaded) = (is("buflisted"), is("bufloaded"));
                let changed = is("bufmodified");
                all.retain(|n| !only_listed || listed.contains(n));
                all.retain(|n| !only_loaded || loaded.contains(n));
                all.retain(|n| !changed || self.is_unsaved(*n));
            }
            Some(which) => all = self.buffer_named(which)?.into_iter().collect(),
            None => {}
        }
        let shapes = self.windows_now(out)?;
        let shown = self.popup_shapes.clone();
        let mut known: Vec<Value> = Vec::new();
        for file in all {
            let windows: Vec<_> = shapes.iter().filter(|shape| shape.file == file).collect();
            let name = self.name_of(file).unwrap_or_default().to_vec();
            let name = if name.is_empty() || self.phase_of(file).is_some() {
                name
            } else {
                super::absolute(&name)
            };
            let loads = loaded.contains(&file);
            let measure = |editor: &mut Self| (editor.buffer.len(), editor.buffer.current().max(1));
            let (count, row) = match file == self.number {
                true => measure(self),
                false => self
                    .within(file, measure)
                    .filter(|_| loads)
                    .unwrap_or((0, 0)),
            };
            let mut items = BTreeMap::new();
            let mut put =
                |name: &str, value: Value| drop(items.insert(name.as_bytes().to_vec(), value));
            put("bufnr", number(file));
            put("name", Text(name));
            put("listed", listed.contains(&file).into());
            put("loaded", loads.into());
            put("changed", self.is_unsaved(file).into());
            put(
                "changedtick",
                Number(self.change_tick_of(file).unwrap_or(0)),
            );
            let popups: Vec<_> = shown.iter().filter(|shape| shape.file == file).collect();
            put(
                "hidden",
                (loads && windows.is_empty() && popups.is_empty()).into(),
            );
            put("linecount", number(count.max(1)));
            put("lnum", number(row));
            put(
                "windows",
                numbers(&windows.iter().map(|shape| shape.id).collect::<Vec<_>>()),
            );
            put(
                "popups",
                numbers(&popups.iter().map(|shape| shape.id).collect::<Vec<_>>()),
            );
            put("variables", Value::Dict(self.scope_of(b'b', file)));
            known.push(items.into());
        }
        Ok(known.into())
    }
    /// confirm(): which of the choices the user takes, or 0.
    fn confirmed(&self, asker: &dyn super::Asks, given: &[Value]) -> Result<i64> {
        let question = given[0].text()?;
        let choices = match text_at(given, 1)? {
            choices if choices.is_empty() => b"&Ok".to_vec(),
            choices => choices,
        };
        let usual = number_at(given, 2, 1)?;
        let (mut keys, mut letters) = (Vec::new(), Vec::new());
        for (at, choice) in choices.split(|&b| b == b'\n').enumerate() {
            let sign = choice.iter().position(|&b| b == b'&');
            let sign = sign.filter(|sign| sign + 1 < choice.len()).unwrap_or(0);
            let plain: Vec<u8> = choice.iter().copied().filter(|&b| b != b'&').collect();
            let Some(&letter) = plain.get(sign) else {
                continue;
            };
            let (open, close) = if usual == at as i64 + 1 {
                (b'[', b']')
            } else {
                (b'(', b')')
            };
            keys.extend(if keys.is_empty() { &b""[..] } else { b", " });
            keys.extend_from_slice(&plain[..sign]);
            keys.extend([open, letter, close]);
            keys.extend_from_slice(&plain[sign + 1..]);
            letters.push(letter.to_ascii_lowercase());
        }
        keys.extend(b": ");
        // The first letter is for Enter.
        let mut order = letters.clone();
        if let Some(at) = usize::try_from(usual.saturating_sub(1))
            .ok()
            .filter(|&at| at < order.len())
        {
            order.swap(0, at);
        }
        let answer = asker.choose(&question, &String::from_utf8_lossy(&keys), &order);
        let at = answer.and_then(|answer| letters.iter().position(|&letter| letter == answer));
        Ok(at.map_or(0, |at| at as i64 + 1))
    }
    fn exists(&mut self, what: &[u8], out: &mut dyn Write) -> Result<usize> {
        Ok(usize::from(match what {
            [] | b"##" => false,
            b"*" => return Err("E129: Function name required"),
            name if self.speaks_new() && super::vim9::is_global(self, name) => true,
            [b'&' | b'+', name @ ..] => {
                let scope = usize::from(matches!(name, [b'g' | b'l', b':', ..])) * 2;
                self.option_in(&name[..scope], &name[scope..]).is_some()
            }
            [b'$', name @ ..] => std::env::var_os(OsStr::from_bytes(name)).is_some(),
            [b'*', name @ ..] => {
                if is_known(name) {
                    return Ok(1);
                }
                let own = name.first().is_some_and(u8::is_ascii_uppercase)
                    || name.contains(&b'#')
                    || name.contains(&b':')
                    || own_script(name);
                let whole = self.function_name(name);
                let own = own && !self.hides_function(name);
                own && (self.functions.contains_key(&whole)
                    || name.contains(&b'#') && self.known_function(&whole, out)?.is_some())
            }
            [b'?', name @ ..] => is_known(name),
            [b':', name @ ..] => {
                // Vim's reference manual, exists(): 2 is for a whole name, and 3 for the start of
                // more than one of those that :command made.
                if name.first().is_some_and(u8::is_ascii_uppercase) {
                    let own = self.has_command(name);
                    if own > 0 || name != b"Next" {
                        return Ok(own);
                    }
                }
                let known = more::command(&mut &name[..]);
                let ours =
                    matches!(known, Some((what, _)) if !matches!(what, more::More::Refused(_)));
                let whole = more::is_whole(name);
                let first = super::commands::name_of(name).filter(|_| known.is_none());
                let whole = whole || first.is_some_and(|first| first.as_bytes() == name);
                let word = name.iter().all(|b| b.is_ascii_alphabetic());
                let here = ours || word && first.is_some();
                return Ok(usize::from(here) * (1 + usize::from(whole)));
            }
            [b'#', event @ ..] => self.has_event(event),
            name if name.iter().all(|b| is_name(b) || matches!(b, b':' | b'#')) => {
                self.has_variable(name) || self.is_own_name(name)
            }
            [b'0'..=b'9' | b'[', ..] => false,
            expression => {
                let found = self.whole_value(expression, out).is_ok();
                self.detail.clear();
                found
            }
        }))
    }
    fn about_maps(&mut self, name: &[u8], given: &[Value]) -> Result<Value> {
        let modes = text_at(given, 1)?;
        let modes = if modes.is_empty() {
            b"nxso".to_vec()
        } else {
            modes
        };
        let modes = modes.iter().flat_map(|mode| match mode {
            b'v' => b"xs".to_vec(),
            mode => vec![*mode],
        });
        let short = number_at(given, 2, 0)? != 0;
        let what = given[0].text()?;
        if name == b"hasmapto" {
            let mut modes = modes;
            return Ok(modes.any(|mode| self.maps_to(mode, &what)).into());
        }
        let keys = self.mapped_keys(&what);
        for mode in modes {
            let exact = name == b"maparg";
            if exact && number_at(given, 3, 0)? != 0 {
                match self.map_as_dict(mode, &keys, short) {
                    Some(map) => return Ok(map),
                    None => continue,
                }
            }
            if short {
                match self
                    .abbreviation(mode == b'c', &keys)
                    .filter(|_| mode != b'n')
                {
                    Some(own) => return Ok(Text(super::maps::plain_keys(&own.keys))),
                    None => continue,
                }
            }
            let Some((_, mapping)) = self.map_of(mode, &keys, exact) else {
                continue;
            };
            return Ok(Text(super::maps::plain_keys(&mapping.keys)));
        }
        Ok(match number_at(given, 3, 0)? {
            0 => Text(Vec::new()),
            _ => BTreeMap::new().into(),
        })
    }
}

/// Whether matchstrlist() and matchbufline() show what the groups of a pattern matched.
fn wants_groups(how: Option<&Value>) -> Result<bool> {
    let Some(Value::Dict(how)) = how else {
        return Ok(false);
    };
    match how.items.borrow().get(&b"submatches"[..]) {
        None => Ok(false),
        Some(Value::Special(special)) if special.is_truth() => {
            Ok(*special == super::value::Special::True)
        }
        Some(_) => Err("E475: Invalid value for argument submatches"),
    }
}

/// What inputlist() asks below its lines.
const CHOICE: &[u8] = b"Type number and <Enter> (q or empty cancels): ";

/// The identity of the first window.
pub(crate) const FIRST_WINDOW: usize = 1000;

/// How windows share a part of the screen: one has it, or parts are side by side, or one above
/// the other.
#[derive(Clone, Debug)]
pub enum Nest {
    Window(usize),
    Row(Vec<Nest>),
    Column(Vec<Nest>),
}

/// A window as functions of scripts see it.
#[derive(Clone, Debug, Default)]
pub struct Shape {
    pub id: usize,
    pub number: usize,
    pub page: usize,
    /// Whether it has the cursor, had it before, or has it when its page is shown.
    pub current: bool,
    pub last: bool,
    pub waits: bool,
    pub file: usize,
    pub height: usize,
    pub width: usize,
    /// The first line and the last one that it shows, its first column, and how many lines
    /// its text has.
    pub top: usize,
    /// How many rows for missing lines are on top of the first line.
    pub fill: usize,
    pub bottom: usize,
    pub left: usize,
    /// The columns or the rows of its first line that are above it.
    pub skip: usize,
    pub lines: usize,
    /// The cursor in the text and in the window.
    pub place: (usize, usize),
    pub cell: (usize, usize),
    /// Where it is on the screen, from 0, and how many columns are left of its text.
    pub corner: (usize, usize),
    /// Whether the row above that has its menus.
    pub bar: bool,
    pub margin: usize,
    /// The number of its argument list, and which file of it this is.
    pub arguments: (usize, usize),
    /// The folders of the window and of its page.
    pub folder: Folder,
    pub page_folder: Folder,
}
/// A key as getchar() or getcharstr() has it.
/// Which keys were held with a key: Vim's reference manual, getcharmod().
fn signs_of(key: &[u8]) -> i64 {
    match key {
        [0x80, 0xfc, signs, ..] => (*signs).into(),
        _ => 0,
    }
}
fn key_value(name: &[u8], key: Vec<u8>) -> Value {
    let plain = std::str::from_utf8(&key).ok().and_then(|key| {
        let mut all = key.chars();
        all.next().filter(|_| all.next().is_none())
    });
    match plain.filter(|_| name == b"getchar") {
        Some(c) => Number(u32::from(c).into()),
        None if key.is_empty() && name == b"getchar" => Number(0),
        None => Text(key),
    }
}
