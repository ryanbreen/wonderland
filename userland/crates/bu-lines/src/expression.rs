//! The expressions of the script language: Vim's reference manual, eval.txt, expression-syntax.
use super::{
    functions::{Body, Function, Param, UNKNOWN},
    maps,
    script::{BAD_EXPRESSION, BAD_INNER, NO_OPTION, UNDEFINED},
    value::{
        between, blob, constant, counted, fits, float_length, parsed, Callee, Dict, Shared, Value,
    },
    Editor, Result,
};
use std::{
    borrow::Cow, collections::BTreeMap, ffi::OsStr, io::Write, os::unix::ffi::OsStrExt, rc::Rc,
};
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
const BAD_CALL: &str = "E116: Invalid arguments for function %s";
/// The message after an expression that is not there, which only the ones around it name.
const NOTHING: &str = "";
const NO_NAME: &str = "E112: Option name missing:";
const NO_PARENTHESES: &str = "E107: Missing parentheses:";
const BLANK_BEFORE: &str = "E274: No white space allowed before parenthesis";
const NO_CALL: &str = "E1085: Not a callable type:";
const NO_METHOD: &str = "E1275: String or function required for ->(expr)";
const NO_FUNCTION: &str = "E718: Funcref required";
pub(crate) const SAME_NAME: &str = "E853: Duplicate argument name:";
const NO_BLOCK_START: &str = "E1278: Stray '}' without a matching '{':";
const NO_BLOCK_END: &str = "E1279: Missing '}':";
const NO_SHIFT: &str = "E1282: Bitshift operands must be numbers";
const BAD_SHIFT: &str = "E1283: Bitshift amount must be a positive number";
const BAD_BLOB: &str = "E973: Blob literal should have an even number of hex characters";
pub(crate) const BLOB_OUTSIDE: &str = "E979: Blob index out of range:";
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
    *s = after_blanks(s);
}
/// What comes after the blanks of a line. A line break ends the command that has it.
pub(crate) fn after_blanks(s: &[u8]) -> &[u8] {
    let blank = |b: &&u8| b.is_ascii_whitespace() && **b != b'\n';
    &s[s.iter().take_while(blank).count()..]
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
    /// Whether the first call is that of :call, which an error names without what follows it.
    called: bool,
    /// Whether a part of it was read. Measured: from then on a line break before a value, and
    /// before what closes brackets, is a blank.
    begun: bool,
}

