//! The expressions of the script language: Vim's reference manual, eval.txt, expression-syntax.
use super::{
    functions::{Body, Function, Param, UNKNOWN},
    maps,
    script::{BAD_EXPRESSION, NO_OPTION, UNDEFINED},
    value::{constant, float_length, parsed, Callee, Dict, Shared, Value},
    Editor, Result,
};
use std::{collections::BTreeMap, ffi::OsStr, io::Write, os::unix::ffi::OsStrExt, rc::Rc};
use Value::{Float, Number, Text};

/// How deep parentheses and conditions go in each other.
const DEPTH: usize = 100;
/// How deep all expressions that run now go, with those of the functions that they call.
const WHOLE_DEPTH: usize = 1500;
const RECURSIVE: &str = "E1169: Expression too recursive:";
const NO_BRACKET: &str = "E111: Missing ']'";
const NO_PARENTHESIS: &str = "E110: Missing ')'";
const NO_LIST_END: &str = "E697: Missing end of List ']':";
const NO_LIST_COMMA: &str = "E696: Missing comma in List:";
const NO_DICT_END: &str = "E723: Missing end of Dictionary '}':";
const NO_DICT_COLON: &str = "E720: Missing colon in Dictionary:";
const NO_DICT_COMMA: &str = "E722: Missing comma in Dictionary:";
const TWICE: &str = "E721: Duplicate key in Dictionary:";
const NO_COLON: &str = "E109: Missing ':' after '?'";
const BAD_CALL: &str = "E116: Invalid arguments for function";
const NO_BLOBS: &str = "Blobs of Vim's script language are not here";
const NO_FLOAT_INDEX: &str = "E806: Using a Float as a String";
const NO_INDEX: &str = "E695: Cannot index a Funcref";
const NO_SPECIAL_INDEX: &str = "E909: Cannot index a special variable";
const NO_SLICE: &str = "E719: Cannot slice a Dictionary";
pub(crate) const NO_KEY: &str = "E716: Key not present in Dictionary:";
pub(crate) const OUTSIDE: &str = "E684: List index out of range:";

pub(crate) fn is_name(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || *b == b'_'
}
/// The name of a variable or a function, with the letter of its scope, or <SID> before it.
pub(crate) fn name<'a>(s: &mut &'a [u8]) -> &'a [u8] {
    let scope = match s {
        [b'a' | b'b' | b'g' | b'l' | b's' | b't' | b'v' | b'w', b':', ..] => 2,
        [b'<', b's' | b'S', ..] if own_script(s) => 5,
        _ => 0,
    };
    let count = s[scope..]
        .iter()
        .take_while(|b| is_name(b) || **b == b'#')
        .count();
    let (name, rest) = s.split_at(scope + count);
    *s = rest;
    name
}
/// Whether <SID> or <SNR> starts a text, whose names are those of a script.
pub(crate) fn own_script(s: &[u8]) -> bool {
    let start = s.get(..5).unwrap_or_default();
    start.eq_ignore_ascii_case(b"<sid>") || start.eq_ignore_ascii_case(b"<snr>")
}
fn blanks(s: &mut &[u8]) {
    *s = s.trim_ascii_start();
}

/// Reads an expression and has its value. The parts that a script does not get to are only
/// read, so that nothing is wrong with what they name.
struct Reader<'a, 'e> {
    s: &'a [u8],
    editor: &'e mut Editor,
    out: &'e mut dyn Write,
    idle: bool,
    depth: usize,
    /// Whether a point comes before the next part, which is no floating-point number then.
    joined: bool,
}