impl<'a> Reader<'a, '_> {
    fn next_is(&mut self, sign: &[u8]) -> bool {
        blanks(&mut self.s);
        let rest = self.s.strip_prefix(sign);
        self.s = rest.unwrap_or(self.s);
        rest.is_some()
    }
    /// The same for what closes brackets, which can be on a line of its own.
    fn closes(&mut self, sign: &[u8]) -> bool {
        self.s = self.s.trim_ascii_start();
        self.next_is(sign)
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
        let any_case = any_case.unwrap_or_else(|| {
            let of_numbers = matches!(left, Number(_)) && !sign.contains(&b'~');
            !of_numbers && self.editor.flag("ignorecase")
        });
        let right = self.shifted()?;
        if self.idle {
            return Ok(Number(0));
        }
        Ok(match sign {
            b"=~" | b"!~"
                if matches!(left.kind(), 2..=4 | 10) | matches!(right.kind(), 2..=4 | 10) =>
            {
                left.compare(sign, &right, any_case)?
            }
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
                let (Number(n), Number(by)) = (value, by) else {
                    return Err(NO_SHIFT);
                };
                let n = n as u64;
                let by = u64::try_from(by).map_err(|_| BAD_SHIFT)?;
                let by = u32::try_from(by).unwrap_or(u32::MAX);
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
            blanks(&mut self.s);
            if self.arrow() {
                return Ok(value);
            }
            if self.next_is(b"..") || self.next_is(b".") {
                self.joined = true;
                if !self.idle && !matches!(value, Text(_)) {
                    // Measured: what is wrong with the first one is said first.
                    value = Text(value.text()?);
                }
                let other = self.product()?;
                if !self.idle {
                    let mut text = match value {
                        Text(text) => text,
                        value => value.text()?,
                    };
                    let other = other.text()?;
                    fits(text.len().saturating_add(other.len()))?;
                    text.extend(other);
                    value = Text(text);
                }
            } else if self.next_is(b"+") {
                if !self.idle && !matches!(value, Value::List(_) | Value::Blob(_) | Float(_)) {
                    value.number()?;
                }
                value = self.worked(value, b'+', Self::product)?;
            } else if self.next_is(b"-") {
                if !self.idle && !matches!(value, Float(_)) {
                    value.number()?;
                }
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
        if std::mem::replace(&mut self.begun, true) {
            self.s = self.s.trim_ascii_start();
        }
        let joined = std::mem::take(&mut self.joined);
        self.deeper()?;
        let start = self.s;
        while let [b'!' | b'-' | b'+', rest @ ..] = self.s {
            self.s = after_blanks(rest);
        }
        let signs = &start[..start.len() - self.s.len()];
        let is_sign = |b: &&u8| matches!(b, b'!' | b'-' | b'+');
        let mut signs = signs.iter().rev().filter(is_sign).peekable();
        let digit = self.s.first().is_some_and(u8::is_ascii_digit);
        let mut value = self.primary(joined)?;
        if digit && self.arrow() {
            // Measured: the sign of a number belongs to it.
            while let Some(sign) = signs.next_if(|sign| **sign != b'!') {
                value = self.signed(*sign, value)?;
            }
        }
        value = self.parts(value)?;
        for sign in signs {
            value = self.signed(*sign, value)?;
        }
        self.depth -= 1;
        self.editor.deep -= 1;
        Ok(value)
    }
    fn signed(&self, sign: u8, value: Value) -> Result<Value> {
        Ok(match (sign, value) {
            _ if self.idle => Number(0),
            (b'!', Float(x)) => Float(f64::from(u8::from(x == 0.0))),
            (b'!', other) => (!other.is_true()?).into(),
            (b'-', Float(x)) => Float(-x),
            (b'-', other) => Number(other.number()?.wrapping_neg()),
            (_, Float(x)) => Float(x),
            (_, other) => Number(other.number()?),
        })
    }
    /// Whether a function comes that gets the value before it.
    fn arrow(&self) -> bool {
        after_blanks(self.s).starts_with(b"->")
    }
    fn primary(&mut self, joined: bool) -> Result<Value> {
        Ok(match self.s {
            [b'(', rest @ ..] => {
                self.s = rest;
                let value = self.whole()?;
                if !self.closes(b")") {
                    return Err(NO_PARENTHESIS);
                }
                value
            }
            [b'"' | b'\'', ..] => Text(self.quoted()?),
            [b'$', quote @ (b'"' | b'\''), rest @ ..] => {
                self.s = rest;
                Text(self.filled(Some(*quote))?)
            }
            [b'0', b'z' | b'Z', rest @ ..] => {
                self.s = rest;
                blob(self.bytes()?)
            }
            [b'0'..=b'9', ..] => match float_length(self.s).filter(|_| !joined) {
                Some(length) => {
                    let (digits, rest) = self.s.split_at(length);
                    self.s = rest;
                    Float(parsed(digits))
                }
                None => {
                    let start = self.s;
                    let number = constant(&mut self.s).ok_or(BAD_EXPRESSION)?;
                    if self.s.first().is_some_and(u8::is_ascii_alphabetic) {
                        // Measured: 1abc and 1.5e are no numbers of either kind.
                        self.s = start;
                        return Err(BAD_EXPRESSION);
                    }
                    Number(number)
                }
            },
            [b'$', rest @ ..] => {
                let count = rest.iter().take_while(|b| is_name(b)).count();
                if count == 0 {
                    return Err(NOTHING);
                }
                self.s = &rest[count..];
                let value = std::env::var_os(OsStr::from_bytes(&rest[..count]));
                Text(value.map_or(Vec::new(), |value| value.as_bytes().to_vec()))
            }
            [b'&', rest @ ..] => {
                let scope = usize::from(matches!(rest, [b'g' | b'l', b':', ..])) * 2;
                let count = rest[scope..].iter().take_while(|b| is_name(b)).count();
                if count == 0 {
                    let whole = self.s;
                    return Err(self.blame(whole, NO_NAME));
                }
                self.s = &rest[scope + count..];
                let name = &rest[scope..scope + count];
                match self.idle {
                    true => Number(0),
                    false => match self.editor.read_option(&rest[..scope], name) {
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
                let whole = self.s;
                let name = Cow::Borrowed(name(&mut self.s));
                self.named(name, whole)?
            }
            [] => return Err(NOTHING),
            _ => return Err(BAD_EXPRESSION),
        })
    }
    /// The variable or the call that starts with a name, of which this much was read.
    fn named(&mut self, mut name: Cow<[u8]>, whole: &[u8]) -> Result<Value> {
        if self.s.starts_with(b"{") {
            let filled = name.to_mut();
            self.editor
                .fill_name(filled, &mut self.s, self.idle, self.out)?;
        }
        if name.is_empty() {
            return Err(BAD_EXPRESSION);
        }
        let called = std::mem::take(&mut self.called);
        if after_blanks(self.s).starts_with(b"(") {
            self.s = after_blanks(self.s);
            if called && (name.starts_with(b"s:") || own_script(&name)) {
                // Measured: :call names the function as :function does.
                name = Cow::Owned(self.editor.function_name(&name));
            }
            let about = if called { &name[..] } else { whole };
            let given = self.arguments(about, Vec::new())?;
            match self.idle {
                true => Ok(Number(0)),
                false => self.editor.call_named(&name, given, self.out),
            }
        } else if self.idle {
            Ok(Number(0))
        } else {
            let value = self.editor.variable_or_loaded(&name, self.out)?;
            value.ok_or_else(|| self.blame(&name, UNDEFINED))
        }
    }
    /// The digits of a blob. Vim's reference manual, blob-literal: a dot can be between bytes.
    fn bytes(&mut self) -> Result<Vec<u8>> {
        let digit = |b: Option<&u8>| char::from(*b?).to_digit(16);
        let mut bytes = Vec::new();
        while let Some(high) = digit(self.s.first()) {
            let low = digit(self.s.get(1)).ok_or(BAD_BLOB)?;
            bytes.push((high * 16 + low) as u8);
            self.s = &self.s[2..];
            if self.s.first() == Some(&b'.') && digit(self.s.get(1)).is_some() {
                self.s = &self.s[1..];
            }
        }
        Ok(bytes)
    }
    /// The text up to a quotation mark, or to the end, with the values of the expressions in
    /// braces that are in it: Vim's reference manual, interpolated-string.
    fn filled(&mut self, quote: Option<u8>) -> Result<Vec<u8>> {
        let (all, mut whole) = (self.s, self.s);
        let mut text = Vec::new();
        loop {
            match self.s {
                [] if quote.is_none() => return Ok(text),
                [] => {
                    self.s = all;
                    return Err(missing_quote(quote));
                }
                [b @ (b'{' | b'}'), next, rest @ ..] if b == next => {
                    text.push(*b);
                    self.s = rest;
                }
                [b'}', ..] => return Err(self.blame(whole, NO_BLOCK_START)),
                [b'{', rest @ ..] => {
                    let start = self.s;
                    self.s = after_blanks(rest);
                    let value = self.whole()?;
                    if !self.next_is(b"}") {
                        return Err(self.blame(start, NO_BLOCK_END));
                    }
                    whole = self.s;
                    if !self.idle {
                        text.extend(match value {
                            Value::List(_) | Value::Dict(_) => value.echoed()?,
                            value => value.text()?,
                        });
                        fits(text.len())?;
                    }
                }
                [b'\'', b'\'', rest @ ..] if quote == Some(b'\'') => {
                    text.push(b'\'');
                    self.s = rest;
                }
                [b, rest @ ..] if Some(*b) == quote => {
                    self.s = rest;
                    cut(&mut text);
                    return Ok(text);
                }
                [b'\\', rest @ ..] if quote == Some(b'"') => {
                    self.s = escaped(rest, &mut text).ok_or(missing_quote(quote))?;
                }
                [b, rest @ ..] => {
                    text.push(*b);
                    self.s = rest;
                }
            }
        }
    }
    fn list(&mut self) -> Result<Value> {
        let mut items = Vec::new();
        while !self.closes(b"]") {
            if self.s.is_empty() {
                return Err(self.blame(b"", NO_LIST_END));
            }
            items.push(self.whole()?);
            if !self.next_is(b",") && !self.s.trim_ascii_start().starts_with(b"]") {
                let s = self.s;
                return Err(self.blame(s, NO_LIST_COMMA));
            }
        }
        Ok(items.into())
    }
    fn dictionary(&mut self, literal: bool) -> Result<Value> {
        let mut items = BTreeMap::new();
        while !self.closes(b"}") {
            if self.s.is_empty() {
                return Err(self.blame(b"", NO_DICT_END));
            }
            let key = if literal {
                let part = |b: &&u8| is_name(b) || **b == b'-';
                let count = self.s.iter().take_while(part).count();
                if count == 0 {
                    return Err(NOTHING);
                }
                let (key, rest) = self.s.split_at(count);
                self.s = rest;
                Text(key.to_vec())
            } else {
                self.whole()?
            };
            if !self.next_is(b":") {
                if !literal && items.is_empty() && self.next_is(b"}") {
                    // Vim's reference manual, curly-braces-names: it is the start of a name.
                    let mut name = if self.idle {
                        b"x".to_vec()
                    } else {
                        key.text()?
                    };
                    let whole = [b"{", self.s].concat();
                    self.editor
                        .fill_name(&mut name, &mut self.s, self.idle, self.out)?;
                    return self.named(name.into(), &whole);
                }
                let s = self.s;
                return Err(self.blame(s, NO_DICT_COLON));
            }
            let key = if self.idle { Vec::new() } else { key.text()? };
            let value = self.whole()?;
            if !self.idle && items.contains_key(&key) {
                return Err(self.blame(&[b"\"", &key[..], b"\""].concat(), TWICE));
            }
            items.insert(key, value);
            if !self.next_is(b",") && !self.s.trim_ascii_start().starts_with(b"}") {
                let s = self.s;
                return Err(self.blame(s, NO_DICT_COMMA));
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
                    let bad = matches!(&name[..], b"firstline" | b"lastline");
                    if bad || name[0].is_ascii_digit() {
                        return Ok(None);
                    }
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
                // Measured: a usual value for an argument is wrong only at the arrow.
                [b'=', ..] if s.windows(2).any(|part| part == b"->") => return Err(BLANK_BEFORE),
                _ => return Ok(None),
            }
        }
        for (at, param) in params.iter().enumerate() {
            if params[..at].iter().any(|other| other.name == param.name) {
                let name = param.name.clone();
                return Err(self.blame(&name, SAME_NAME));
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
            boxed: self.editor.sandboxes > 0,
            ..Function::named(&name)
        };
        Ok(Some(Value::Function(Rc::new(Callee {
            boxed: function.boxed,
            name,
            function: Some(Rc::new(function)),
            given: Vec::new(),
            own: None,
            loose: false,
        }))))
    }
    /// The items, the entries, and the calls after a value.
    fn parts(&mut self, mut value: Value) -> Result<Value> {
        // The dictionary that a function comes from is its "self".
        let mut own: Option<Rc<Dict>> = None;
        let mut entry = false;
        loop {
            if self.arrow() {
                self.s = after_blanks(self.s);
            }
            entry = match self.s {
                [b'.', ..] => matches!(value, Value::Dict(_)),
                [b'(', ..] => entry,
                _ => false,
            };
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
                        return if entry { Err(NO_FUNCTION) } else { Ok(value) };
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
                    self.s = rest;
                    if rest.first().is_some_and(u8::is_ascii_whitespace) {
                        return Err(BLANK_BEFORE);
                    }
                    if let [b'{' | b'(', ..] = rest {
                        let callee = if rest[0] == b'{' {
                            self.lambda()?.ok_or(NOTHING)?
                        } else {
                            self.s = &rest[1..];
                            let callee = self.whole()?;
                            if !self.closes(b")") {
                                return Err(NO_PARENTHESIS);
                            }
                            callee
                        };
                        if !self.idle && !matches!(callee, Value::Function(_) | Text(_)) {
                            return Err(NO_METHOD);
                        }
                        self.bracket(b"lambda")?;
                        let given = self.arguments(b"<lambda>", vec![value])?;
                        match self.idle {
                            true => Number(0),
                            false => self.editor.call_value(&callee, given, self.out)?,
                        }
                    } else {
                        let mut name = name(&mut self.s).to_vec();
                        if self.s.starts_with(b"{") {
                            self.editor
                                .fill_name(&mut name, &mut self.s, self.idle, self.out)?;
                        }
                        if name.is_empty() && !self.s.first().is_some_and(u8::is_ascii_digit) {
                            return Err(BAD_EXPRESSION);
                        }
                        self.bracket(rest)?;
                        let mut given = self.arguments(rest, vec![value])?;
                        let place = super::known::place_of_base(&name).min(given.len() - 1);
                        given[..=place].rotate_left(1);
                        match self.idle {
                            true => Number(0),
                            false => self.editor.call_named(&name, given, self.out)?,
                        }
                    }
                }
                _ => break,
            };
        }
        // Without a call it stays with its dictionary.
        if let (Value::Function(callee), Some(own)) = (&value, own) {
            let binds = callee.own.is_none() || callee.loose;
            if binds && self.editor.is_of_dict(callee) {
                let callee = Callee {
                    own: Some(own),
                    loose: true,
                    boxed: callee.boxed || self.editor.sandboxes > 0,
                    ..(**callee).clone()
                };
                return Ok(Value::Function(Rc::new(callee)));
            }
        }
        Ok(value)
    }
    /// Fail if no parenthesis comes right after the name of a function.
    fn bracket(&mut self, about: &[u8]) -> Result<()> {
        match self.s {
            [b'(', ..] => Ok(()),
            [b' ' | b'\t', ..] if after_blanks(self.s).starts_with(b"(") => Err(BLANK_BEFORE),
            _ => Err(self.blame(about, NO_PARENTHESES)),
        }
    }
    /// What comes between the parentheses of a call. An error has the text `about`.
    fn arguments(&mut self, about: &[u8], mut given: Vec<Value>) -> Result<Vec<Value>> {
        self.s = &self.s[1..];
        let before = given.len();
        while !self.closes(b")") {
            if given.len() > before && !self.next_is(b",") {
                return Err(self.blame(about, BAD_CALL));
            }
            if given.len() > before && self.closes(b")") {
                break;
            }
            let value = match self.s.trim_ascii_start() {
                [] | [b',', ..] => Err(NOTHING),
                _ => self.whole(),
            };
            given.push(match value {
                Err(NOTHING) => return Err(self.blame(about, BAD_CALL)),
                value => value?,
            });
        }
        Ok(given)
    }
    /// An item or some items of a value: Vim's reference manual, expr-[] and expr-[:].
    fn item(&mut self, value: Value) -> Result<Value> {
        self.s = &self.s[1..];
        // Measured: what has no items is said before the place is worked out.
        match value {
            _ if self.idle => {}
            Value::Function(_) => return Err(NO_INDEX),
            Value::Special(_) => return Err(NO_SPECIAL_INDEX),
            Float(_) => return Err(NO_FLOAT_INDEX),
            _ => {}
        }
        let first = match self.next_is(b":") {
            true => None,
            false => Some(self.whole()?),
        };
        let many = first.is_none() || self.next_is(b":");
        let last = match many && !self.closes(b"]") {
            true => Some(self.whole()?),
            false => None,
        };
        let closed = many && last.is_none();
        if !closed && !self.closes(b"]") {
            return Err(NO_BRACKET);
        }
        if self.idle {
            return Ok(Number(0));
        }
        let from = match &first {
            Some(first) if !matches!(value, Value::Dict(_)) => first.index()?,
            _ => 0,
        };
        let to = last.map_or(Ok(-1), |last| last.index())?;
        match value {
            Value::Dict(_) if many => Err(NO_SLICE),
            Value::Dict(dict) => {
                let key = first.unwrap_or(Number(0)).text()?;
                let found = dict.items.borrow().get(&key).cloned();
                found.ok_or_else(|| self.blame(&quoted(&key), NO_KEY))
            }
            Value::List(list) => {
                let items = list.items.borrow();
                if !many {
                    let item = place_of(from, items.len()).map(|at| items[at].clone());
                    return item.ok_or_else(|| self.blame(from.to_string().as_bytes(), OUTSIDE));
                }
                // Measured: a list has nothing from before its first item on, and a text has.
                if counted(from, items.len()) < 0 {
                    return Ok(Vec::new().into());
                }
                Ok(items[between(from, to, items.len())].to_vec().into())
            }
            Value::Blob(bytes) => {
                let bytes = bytes.items.borrow();
                if !many {
                    let byte = place_of(from, bytes.len()).map(|at| bytes[at]);
                    let at = if from < 0 {
                        from + bytes.len() as i64
                    } else {
                        from
                    };
                    let byte = byte.map(|b| Number(b.into()));
                    return byte.ok_or_else(|| self.blame(at.to_string().as_bytes(), BLOB_OUTSIDE));
                }
                Ok(blob(bytes[between(from, to, bytes.len())].to_vec()))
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
                Ok(text[between(from, to, text.len())].into())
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

pub(crate) fn quoted(key: &[u8]) -> Vec<u8> {
    [b"\"", key, b"\""].concat()
}
/// The dictionary that a function came from.
fn entry_of(from: &Value, item: &Value) -> Option<Rc<Dict>> {
    match (from, item) {
        (Value::Dict(dict), Value::Function(_)) => Some(dict.clone()),
        _ => None,
    }
}

/// Measured: a text ends where it has a byte that is 0.
fn cut(text: &mut Vec<u8>) {
    if let Some(end) = text.iter().position(|&b| b == 0) {
        text.truncate(end);
    }
}
/// The bytes of a character by its number, also for a number that no character has.
pub(crate) fn encoded(n: u32, text: &mut Vec<u8>) {
    if let Some(c) = char::from_u32(n) {
        return text.extend(c.encode_utf8(&mut [0; 4]).bytes());
    }
    let part = |shift: u32| 0x80 | (n >> shift & 0x3f) as u8;
    match n {
        0..=0xffff => text.extend([0xe0 | (n >> 12) as u8, part(6), part(0)]),
        0x1_0000..=0x1f_ffff => text.extend([0xf0 | (n >> 18) as u8, part(12), part(6), part(0)]),
        0x20_0000..=0x3ff_ffff => {
            text.extend([0xf8 | (n >> 24) as u8, part(18), part(12), part(6), part(0)]);
        }
        _ => {
            let first = 0xfc | (n >> 30 & 1) as u8;
            text.extend([first, part(24), part(18), part(12), part(6), part(0)]);
        }
    }
}
fn missing_quote(quote: Option<u8>) -> &'static str {
    match quote {
        Some(b'"') => "E114: Missing double quote:",
        _ => "E115: Missing single quote:",
    }
}
/// What a backslash in double quotation marks stands for with what comes after it.
pub(crate) fn escaped<'a>(rest: &'a [u8], text: &mut Vec<u8>) -> Option<&'a [u8]> {
    let (b, tail) = rest.split_first()?;
    let code = |radix, most| {
        let digits = tail.iter().take(most);
        let digits = digits.map_while(|b| char::from(*b).to_digit(radix));
        digits.fold((0u32, 0), |(n, count), d| {
            (n.wrapping_mul(radix) + d, count + 1)
        })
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
            return Some(&tail[count as usize..]);
        }
        b'x' | b'X' if code(16, 2).1 > 0 => {
            let (n, count) = code(16, 2);
            text.push(n as u8);
            return Some(&tail[count as usize..]);
        }
        b'u' | b'U' if code(16, 8).1 > 0 => {
            let (n, count) = code(16, if *b == b'u' { 4 } else { 8 });
            encoded(n, text);
            return Some(&tail[count as usize..]);
        }
        b'<' => {
            let end = tail.iter().take(16).position(|&b| b == b'>');
            let name = end.map(|end| &tail[..end]).unwrap_or_default();
            let key = std::str::from_utf8(name).ok().and_then(maps::named);
            match key.or_else(|| character(name)) {
                Some(key) if !name.is_empty() => {
                    text.extend(key);
                    return Some(&tail[name.len() + 1..]);
                }
                _ => text.push(b'<'),
            }
        }
        b => text.push(*b),
    }
    Some(tail)
}
/// The character of a key by its number, or of one with Alt.
fn character(name: &[u8]) -> Option<Vec<u8>> {
    let start = name.get(..name.iter().position(|&b| b == b'-')?)?;
    let mut rest = &name[start.len() + 1..];
    let n = match start.to_ascii_lowercase().as_slice() {
        b"char" => constant(&mut rest).and_then(|n| u32::try_from(n).ok())?,
        b"m" | b"a" => {
            let b = rest.first().filter(|b| b.is_ascii_graphic())?;
            rest = &rest[1..];
            u32::from(b | 0x80)
        }
        _ => return None,
    };
    let mut text = Vec::new();
    encoded(n, &mut text);
    rest.is_empty().then_some(text)
}

pub(crate) fn read_quoted(s: &[u8]) -> Result<(Vec<u8>, &[u8])> {
    let (quote, mut rest) = s.split_first().ok_or(BAD_EXPRESSION)?;
    let missing = missing_quote(Some(*quote));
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
            rest = escaped(rest, &mut text).ok_or(missing)?;
        } else {
            text.push(*b);
        }
    }
    if *quote == b'"' {
        cut(&mut text);
    }
    Ok((text, rest))
}

impl Editor {
    /// A name that has expressions in braces, whose values are parts of it: Vim's reference
    /// manual, curly-braces-names. `name` has what comes before the first one.
    pub(crate) fn fill_name(
        &mut self,
        name: &mut Vec<u8>,
        s: &mut &[u8],
        idle: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        loop {
            if let Some(inner) = s.strip_prefix(b"{") {
                let (value, rest) = self.evaluate(inner, idle, out)?;
                if !idle {
                    name.extend(value.text()?);
                }
                let rest = after_blanks(rest).strip_prefix(b"}");
                *s = rest.ok_or_else(|| self.blame(s, BAD_INNER))?;
            } else {
                let part = |b: &&u8| is_name(b) || matches!(b, b'#' | b':');
                let count = s.iter().take_while(part).count();
                if count == 0 {
                    return Ok(());
                }
                name.extend(&s[..count]);
                *s = &s[count..];
            }
        }
    }
    /// A line of a text whose expressions in braces have values.
    pub(crate) fn fill_line(&mut self, line: &[u8], out: &mut dyn Write) -> Result<Vec<u8>> {
        let mut text = Vec::new();
        self.reading(line, false, false, out, |reader| {
            text = reader.filled(None)?;
            Ok(Number(0))
        })?;
        Ok(text)
    }
    /// The value of an expression, and what comes after it. What its functions print goes to
    /// `out`.
    pub(crate) fn evaluate<'a>(
        &mut self,
        s: &'a [u8],
        idle: bool,
        out: &mut dyn Write,
    ) -> Result<(Value, &'a [u8])> {
        if self.speaks_new() {
            let (value, left) = self.value_new(s, idle, out)?;
            return Ok((value, &s[s.len() - left..]));
        }
        self.reading(s, idle, false, out, |reader| reader.whole())
    }
    /// The call of :call, and what comes after it.
    pub(crate) fn evaluate_call<'a>(
        &mut self,
        s: &'a [u8],
        out: &mut dyn Write,
    ) -> Result<(Value, &'a [u8])> {
        self.reading(s, false, true, out, |reader| {
            let value = reader.primary(false)?;
            reader.parts(value)
        })
    }
    /// The arguments of a call from its parenthesis on, and what comes after them.
    pub(crate) fn arguments_of<'a>(
        &mut self,
        s: &'a [u8],
        about: &[u8],
        out: &mut dyn Write,
    ) -> Result<(Vec<Value>, &'a [u8])> {
        let mut given = Vec::new();
        let (_, rest) = self.reading(s, false, false, out, |reader| {
            given = reader.arguments(about, Vec::new())?;
            Ok(Number(0))
        })?;
        Ok((given, rest))
    }
    fn reading<'a>(
        &mut self,
        s: &'a [u8],
        idle: bool,
        called: bool,
        out: &mut dyn Write,
        read: impl FnOnce(&mut Reader<'a, '_>) -> Result<Value>,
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
            called,
            begun: false,
        };
        let lines = reader.editor.buffer.len();
        let value = read(&mut reader);
        let rest = reader.s;
        self.deep = deep;
        // Only the commands of a function say how many lines came or went.
        self.quiet |= self.buffer.len() != lines;
        match value {
            Ok(value) => {
                self.detail.clear();
                Ok((value, rest))
            }
            Err(BAD_EXPRESSION) => Err(self.blame(rest, BAD_INNER)),
            Err(NOTHING) => Err(self.blame(s, BAD_INNER)),
            Err(error) if error.contains("quote:") => Err(self.blame(rest, error)),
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
    /// The text of the buffer stays as it is meanwhile with `stays`.
    pub fn text_made(
        &mut self,
        expression: &[u8],
        stays: bool,
        out: &mut dyn Write,
    ) -> Result<Vec<u8>> {
        let lock = if stays {
            super::Lock::Text
        } else {
            super::Lock::Free
        };
        self.locked(lock, |editor| editor.whole_value(expression, out))?
            .lines_laid()
    }
    /// The text of an expression in the value of an option, or what is wrong with it.
    pub fn text_of(&mut self, expression: &[u8]) -> Result<Vec<u8>> {
        self.whole_value(expression, &mut std::io::sink())?.laid()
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
        let variable = self.variable(name);
        if let Some(Value::Function(callee)) = variable {
            return self.call(&callee, given, None, out);
        }
        if builtin && (variable.is_none() || super::known::is_known(name)) {
            return self.builtin(name, given, out);
        }
        let whole = self.function_name(name);
        match self.find_function(&whole, out)? {
            Some(function) => self.run_function(&function, given, None, out),
            None if variable.is_some() => Err(self.blame(name, NO_CALL)),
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
        let own = match callee.loose {
            true => own.or_else(|| callee.own.clone()),
            false => callee.own.clone().or(own),
        };
        self.run_stored(callee.boxed, |editor| {
            if let Some(function) = &callee.function {
                return editor.run_function(&function.clone(), given, own, out);
            }
            if let Some(function) = editor.find_function(&callee.name, out)? {
                return editor.run_function(&function, given, own, out);
            }
            let plain = callee.name.first().is_some_and(u8::is_ascii_lowercase);
            if plain && !callee.name.contains(&b'#') {
                return editor.builtin(&callee.name, given, out);
            }
            Err(editor.blame(&callee.name, UNKNOWN))
        })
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
        let start = *s;
        let mut name = name(s).to_vec();
        if s.starts_with(b"{") {
            self.fill_name(&mut name, s, false, out)?;
        }
        if name.is_empty() {
            return Err(self.blame(s, super::settings::INVALID));
        }
        let (mut steps, mut dots) = (Vec::new(), Vec::new());
        loop {
            match s {
                [b'.', b, ..] if is_name(b) => {
                    dots.push(Some(start.len() - s.len() + 1));
                    let count = s[1..].iter().take_while(|b| is_name(b)).count();
                    steps.push(Step::Item(Text(s[1..=count].to_vec())));
                    *s = &s[count + 1..];
                }
                [b'[', rest @ ..] => {
                    dots.push(None);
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
                                Some(value.index()?)
                            }
                        };
                        let first = first.map_or(Ok(0), |first| first.index())?;
                        steps.push(Step::Items(first, last));
                    } else {
                        steps.extend(first.map(Step::Item));
                    }
                    *s = rest.strip_prefix(b"]").ok_or(NO_BRACKET)?;
                }
                _ => {
                    return Ok(Target {
                        name,
                        steps,
                        dots,
                        length: start.len() - s.len(),
                        text: start.to_vec(),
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
    /// All that is there from the name on, and how much of that is the target.
    pub text: Vec<u8>,
    pub length: usize,
    /// Where the name of each step is in the text that has a dot before it.
    pub dots: Vec<Option<usize>>,
}
impl Target {
    /// One that is a name alone.
    pub fn plain(name: &[u8]) -> Self {
        Self {
            name: name.to_vec(),
            steps: Vec::new(),
            text: name.to_vec(),
            length: name.len(),
            dots: Vec::new(),
        }
    }
    /// The name without the letter of its scope.
    pub fn plain_name(&self) -> &[u8] {
        match &self.name[..] {
            [_, b':', rest @ ..] if !rest.is_empty() => rest,
            name => name,
        }
    }
}
#[derive(Debug)]
pub(crate) enum Step {
    Item(Value),
    Items(i64, Option<i64>),
}

/// The place of an item of a list by its number, which counts from the end below 0.
pub(crate) fn place_of(n: i64, length: usize) -> Option<usize> {
    let at = usize::try_from(counted(n, length)).ok();
    at.filter(|&at| at < length)
}

/// An empty dictionary for the variables of a scope.
pub(crate) fn no_variables() -> Rc<Dict> {
    Shared::new(BTreeMap::new())
}