impl<'a> Reader<'a, '_> {
    fn next_is(&mut self, sign: &[u8]) -> bool {
        blanks(&mut self.s);
        let rest = self.s.strip_prefix(sign);
        self.s = rest.unwrap_or(self.s);
        rest.is_some()
    }
    fn unless<T>(&mut self, idle: bool, run: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let before = self.idle;
        self.idle |= idle;
        let result = run(self);
        self.idle = before;
        result
    }
    fn blame(&mut self, about: &[u8], error: &'static str) -> &'static str {
        self.editor.blame(about, error)
    }
    /// Go one level deeper. The caller comes back up if that went well.
    fn deeper(&mut self) -> Result<()> {
        self.depth += 1;
        self.editor.deep += 1;
        if self.depth > DEPTH || self.editor.deep > WHOLE_DEPTH {
            let s = self.s;
            return Err(self.blame(s, RECURSIVE));
        }
        Ok(())
    }
    fn whole(&mut self) -> Result<Value> {
        self.deeper()?;
        let value = self.either()?;
        let value = if self.next_is(b"??") {
            let yes = !self.idle && value.is_something();
            let other = self.unless(yes, Self::whole)?;
            if yes {
                value
            } else {
                other
            }
        } else if self.next_is(b"?") {
            let yes = !self.idle && value.is_true()?;
            let first = self.unless(!yes, Self::whole)?;
            if !self.next_is(b":") {
                return Err(NO_COLON);
            }
            let second = self.unless(yes, Self::whole)?;
            if yes {
                first
            } else {
                second
            }
        } else {
            value
        };
        self.depth -= 1;
        self.editor.deep -= 1;
        Ok(value)
    }
    fn either(&mut self) -> Result<Value> {
        let mut value = self.both()?;
        while self.next_is(b"||") {
            let yes = !self.idle && value.is_true()?;
            let other = self.unless(yes, Self::both)?;
            value = (yes || !self.idle && other.is_true()?).into();
        }
        Ok(value)
    }
    fn both(&mut self) -> Result<Value> {
        let mut value = self.compared()?;
        while self.next_is(b"&&") {
            let yes = !self.idle && value.is_true()?;
            let other = self.unless(!yes, Self::compared)?;
            value = (yes && !self.idle && other.is_true()?).into();
        }
        Ok(value)
    }
    fn compared(&mut self) -> Result<Value> {
        let left = self.shifted()?;
        blanks(&mut self.s);
        let signs: [&[u8]; 10] = [
            b"==", b"!=", b"=~", b"!~", b">=", b"<=", b">", b"<", b"isnot", b"is",
        ];
        let is_sign = |sign: &&&[u8]| {
            let rest = self.s.strip_prefix(**sign);
            // A name can start as a word does.
            rest.is_some_and(|rest| sign[0] != b'i' || !rest.first().is_some_and(is_name))
        };
        let Some(&sign) = signs.iter().find(is_sign) else {
            return Ok(left);
        };
        self.s = &self.s[sign.len()..];
        // The option ignorecase says what case means where the command does not.
        let any_case = match self.s.first() {
            Some(b'#') => Some(false),
            Some(b'?') => Some(true),
            _ => None,
        };
        self.s = &self.s[usize::from(any_case.is_some())..];
        let any_case = any_case.unwrap_or_else(|| self.editor.flag("ignorecase"));
        let right = self.shifted()?;
        if self.idle {
            return Ok(Number(0));
        }
        Ok(match sign {
            b"=~" | b"!~" => {
                let (text, pattern) = (left.text()?, right.text()?);
                let found = self.editor.matches(&text, &pattern, any_case)?;
                found == (sign == b"=~")
            }
            b"is" => left.is(&right, any_case)?,
            b"isnot" => !left.is(&right, any_case)?,
            sign => left.compare(sign, &right, any_case)?,
        }
        .into())
    }
    fn shifted(&mut self) -> Result<Value> {
        let mut value = self.sum()?;
        loop {
            let left = match () {
                () if self.next_is(b"<<") => true,
                () if self.next_is(b">>") => false,
                () => return Ok(value),
            };
            let by = self.sum()?;
            if !self.idle {
                let (n, by) = (value.number()? as u64, by.number()?);
                let by = u32::try_from(by)
                    .map_err(|_| "E1283: Bitshift amount must be a positive number")?;
                let shifted = if left {
                    n.checked_shl(by)
                } else {
                    n.checked_shr(by)
                };
                value = Number(shifted.unwrap_or(0) as i64);
            }
        }
    }
    fn sum(&mut self) -> Result<Value> {
        let mut value = self.product()?;
        loop {
            if self.next_is(b"..") || self.next_is(b".") {
                self.joined = true;
                let other = self.product()?;
                if !self.idle {
                    let mut text = match value {
                        Text(text) => text,
                        value => value.text()?,
                    };
                    text.extend(other.text()?);
                    value = Text(text);
                }
            } else if self.next_is(b"+") {
                value = self.worked(value, b'+', Self::product)?;
            } else if !self.s.starts_with(b"->") && self.next_is(b"-") {
                value = self.worked(value, b'-', Self::product)?;
            } else {
                return Ok(value);
            }
        }
    }
    fn worked(
        &mut self,
        value: Value,
        sign: u8,
        next: fn(&mut Self) -> Result<Value>,
    ) -> Result<Value> {
        let other = next(self)?;
        match self.idle {
            true => Ok(Number(0)),
            false => value.with(sign, &other),
        }
    }
    fn product(&mut self) -> Result<Value> {
        let mut value = self.single()?;
        loop {
            blanks(&mut self.s);
            let Some(&sign @ (b'*' | b'/' | b'%')) = self.s.first() else {
                return Ok(value);
            };
            self.s = &self.s[1..];
            value = self.worked(value, sign, Self::single)?;
        }
    }
    fn single(&mut self) -> Result<Value> {
        blanks(&mut self.s);
        let joined = std::mem::take(&mut self.joined);
        self.deeper()?;
        let value = match self.s {
            [sign @ (b'!' | b'-' | b'+'), rest @ ..] => {
                self.s = rest;
                match (sign, self.single()?) {
                    _ if self.idle => Number(0),
                    (b'!', Float(x)) => Float(f64::from(u8::from(x == 0.0))),
                    (b'!', other) => (!other.is_true()?).into(),
                    (b'-', Float(x)) => Float(-x),
                    (b'-', other) => Number(other.number()?.wrapping_neg()),
                    (_, Float(x)) => Float(x),
                    (_, other) => Number(other.number()?),
                }
            }
            _ => {
                let value = self.primary(joined)?;
                self.parts(value)?
            }
        };
        self.depth -= 1;
        self.editor.deep -= 1;
        Ok(value)
    }
    fn primary(&mut self, joined: bool) -> Result<Value> {
        Ok(match self.s {
            [b'(', rest @ ..] => {
                self.s = rest;
                let value = self.whole()?;
                if !self.next_is(b")") {
                    return Err(NO_PARENTHESIS);
                }
                value
            }
            [b'"' | b'\'', ..] => Text(self.quoted()?),
            [b'0', b'z' | b'Z', ..] => return Err(NO_BLOBS),
            [b'0'..=b'9', ..] => match float_length(self.s).filter(|_| !joined) {
                Some(length) => {
                    let (digits, rest) = self.s.split_at(length);
                    self.s = rest;
                    Float(parsed(digits))
                }
                None => {
                    let number = constant(&mut self.s).ok_or(BAD_EXPRESSION)?;
                    // Measured: 1e5 and 1.5e are no numbers of either kind.
                    match self.s.first() {
                        Some(b'e' | b'E') => return Err(BAD_EXPRESSION),
                        _ => Number(number),
                    }
                }
            },
            [b'$', rest @ ..] => {
                let count = rest.iter().take_while(|b| is_name(b)).count();
                self.s = &rest[count..];
                let value = std::env::var_os(OsStr::from_bytes(&rest[..count]));
                Text(value.map_or(Vec::new(), |value| value.as_bytes().to_vec()))
            }
            [b'&', rest @ ..] => {
                let scope = usize::from(matches!(rest, [b'g' | b'l', b':', ..])) * 2;
                let count = rest[scope..].iter().take_while(|b| is_name(b)).count();
                self.s = &rest[scope + count..];
                let name = &rest[scope..scope + count];
                match self.idle {
                    true => Number(0),
                    false => match self.editor.option_in(&rest[..scope], name) {
                        Some(value) => value,
                        None => return Err(self.blame(name, NO_OPTION)),
                    },
                }
            }
            [b'@', register, rest @ ..] => {
                self.s = rest;
                Text(self.editor.register_text(*register))
            }
            [b'[', rest @ ..] => {
                self.s = rest;
                self.list()?
            }
            [b'{', ..] => match self.lambda()? {
                Some(lambda) => lambda,
                None => {
                    self.s = &self.s[1..];
                    self.dictionary(false)?
                }
            },
            [b'#', b'{', rest @ ..] => {
                self.s = rest;
                self.dictionary(true)?
            }
            [b, ..] if b.is_ascii_alphabetic() || *b == b'_' || own_script(self.s) => {
                let name = name(&mut self.s);
                if self.s.starts_with(b"(") {
                    let given = self.arguments(name, Vec::new())?;
                    match self.idle {
                        true => Number(0),
                        false => self.editor.call_named(name, given, self.out)?,
                    }
                } else if self.idle {
                    Number(0)
                } else {
                    match self.editor.variable(name) {
                        Some(value) => value,
                        None => return Err(self.blame(name, UNDEFINED)),
                    }
                }
            }
            _ => return Err(BAD_EXPRESSION),
        })
    }
    fn list(&mut self) -> Result<Value> {
        let mut items = Vec::new();
        while !self.next_is(b"]") {
            if self.s.is_empty() {
                return Err(self.blame(b"", NO_LIST_END));
            }
            items.push(self.whole()?);
            if !self.next_is(b",") && !self.s.starts_with(b"]") {
                let s = self.s;
                return Err(match s {
                    [] => self.blame(s, NO_LIST_COMMA),
                    _ => self.blame(s, NO_LIST_COMMA),
                });
            }
        }
        Ok(items.into())
    }
    fn dictionary(&mut self, literal: bool) -> Result<Value> {
        let mut items = BTreeMap::new();
        while !self.next_is(b"}") {
            if self.s.is_empty() {
                return Err(self.blame(b"", NO_DICT_END));
            }
            let quoted = matches!(self.s.first(), Some(b'\'' | b'"'));
            let key = if literal && !quoted {
                let part = |b: &&u8| is_name(b) || **b == b'-';
                let count = self.s.iter().take_while(part).count();
                let (key, rest) = self.s.split_at(count);
                self.s = rest;
                Text(key.to_vec())
            } else {
                self.whole()?
            };
            if !self.next_is(b":") {
                let s = self.s;
                return Err(self.blame(s, NO_DICT_COLON));
            }
            let key = if self.idle { Vec::new() } else { key.text()? };
            let value = self.whole()?;
            if !self.idle && items.contains_key(&key) {
                return Err(self.blame(&[b"\"", &key[..], b"\""].concat(), TWICE));
            }
            items.insert(key, value);
            if !self.next_is(b",") && !self.s.starts_with(b"}") {
                let s = self.s;
                return Err(match s {
                    _ => self.blame(s, NO_DICT_COMMA),
                });
            }
        }
        Ok(items.into())
    }
    /// A function without a name, if one starts here: Vim's reference manual, lambda.
    fn lambda(&mut self) -> Result<Option<Value>> {
        let mut s = &self.s[1..];
        let (mut params, mut more) = (Vec::new(), false);
        loop {
            blanks(&mut s);
            if let Some(rest) = s.strip_prefix(b"...") {
                (more, s) = (true, rest);
            } else {
                let count = s.iter().take_while(|b| is_name(b)).count();
                if count > 0 {
                    let (name, usual) = (s[..count].to_vec(), None);
                    params.push(Param { name, usual });
                }
                s = &s[count..];
            }
            blanks(&mut s);
            match s {
                [b',', rest @ ..] if !params.is_empty() => s = rest,
                [b'-', b'>', rest @ ..] => {
                    s = rest;
                    break;
                }
                _ => return Ok(None),
            }
        }
        self.s = s;
        self.unless(true, Self::whole)?;
        let body = &s[..s.len() - self.s.len()];
        if !self.next_is(b"}") {
            return Err(BAD_EXPRESSION);
        }
        if self.idle {
            return Ok(Some(Number(0)));
        }
        let name = self.editor.name_lambda();
        let function = Function {
            params,
            more,
            body: Body::Expression(body.to_vec()),
            script: self.editor.script,
            outer: self.editor.frames.last().cloned(),
            ..Function::named(&name)
        };
        Ok(Some(Value::Function(Rc::new(Callee {
            name,
            function: Some(Rc::new(function)),
            given: Vec::new(),
            own: None,
        }))))
    }
    /// The items, the entries, and the calls after a value.
    fn parts(&mut self, mut value: Value) -> Result<Value> {
        // The dictionary that a function comes from is its "self".
        let mut own: Option<Rc<Dict>> = None;
        loop {
            value = match self.s {
                [b'[', ..] => {
                    let from = value.clone();
                    let item = self.item(value)?;
                    own = entry_of(&from, &item);
                    item
                }
                [b'(', ..] if self.idle => {
                    self.arguments(b"", Vec::new())?;
                    Number(0)
                }
                [b'(', ..] => {
                    let Value::Function(callee) = &value else {
                        return Ok(value);
                    };
                    let callee = callee.clone();
                    let given = self.arguments(&callee.name, Vec::new())?;
                    self.editor.call(&callee, given, own.take(), self.out)?
                }
                [b'.', b, ..] if is_name(b) && matches!(value, Value::Dict(_)) => {
                    let Value::Dict(dict) = &value else {
                        return Ok(value);
                    };
                    let rest = &self.s[1..];
                    let count = rest.iter().take_while(|b| is_name(b)).count();
                    let found = dict.items.borrow().get(&rest[..count]).cloned();
                    self.s = &rest[count..];
                    let Some(item) = found else {
                        return Err(self.blame(&quoted(&rest[..count]), NO_KEY));
                    };
                    own = entry_of(&value, &item);
                    item
                }
                [b'-', b'>', rest @ ..] => {
                    self.s = rest.trim_ascii_start();
                    if self.s.starts_with(b"{") {
                        let Some(lambda) = self.lambda()? else {
                            return Err(BAD_EXPRESSION);
                        };
                        let given = self.arguments(b"<lambda>", vec![value])?;
                        match (&lambda, self.idle) {
                            (Value::Function(callee), false) => {
                                self.editor.call(callee, given, None, self.out)?
                            }
                            _ => Number(0),
                        }
                    } else {
                        let name = name(&mut self.s);
                        if !self.s.starts_with(b"(") {
                            return Err(self.blame(name, "E107: Missing parentheses:"));
                        }
                        let given = self.arguments(name, vec![value])?;
                        match self.idle {
                            true => Number(0),
                            false => self.editor.call_named(name, given, self.out)?,
                        }
                    }
                }
                _ => break,
            };
        }
        // Without a call it stays with its dictionary.
        if let (Value::Function(callee), Some(own)) = (&value, own) {
            let binds = callee.own.is_none() && self.editor.is_of_dict(callee);
            if binds {
                let callee = Callee {
                    own: Some(own),
                    ..(**callee).clone()
                };
                return Ok(Value::Function(Rc::new(callee)));
            }
        }
        Ok(value)
    }
    /// What comes between the parentheses of a call.
    fn arguments(&mut self, name: &[u8], mut given: Vec<Value>) -> Result<Vec<Value>> {
        self.s = &self.s[1..];
        let before = given.len();
        while !self.next_is(b")") {
            if given.len() > before && !self.next_is(b",") {
                return Err(self.blame(name, BAD_CALL));
            }
            if given.len() > before && self.next_is(b")") {
                break;
            }
            given.push(self.whole()?);
        }
        Ok(given)
    }
    /// An item or some items of a value: Vim's reference manual, expr-[] and expr-[:].
    fn item(&mut self, value: Value) -> Result<Value> {
        self.s = &self.s[1..];
        let first = match self.next_is(b":") {
            true => None,
            false => Some(self.whole()?),
        };
        let many = first.is_none() || self.next_is(b":");
        let last = match many && !self.next_is(b"]") {
            true => Some(self.whole()?),
            false => None,
        };
        let closed = many && last.is_none();
        if !closed && !self.next_is(b"]") {
            return Err(NO_BRACKET);
        }
        if self.idle {
            return Ok(Number(0));
        }
        let from = match &first {
            Some(first) if !matches!(value, Value::Dict(_)) => first.number()?,
            _ => 0,
        };
        let to = last.map_or(Ok(-1), |last| last.number())?;
        let at = |n: i64, length: usize| if n < 0 { n + length as i64 } else { n };
        match value {
            Value::Dict(_) if many => Err(NO_SLICE),
            Value::Dict(dict) => {
                let key = first.unwrap_or(Number(0)).text()?;
                let found = dict.items.borrow().get(&key).cloned();
                found.ok_or_else(|| self.blame(&quoted(&key), NO_KEY))
            }
            Value::List(list) => {
                let items = list.items.borrow();
                let start = at(from, items.len());
                if !many {
                    let item = usize::try_from(start).ok().and_then(|at| items.get(at));
                    return item
                        .cloned()
                        .ok_or_else(|| self.blame(from.to_string().as_bytes(), OUTSIDE));
                }
                let (start, end) = (start.max(0) as usize, at(to, items.len()) + 1);
                let end = end.clamp(0, items.len() as i64) as usize;
                let some = items.get(start..end.max(start)).unwrap_or_default();
                Ok(some.to_vec().into())
            }
            Value::Function(_) => Err(NO_INDEX),
            Value::Special(_) => Err(NO_SPECIAL_INDEX),
            Float(_) => Err(NO_FLOAT_INDEX),
            value => {
                let text = value.text()?;
                if !many {
                    let byte = usize::try_from(from).ok().and_then(|at| text.get(at));
                    return Ok(Text(byte.map_or(Vec::new(), |&b| vec![b])));
                }
                let start = at(from, text.len()).max(0) as usize;
                let end = (at(to, text.len()) + 1).clamp(0, text.len() as i64) as usize;
                Ok(text.get(start..end.max(start)).unwrap_or_default().into())
            }
        }
    }
    /// A text between quotation marks: Vim's reference manual, expr-quote.
    fn quoted(&mut self) -> Result<Vec<u8>> {
        let (text, rest) = read_quoted(self.s)?;
        self.s = rest;
        Ok(text)
    }
}

fn quoted(key: &[u8]) -> Vec<u8> {
    [b"\"", key, b"\""].concat()
}
/// The dictionary that a function came from.
fn entry_of(from: &Value, item: &Value) -> Option<Rc<Dict>> {
    match (from, item) {
        (Value::Dict(dict), Value::Function(_)) => Some(dict.clone()),
        _ => None,
    }
}

fn read_quoted(s: &[u8]) -> Result<(Vec<u8>, &[u8])> {
    let (quote, mut rest) = s.split_first().ok_or(BAD_EXPRESSION)?;
    let missing = match quote {
        b'"' => "E114: Missing double quote:",
        _ => "E115: Missing single quote:",
    };
    let mut text = Vec::new();
    loop {
        let (b, tail) = rest.split_first().ok_or(missing)?;
        rest = tail;
        if b == quote {
            if *quote == b'"' || !tail.starts_with(b"'") {
                break;
            }
            text.push(b'\'');
            rest = &tail[1..];
        } else if *b == b'\\' && *quote == b'"' {
            let (b, tail) = rest.split_first().ok_or(missing)?;
            rest = tail;
            let code = |radix, most| {
                let digits = tail.iter().take(most);
                let digits = digits.map_while(|b| char::from(*b).to_digit(radix));
                digits.fold((0, 0), |(n, count), d| (n * radix + d, count + 1))
            };
            match b {
                b'n' => text.push(b'\n'),
                b't' => text.push(b'\t'),
                b'r' => text.push(b'\r'),
                b'e' => text.push(27),
                b'b' => text.push(8),
                b'f' => text.push(12),
                b'0'..=b'7' => {
                    let (n, count) = code(8, 2);
                    let first = u32::from(b - b'0');
                    text.push((first * 8u32.pow(count) + n) as u8);
                    rest = &tail[count as usize..];
                }
                b'x' | b'X' if code(16, 2).1 > 0 => {
                    let (n, count) = code(16, 2);
                    text.push(n as u8);
                    rest = &tail[count as usize..];
                }
                b'u' | b'U' if code(16, 8).1 > 0 => {
                    let (n, count) = code(16, if *b == b'u' { 4 } else { 8 });
                    let c = char::from_u32(n).ok_or(BAD_EXPRESSION)?;
                    text.extend(c.to_string().bytes());
                    rest = &tail[count as usize..];
                }
                b'<' => {
                    let end = tail.iter().take(16).position(|&b| b == b'>');
                    let key =
                        end.and_then(|end| maps::named(std::str::from_utf8(&tail[..end]).ok()?));
                    match (key, end) {
                        (Some(key), Some(end)) => {
                            text.extend(key);
                            rest = &tail[end + 1..];
                        }
                        _ => text.push(b'<'),
                    }
                }
                b => text.push(*b),
            }
        } else {
            text.push(*b);
        }
    }
    Ok((text, rest))
}

impl Editor {
    /// The value of an expression, and what comes after it. What its functions print goes to
    /// `out`.
    pub(crate) fn evaluate<'a>(
        &mut self,
        s: &'a [u8],
        idle: bool,
        out: &mut dyn Write,
    ) -> Result<(Value, &'a [u8])> {
        self.detail.clear();
        let deep = self.deep;
        let mut reader = Reader {
            s,
            editor: self,
            out,
            idle,
            depth: 0,
            joined: false,
        };
        let lines = reader.editor.buffer.len();
        let value = reader.whole();
        let rest = reader.s;
        self.deep = deep;
        // Only the commands of a function say how many lines came or went.
        self.quiet |= self.buffer.len() != lines;
        match value {
            Ok(value) => {
                self.detail.clear();
                Ok((value, rest))
            }
            Err(error) if error == BAD_EXPRESSION || error.contains("quote:") => {
                let about = if error == BAD_EXPRESSION { s } else { rest };
                Err(self.blame(about, error))
            }
            Err(error) => Err(error),
        }
    }
    /// The value of an expression that is the whole text.
    pub(crate) fn whole_value(&mut self, s: &[u8], out: &mut dyn Write) -> Result<Value> {
        let (value, rest) = self.evaluate(s, false, out)?;
        match rest.trim_ascii_start() {
            [] => Ok(value),
            rest => Err(self.blame(rest, "Trailing characters")),
        }
    }
    /// What an expression puts in a text: each item of a list is a line.
    pub fn text_made(&mut self, expression: &[u8], out: &mut dyn Write) -> Result<Vec<u8>> {
        let value = self.whole_value(expression, out)?;
        let Value::List(list) = value else {
            return value.text();
        };
        let mut all = Vec::new();
        for item in list.items.borrow().iter() {
            all.extend(item.text()?);
            all.push(b'\n');
        }
        Ok(all)
    }
    /// The text of an expression in the value of an option, or what is wrong with it.
    pub fn text_of(&mut self, expression: &[u8]) -> Result<Vec<u8>> {
        let value = self.whole_value(expression, &mut std::io::sink())?;
        match value {
            Value::List(_) | Value::Dict(_) => value.written(),
            value => value.text(),
        }
    }
    /// Whether a pattern is in a text, with magic as if by default.
    pub(crate) fn matches(&mut self, text: &[u8], pattern: &[u8], any_case: bool) -> Result<bool> {
        let pattern = self.script_pattern(pattern, any_case)?;
        Ok(pattern.find_text(text, 0)?.is_some())
    }
    /// A pattern of an expression, which the option magic changes nothing about.
    pub(crate) fn script_pattern(
        &mut self,
        pattern: &[u8],
        any_case: bool,
    ) -> Result<Rc<super::pattern::Pattern>> {
        // Those with a place of the text or the last replacement in them are never the same.
        let still = !pattern.contains(&b'~') && !pattern.windows(2).any(|part| part == b"\\%");
        let same = |(known, case, _): &(Vec<u8>, bool, _)| known == pattern && *case == any_case;
        if let Some((.., known)) = self.known_patterns.iter().find(|known| same(known)) {
            return Ok(known.clone());
        }
        let made = Rc::new(self.compile_with(pattern, Some(any_case), true)?);
        if still {
            if self.known_patterns.len() >= 16 {
                self.known_patterns.remove(0);
            }
            let known = (pattern.to_vec(), any_case, made.clone());
            self.known_patterns.push(known);
        }
        Ok(made)
    }

    /// Call a function by its name, which can also be that of a variable that holds one.
    pub(crate) fn call_named(
        &mut self,
        name: &[u8],
        given: Vec<Value>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let builtin = name.first().is_some_and(u8::is_ascii_lowercase)
            && !name.contains(&b':')
            && !name.contains(&b'#');
        // One of the user's own has a capital, so that a name of Vim's is never a variable but
        // for the arguments of a function without a name.
        if let Some(Value::Function(callee)) = self.variable(name) {
            return self.call(&callee, given, None, out);
        }
        if builtin {
            return self.builtin(name, given, out);
        }
        let whole = self.function_name(name);
        match self.find_function(&whole, out)? {
            Some(function) => self.run_function(&function, given, None, out),
            None => Err(self.blame(name, UNKNOWN)),
        }
    }
    /// Call what a variable holds, with the dictionary that it was found in.
    pub(crate) fn call(
        &mut self,
        callee: &Callee,
        given: Vec<Value>,
        own: Option<Rc<Dict>>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let given = match callee.given.is_empty() {
            true => given,
            false => callee.given.iter().cloned().chain(given).collect(),
        };
        let own = callee.own.clone().or(own);
        if let Some(function) = &callee.function {
            return self.run_function(&function.clone(), given, own, out);
        }
        if let Some(function) = self.find_function(&callee.name, out)? {
            return self.run_function(&function, given, own, out);
        }
        if callee.name.first().is_some_and(u8::is_ascii_lowercase) && !callee.name.contains(&b'#') {
            return self.builtin(&callee.name, given, out);
        }
        Err(self.blame(&callee.name, UNKNOWN))
    }
    /// Call a function that an argument has: a Funcref, or the name of a function.
    pub(crate) fn call_value(
        &mut self,
        value: &Value,
        given: Vec<Value>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        match value {
            Value::Function(callee) => self.call(&callee.clone(), given, None, out),
            name => {
                let name = name.text()?;
                self.call_named(&name, given, out)
            }
        }
    }

    /// The place that a command changes, from the start of a text: a variable, or an item in
    /// what it holds.
    pub(crate) fn target(&mut self, s: &mut &[u8], out: &mut dyn Write) -> Result<Target> {
        let name = name(s).to_vec();
        if name.is_empty() {
            return Err(self.blame(s, BAD_EXPRESSION));
        }
        let (whole, mut steps, mut dotted) = (*s, Vec::new(), false);
        loop {
            match s {
                [b'.', b, ..] if is_name(b) => {
                    dotted = true;
                    let count = s[1..].iter().take_while(|b| is_name(b)).count();
                    steps.push(Step::Item(Text(s[1..=count].to_vec())));
                    *s = &s[count + 1..];
                }
                [b'[', rest @ ..] => {
                    dotted = false;
                    let mut rest = rest.trim_ascii_start();
                    let first = match rest.first() {
                        Some(b':') => None,
                        _ => {
                            let (value, tail) = self.evaluate(rest, false, out)?;
                            rest = tail.trim_ascii_start();
                            Some(value)
                        }
                    };
                    if let Some(tail) = rest.strip_prefix(b":") {
                        rest = tail.trim_ascii_start();
                        let last = match rest.first() {
                            Some(b']') => None,
                            _ => {
                                let (value, tail) = self.evaluate(rest, false, out)?;
                                rest = tail.trim_ascii_start();
                                Some(value.number()?)
                            }
                        };
                        let first = first.map_or(Ok(0), |first| first.number())?;
                        steps.push(Step::Items(first, last));
                    } else {
                        steps.extend(first.map(Step::Item));
                    }
                    *s = rest.strip_prefix(b"]").ok_or(NO_BRACKET)?;
                }
                _ => {
                    let text = [&name, whole].concat();
                    return Ok(Target {
                        name,
                        steps,
                        text,
                        dotted,
                    });
                }
            }
        }
    }
}

/// What a command changes.
#[derive(Debug)]
pub(crate) struct Target {
    pub name: Vec<u8>,
    pub steps: Vec<Step>,
    /// All that is there from the name on, and whether a dot is before the last step.
    pub text: Vec<u8>,
    pub dotted: bool,
}
#[derive(Debug)]
pub(crate) enum Step {
    Item(Value),
    Items(i64, Option<i64>),
}

/// The place of an item of a list by its number, which counts from the end below 0.
pub(crate) fn place_of(n: i64, length: usize) -> Option<usize> {
    let at = if n < 0 { n + length as i64 } else { n };
    usize::try_from(at).ok().filter(|&at| at < length)
}

/// An empty dictionary for the variables of a scope.
pub(crate) fn no_variables() -> Rc<Dict> {
    Shared::new(BTreeMap::new())
}
