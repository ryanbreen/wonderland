//! The part of Vim's script language that startup files use most: :if, :let, :execute, and
//! :echo, with the expressions of these. Vim's reference manual, eval.txt. What is not here is
//! refused by its name.
use super::{
    commands::{command_line_end, trimmed},
    files::expanded,
    maps, more,
    more::SCRIPT,
    seen, Editor, Input, Result, WRITE,
};
use std::{
    cmp::Ordering,
    ffi::OsStr,
    fs,
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::Path,
};

pub(crate) const UNDEFINED: &str = "Undefined variable";
pub(crate) const NO_FUNCTION: &str = "This function of Vim's script language is not here";
pub(crate) const BAD_EXPRESSION: &str = "Invalid expression";
pub(crate) const NO_IF: &str = ":endif without :if";
pub(crate) const NO_FILE: &str = ":finish outside of a file";
pub(crate) const NO_IF_ELSE: &str = ":else without :if";
pub(crate) const MORE_ELSE: &str = "Multiple :else";
pub(crate) const NO_VARIABLE: &str = "No such variable";
pub(crate) const NO_OPTION: &str = "Unknown option in an expression";
pub(crate) const OPEN_IF: &str = "Missing :endif";
pub(crate) const LOCKED: &str = "Cannot change read-only variable";
pub(crate) const NO_FOLDER: &str = "Cannot create directory";
pub(crate) const ARGUMENTS: &str = "Wrong number of arguments for function";
pub(crate) const NO_MATCH: &str = "ID not found";
pub(crate) const FLOAT_NUMBER: &str = "A floating-point number stands for no condition";
pub(crate) const FLOAT_REST: &str = "No remainder of a floating-point number";
pub(crate) const TEXT_FLOAT: &str = "A text beside a floating-point number";
/// How deep parentheses and conditions go in each other.
const DEPTH: usize = 100;
/// The version of Vim that has what scripts can ask for here, and its last patch.
pub(crate) const VERSION: i64 = 901;
const PATCH: i64 = 1230;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Number(i64),
    Float(f64),
    Text(Vec<u8>),
}
use Value::{Float, Number, Text};

impl From<bool> for Value {
    fn from(on: bool) -> Self {
        Number(on.into())
    }
}

impl Value {
    /// The number that a text starts with, or 0.
    fn number(&self) -> i64 {
        let text = match self {
            Number(n) => return *n,
            // Past the ends it is the largest number, with its sign.
            Float(x) => return (*x as i64).max(-i64::MAX),
            Text(text) => &text[..],
        };
        let (sign, digits) = match text.strip_prefix(b"-") {
            Some(digits) => (-1, digits),
            None => (1, text),
        };
        sign * constant(&mut &digits[..]).unwrap_or(0)
    }
    pub(crate) fn text(&self) -> Vec<u8> {
        match self {
            Number(n) => n.to_string().into_bytes(),
            Float(x) => shown(*x).into_bytes(),
            Text(text) => text.clone(),
        }
    }
    fn float(&self) -> f64 {
        match self {
            Float(x) => *x,
            other => other.number() as f64,
        }
    }
    fn is_true(&self) -> Result<bool> {
        match self {
            Float(_) => Err(FLOAT_NUMBER),
            other => Ok(other.number() != 0),
        }
    }
    /// The sum, the difference, the product, the quotient, or the remainder of two values: a
    /// floating-point number if one of them is.
    fn with(&self, sign: u8, other: &Value) -> Result<Value> {
        if let (Float(_), _) | (_, Float(_)) = (self, other) {
            let (a, b) = (self.float(), other.float());
            return Ok(Float(match sign {
                b'+' => a + b,
                b'-' => a - b,
                b'*' => a * b,
                b'/' => a / b,
                _ => return Err(FLOAT_REST),
            }));
        }
        let (a, b) = (self.number(), other.number());
        // Vim's reference manual, expr-/: a division by 0 has the largest number.
        Ok(Number(match (sign, b) {
            (b'+', _) => a.wrapping_add(b),
            (b'-', _) => a.wrapping_sub(b),
            (b'*', _) => a.wrapping_mul(b),
            (b'/', 0) if a == 0 => i64::MIN,
            (b'/', 0) if a < 0 => -i64::MAX,
            (b'/', 0) => i64::MAX,
            (b'/', _) => a.wrapping_div(b),
            (_, 0) => 0,
            _ => a.wrapping_rem(b),
        }))
    }
}

/// A floating-point number with six digits after the point, but no zeros at the end past the
/// first. Vim's reference manual, floating-point-precision, and measured.
fn shown(x: f64) -> String {
    if !x.is_finite() {
        return x.to_string().to_lowercase();
    }
    let short = |text: &str| {
        let text = text.trim_end_matches('0');
        let last = if text.ends_with('.') { "0" } else { "" };
        format!("{text}{last}")
    };
    if x == 0.0 || (0.001..1e7).contains(&x.abs()) {
        return short(&format!("{x:.6}"));
    }
    let text = format!("{x:.6e}");
    let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
    format!("{}e{power}", short(digits))
}

/// How long the floating-point number is that a text starts with, or None if it is none:
/// digits, a point, digits, and perhaps an exponent. Vim's reference manual,
/// floating-point-format, and measured: with a letter or another point after it, it is none.
fn float_length(s: &[u8]) -> Option<usize> {
    let digits = |from: usize| s[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let point = digits(0);
    if point == 0 || s.get(point) != Some(&b'.') || digits(point + 1) == 0 {
        return None;
    }
    let mut end = point + 1 + digits(point + 1);
    if let Some(b'e' | b'E') = s.get(end) {
        let sign = usize::from(matches!(s.get(end + 1), Some(b'+' | b'-')));
        let power = s.get(end + 1 + sign).map_or(0, |_| digits(end + 1 + sign));
        end += usize::from(power > 0) * (1 + sign + power);
    }
    let after = s.get(end);
    after
        .is_none_or(|b| !b.is_ascii_alphabetic() && *b != b'.')
        .then_some(end)
}
fn parsed(s: &[u8]) -> f64 {
    let text = std::str::from_utf8(s).unwrap_or_default();
    text.parse().unwrap_or(0.0)
}

/// A number of a script: decimal, or hexadecimal, octal, and binary with their prefixes.
fn constant(s: &mut &[u8]) -> Option<i64> {
    let (radix, start) = match s {
        [b'0', b'x' | b'X', d, ..] if d.is_ascii_hexdigit() => (16, 2),
        [b'0', b'b' | b'B', b'0' | b'1', ..] => (2, 2),
        [b'0', b'0'..=b'7', ..] => (8, 1),
        _ => (10, 0),
    };
    let digit = |b: &u8| char::from(*b).to_digit(radix);
    let digits: Vec<_> = s[start..].iter().map_while(digit).collect();
    if digits.is_empty() {
        return None;
    }
    *s = &s[start + digits.len()..];
    let add = |n: i64, d: &u32| n.saturating_mul(radix.into()).saturating_add(i64::from(*d));
    Some(digits.iter().fold(0, add))
}

/// Which part of an :if runs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Branch {
    /// Whether the lines that come now run.
    runs: bool,
    /// Whether no other part can run any more.
    done: bool,
    /// Whether the :else was there.
    last: bool,
}

fn holds(sign: &[u8], order: Ordering) -> bool {
    match sign {
        b"==" => order.is_eq(),
        b"!=" => order.is_ne(),
        b">=" => order.is_ge(),
        b"<=" => order.is_le(),
        b">" => order.is_gt(),
        _ => order.is_lt(),
    }
}

fn is_name(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || *b == b'_'
}
/// The name of a variable or a function, with the letter of its scope.
fn name<'a>(s: &mut &'a [u8]) -> &'a [u8] {
    let scope = match s {
        [b'a' | b'b' | b'g' | b'l' | b's' | b't' | b'v' | b'w', b':', ..] => 2,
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
fn blanks(s: &mut &[u8]) {
    *s = s.trim_ascii_start();
}

/// Reads an expression and has its value. The parts that a script does not get to are only
/// read, so that nothing is wrong with what they name.
struct Reader<'a, 'e> {
    s: &'a [u8],
    editor: Access<'e>,
    idle: bool,
    depth: usize,
    /// Whether a point comes before the next part, which is no floating-point number then.
    joined: bool,
    /// What an error is about.
    about: Vec<u8>,
}

impl Reader<'_, '_> {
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
    fn whole(&mut self) -> Result<Value> {
        self.depth += 1;
        if self.depth > DEPTH {
            return Err(BAD_EXPRESSION);
        }
        let value = self.either()?;
        let value = if self.next_is(b"?") {
            let yes = value.is_true()?;
            let first = self.unless(!yes, Self::whole)?;
            if !self.next_is(b":") {
                return Err(BAD_EXPRESSION);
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
        Ok(value)
    }
    fn either(&mut self) -> Result<Value> {
        let mut value = self.both()?;
        while self.next_is(b"||") {
            let yes = value.is_true()?;
            let other = self.unless(yes, Self::both)?;
            value = (yes || other.is_true()?).into();
        }
        Ok(value)
    }
    fn both(&mut self) -> Result<Value> {
        let mut value = self.compared()?;
        while self.next_is(b"&&") {
            let yes = value.is_true()?;
            let other = self.unless(!yes, Self::compared)?;
            value = (yes && other.is_true()?).into();
        }
        Ok(value)
    }
    fn compared(&mut self) -> Result<Value> {
        let left = self.sum()?;
        blanks(&mut self.s);
        let signs: [&[u8]; 8] = [b"==", b"!=", b"=~", b"!~", b">=", b"<=", b">", b"<"];
        let Some(sign) = signs.into_iter().find(|sign| self.s.starts_with(sign)) else {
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
        let right = self.sum()?;
        if self.idle {
            return Ok(Number(0));
        }
        if let b"=~" | b"!~" = sign {
            let pattern = self.editor.compile(&right.text(), Some(any_case))?;
            let found = pattern.find_in(&left.text(), 1)?.is_some();
            return Ok((found == (sign == b"=~")).into());
        }
        let order = match (&left, &right) {
            (Text(a), Text(b)) if any_case => a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()),
            (Text(a), Text(b)) => a.cmp(b),
            (Float(_), Text(_)) | (Text(_), Float(_)) => return Err(TEXT_FLOAT),
            (Float(_), _) | (_, Float(_)) => {
                let order = left.float().partial_cmp(&right.float());
                // What is not a number is only different.
                return Ok(order
                    .map_or(sign == b"!=", |order| holds(sign, order))
                    .into());
            }
            _ => left.number().cmp(&right.number()),
        };
        Ok(holds(sign, order).into())
    }
    fn sum(&mut self) -> Result<Value> {
        let mut value = self.product()?;
        loop {
            if self.next_is(b"..") || self.next_is(b".") {
                self.joined = true;
                value = Text([value.text(), self.product()?.text()].concat());
            } else if self.next_is(b"+") {
                value = value.with(b'+', &self.product()?)?;
            } else if self.next_is(b"-") {
                value = value.with(b'-', &self.product()?)?;
            } else {
                return Ok(value);
            }
        }
    }
    fn product(&mut self) -> Result<Value> {
        let mut value = self.single()?;
        loop {
            blanks(&mut self.s);
            let Some(sign @ (b'*' | b'/' | b'%')) = self.s.first() else {
                return Ok(value);
            };
            self.s = &self.s[1..];
            value = value.with(*sign, &self.single()?)?;
        }
    }
    fn single(&mut self) -> Result<Value> {
        blanks(&mut self.s);
        let joined = std::mem::take(&mut self.joined);
        self.depth += 1;
        if self.depth > DEPTH {
            return Err(BAD_EXPRESSION);
        }
        let value = match self.s {
            [b'!', rest @ ..] => {
                self.s = rest;
                match self.single()? {
                    Float(x) => Float(f64::from(u8::from(x == 0.0))),
                    other => (!other.is_true()?).into(),
                }
            }
            [b'-', rest @ ..] => {
                self.s = rest;
                match self.single()? {
                    Float(x) => Float(-x),
                    other => Number(other.number().wrapping_neg()),
                }
            }
            [b'+', rest @ ..] => {
                self.s = rest;
                match self.single()? {
                    Float(x) => Float(x),
                    other => Number(other.number()),
                }
            }
            [b'(', rest @ ..] => {
                self.s = rest;
                let value = self.whole()?;
                if !self.next_is(b")") {
                    return Err(BAD_EXPRESSION);
                }
                value
            }
            [b'"' | b'\'', ..] => Text(self.quoted()?),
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
                let rest = rest.strip_prefix(b"g:").unwrap_or(rest);
                let rest = rest.strip_prefix(b"l:").unwrap_or(rest);
                let count = rest.iter().take_while(|b| is_name(b)).count();
                self.s = &rest[count..];
                match self.idle {
                    true => Number(0),
                    false => {
                        let value = self.editor.option_for(&rest[..count]);
                        value.ok_or_else(|| self.blame(&rest[..count], NO_OPTION))?
                    }
                }
            }
            [b'@', register, rest @ ..] => {
                self.s = rest;
                Text(self.editor.register_text(*register))
            }
            [b, ..] if b.is_ascii_alphabetic() || *b == b'_' => {
                let name = name(&mut self.s);
                if self.s.starts_with(b"(") {
                    self.call(name)?
                } else if self.idle {
                    Number(0)
                } else {
                    let known = self.editor.variable(name);
                    known.ok_or_else(|| self.blame(name, UNDEFINED))?
                }
            }
            // Lists, dictionaries, and functions without names.
            [b'[' | b'{', ..] => return Err(SCRIPT),
            _ => return Err(BAD_EXPRESSION),
        };
        self.depth -= 1;
        Ok(value)
    }
    /// A text between quotation marks: Vim's reference manual, expr-quote.
    fn quoted(&mut self) -> Result<Vec<u8>> {
        let (quote, mut rest) = self.s.split_first().ok_or(BAD_EXPRESSION)?;
        let mut text = Vec::new();
        loop {
            let (b, tail) = rest.split_first().ok_or(BAD_EXPRESSION)?;
            rest = tail;
            if b == quote {
                if *quote == b'"' || !tail.starts_with(b"'") {
                    break;
                }
                text.push(b'\'');
                rest = &tail[1..];
            } else if *b == b'\\' && *quote == b'"' {
                let (b, tail) = rest.split_first().ok_or(BAD_EXPRESSION)?;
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
                        let key = end
                            .and_then(|end| maps::named(std::str::from_utf8(&tail[..end]).ok()?));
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
        self.s = rest;
        Ok(text)
    }
    fn call(&mut self, name: &[u8]) -> Result<Value> {
        self.s = &self.s[1..];
        let mut given = Vec::new();
        while !self.next_is(b")") {
            if !given.is_empty() && !self.next_is(b",") {
                return Err(BAD_EXPRESSION);
            }
            if !given.is_empty() && self.next_is(b")") {
                break;
            }
            given.push(self.whole()?);
        }
        match self.idle {
            true => Ok(Number(0)),
            false if !FUNCTIONS.contains(&name) => Err(self.blame(name, NO_FUNCTION)),
            false if name == b"mkdir" => self.make_folder(&given),
            false if matches!(name, b"matchadd" | b"matchdelete" | b"clearmatches") => {
                let Access::Change(editor) = &mut self.editor else {
                    return Err(self.blame(name, NO_FUNCTION));
                };
                editor.change_matches(name, &given).map(Number)
            }
            false if name == b"expand" && given.len() == 1 => {
                self.editor.made_name(&given[0].text()).map(Text)
            }
            false => {
                let value = self.editor.call_function(name, &given);
                value.ok_or_else(|| self.blame(name, ARGUMENTS))
            }
        }
    }
    /// mkdir(): a folder, and with "p" those above it that are not there, which is no error
    /// if it is there already.
    fn make_folder(&mut self, given: &[Value]) -> Result<Value> {
        let (Some(path), true) = (given.first(), given.len() < 4) else {
            return Err(self.blame(b"mkdir", ARGUMENTS));
        };
        self.editor.unrestricted()?;
        let path = path.text();
        let above = given.get(1).is_some_and(|how| how.text().contains(&b'p'));
        let mode = given
            .get(2)
            .map_or(0o755, |mode| mode.number() as u32 & 0o7777);
        let mut builder = fs::DirBuilder::new();
        builder.recursive(above).mode(mode);
        match builder.create(OsStr::from_bytes(&path)) {
            Ok(()) => Ok(Number(1)),
            Err(_) => Err(self.blame(&path, NO_FOLDER)),
        }
    }
    fn blame(&mut self, about: &[u8], error: &'static str) -> &'static str {
        self.about = about.to_vec();
        error
    }
}

/// Whether the editor has a feature: Vim's reference manual, feature-list. Only what is here
/// counts.
fn has(feature: &[u8]) -> bool {
    let feature = feature.to_ascii_lowercase();
    if let Some(patch) = feature.strip_prefix(b"patch") {
        let parts = |text: &[u8]| -> Vec<i64> {
            let parts = text.split(|b| matches!(b, b'.' | b'-'));
            parts.map(|part| Text(part.to_vec()).number()).collect()
        };
        return match parts(patch.strip_prefix(b"-").unwrap_or(patch))[..] {
            [major, minor, patch] => (major * 100 + minor, patch) <= (VERSION, PATCH),
            _ => false,
        };
    }
    const KNOWN: &str = "autocmd autochdir cindent cmdline_compl cmdline_hist cmdline_info \
        comments digraphs eval ex_extra extra_search file_in_path float insert_expand jumplist \
        linebreak listcmds modify_fname multi_byte multi_byte_encoding path_extra persistent_undo smartindent \
        statusline syntax termguicolors textobjects title unix vertsplit virtualedit visual visualextra vreplace \
        wildignore wildmenu windows writebackup";
    if feature == b"linux" {
        return cfg!(target_os = "linux");
    }
    if matches!(&feature[..], b"mac" | b"macunix" | b"osx" | b"osxdarwin") {
        return cfg!(target_os = "macos");
    }
    let mut known = KNOWN.split_ascii_whitespace();
    known.any(|name| name.as_bytes() == feature)
}

/// The editor that an expression is read in. That of a status line changes nothing.
enum Access<'e> {
    Read(&'e Editor),
    Change(&'e mut Editor),
}
impl std::ops::Deref for Access<'_> {
    type Target = Editor;
    fn deref(&self) -> &Editor {
        match self {
            Self::Read(editor) => editor,
            Self::Change(editor) => editor,
        }
    }
}

impl Editor {
    /// The value of an expression, and what comes after it.
    pub(crate) fn evaluate<'a>(&mut self, s: &'a [u8], idle: bool) -> Result<(Value, &'a [u8])> {
        self.detail.clear();
        let mut reader = Reader {
            s,
            editor: Access::Change(self),
            idle,
            depth: 0,
            joined: false,
            about: Vec::new(),
        };
        let value = reader.whole();
        let (rest, about) = (reader.s, reader.about);
        match value {
            Ok(value) => {
                self.detail.clear();
                Ok((value, rest))
            }
            Err(BAD_EXPRESSION) => Err(self.blame(s, BAD_EXPRESSION)),
            Err(error) if about.is_empty() => Err(error),
            Err(error) => Err(self.blame(&about, error)),
        }
    }
    /// The text of an expression in the value of an option, or what is wrong with it.
    pub fn text_of(&self, expression: &[u8]) -> Result<Vec<u8>> {
        let mut reader = Reader {
            s: expression,
            editor: Access::Read(self),
            idle: false,
            depth: 0,
            joined: false,
            about: Vec::new(),
        };
        let value = reader.whole()?;
        match reader.s.trim_ascii().is_empty() {
            true => Ok(value.text()),
            false => Err(BAD_EXPRESSION),
        }
    }
    /// The same for a command whose last argument it is, up to the bar in front of another.
    fn last_value<'a>(&mut self, s: &'a [u8], next: &mut Option<&'a [u8]>) -> Result<Value> {
        let (value, rest) = self.evaluate(s, false)?;
        *next = self.after(rest)?;
        Ok(value)
    }
    /// What comes after a bar where an expression ends, which is all that can be there.
    fn after<'a>(&mut self, rest: &'a [u8]) -> Result<Option<&'a [u8]>> {
        match rest.trim_ascii_start() {
            [] | [b'"', ..] => Ok(None),
            [b'|', rest @ ..] => Ok(Some(rest)),
            rest => Err(self.blame(rest, "Trailing characters")),
        }
    }
    fn register_text(&self, name: u8) -> Vec<u8> {
        match name {
            b'/' => return self.last_pattern.clone(),
            b':' => return self.last_command.clone(),
            b'%' => return self.name.clone(),
            b'.' => return self.last_insertion.clone(),
            _ => {}
        }
        let name = if name == b'@' { b'"' } else { name };
        let Some((lines, shape)) = self.buffer.register(name) else {
            return Vec::new();
        };
        let mut text = lines.join(&b'\n');
        if shape == super::buffer::RegisterShape::Lines {
            text.push(b'\n');
        }
        text
    }
    /// A variable's whole name: one without the letter of a scope is one for all scripts, and
    /// each script has those of its own.
    fn variable_name(&self, name: &[u8]) -> Vec<u8> {
        match name.get(..2) {
            Some(b"s:") => {
                let script = self.sources.last().map_or(&b""[..], |source| &source.name);
                [name, b" ", script].concat()
            }
            Some(b"b:") => [name, format!(" {}", self.number).as_bytes()].concat(),
            Some([_, b':']) => name.to_vec(),
            _ => [b"g:", name].concat(),
        }
    }
    pub(crate) fn variable(&self, name: &[u8]) -> Option<Value> {
        let known = match name {
            b"v:version" => Number(VERSION),
            b"v:versionlong" => Number(VERSION * 10_000 + PATCH),
            b"v:true" => Number(1),
            b"v:false" => Number(0),
            b"v:progname" | b"v:progpath" => {
                let own = std::env::args_os().next().unwrap_or_default();
                let start = own.as_bytes().iter().rposition(|&b| b == b'/');
                Text(match name {
                    b"v:progname" => own.as_bytes()[start.map_or(0, |at| at + 1)..].to_vec(),
                    _ => own.as_bytes().to_vec(),
                })
            }
            _ => return self.variables.get(&self.variable_name(name)).cloned(),
        };
        Some(known)
    }
    pub(crate) fn has_variable(&self, name: &[u8]) -> bool {
        self.variable(name).is_some()
    }
    pub(crate) fn forget_variable(&mut self, name: &[u8]) {
        self.variables.remove(&self.variable_name(name));
    }
    fn exists(&self, what: &[u8]) -> bool {
        match what {
            [b'&' | b'+', name @ ..] => self.option_for(name).is_some(),
            [b'$', name @ ..] => std::env::var_os(OsStr::from_bytes(name)).is_some(),
            [b'*', name @ ..] => FUNCTIONS.contains(&name),
            [b':', name @ ..] => {
                let known = more::command(&mut &name[..]);
                let ours =
                    matches!(known, Some((what, _)) if !matches!(what, more::More::Refused(_)));
                if ours || known.is_none() && super::commands::name_of(name).is_some() {
                    return true;
                }
                self.has_command(name)
            }
            [b'#', event @ ..] => self.has_event(event),
            name => self.variable(name).is_some(),
        }
    }
    /// A name that a script makes from %, <cword> and the like, ~, and a variable of the
    /// environment. Vim's reference manual, expand(): a name that stands for nothing now is an
    /// empty text, without a message.
    fn made_name(&self, text: &[u8]) -> Result<Vec<u8>> {
        let (sign, mut rest) = match text {
            // The functions of one script are not here.
            _ if text.starts_with(b"<SID>") => return Err(SCRIPT),
            [sign @ (b'%' | b'#' | b'<'), rest @ ..] => (*sign, rest),
            _ => return Ok(expanded(text)),
        };
        Ok(match self.changed_name(sign, &mut rest) {
            Ok((name, _)) if sign == b'<' => name,
            Ok((name, _)) => [name, rest.to_vec()].concat(),
            Err(_) => Vec::new(),
        })
    }
    /// matchadd(), matchdelete(), and clearmatches().
    fn change_matches(&mut self, name: &[u8], given: &[Value]) -> Result<i64> {
        match (name, given) {
            (b"clearmatches", []) => self.matches.clear(),
            (b"matchdelete", [id]) => {
                let (id, before) = (id.number(), self.matches.len());
                self.matches.retain(|own| own.id != id);
                if self.matches.len() == before {
                    return Err(self.blame(id.to_string().as_bytes(), NO_MATCH));
                }
            }
            (b"matchadd", [group, pattern, more @ ..]) if more.len() < 3 => {
                let number = |at: usize| more.get(at).map(Value::number);
                let (priority, id) = (number(0).unwrap_or(10), number(1).filter(|&id| id != -1));
                return self.add_match(&group.text(), &pattern.text(), priority, id);
            }
            _ => return Err(self.blame(name, ARGUMENTS)),
        }
        Ok(0)
    }
    /// What a function makes of what it is given, or None if that is not one value.
    fn call_function(&self, name: &[u8], given: &[Value]) -> Option<Value> {
        let first = given.first().map(Value::text).unwrap_or_default();
        let path = || Path::new(OsStr::from_bytes(&first)).to_path_buf();
        if name == b"mode" && given.is_empty() {
            return Some(Text(self.mode.into()));
        }
        if name == b"getcwd" && given.is_empty() {
            let here = std::env::current_dir().unwrap_or_default();
            return Some(Text(here.as_os_str().as_bytes().to_vec()));
        }
        if given.len() != 1 {
            return None;
        }
        Some(match name {
            b"mode" => Text(self.mode.into()),
            b"getcwd" => return None,
            b"has" => has(&first).into(),
            b"exists" => self.exists(&first).into(),
            b"abs" | b"ceil" | b"floor" | b"round" | b"sqrt" | b"trunc" => {
                if let (b"abs", Number(_) | Text(_)) = (name, &given[0]) {
                    return Some(Number(given[0].number().wrapping_abs()));
                }
                let x = given[0].float();
                Float(match name {
                    b"abs" => x.abs(),
                    b"ceil" => x.ceil(),
                    b"floor" => x.floor(),
                    b"round" => x.round(),
                    b"sqrt" => x.sqrt(),
                    _ => x.trunc(),
                })
            }
            b"float2nr" => Number(given[0].number()),
            b"str2float" => {
                let text = first.trim_ascii_start();
                let (sign, digits) = match text {
                    [b'-', digits @ ..] => (-1.0, digits),
                    [b'+', digits @ ..] => (1.0, digits),
                    digits => (1.0, digits),
                };
                // The most that is a number, with or without a point.
                let mut end = digits
                    .iter()
                    .take_while(|b| b.is_ascii_digit() || b".eE+-".contains(b))
                    .count();
                let is_number = |end: &usize| {
                    let text = std::str::from_utf8(&digits[..*end]).unwrap_or_default();
                    text.parse::<f64>().is_ok()
                };
                end = (1..=end).rev().find(is_number).unwrap_or(0);
                Float(sign * parsed(&digits[..end]))
            }
            b"empty" => match &given[0] {
                Number(n) => (*n == 0).into(),
                Float(x) => (*x == 0.0).into(),
                Text(text) => text.is_empty().into(),
            },
            b"filereadable" => {
                let opens = fs::File::open(path()).and_then(|file| file.metadata());
                opens.is_ok_and(|meta| meta.is_file()).into()
            }
            b"isdirectory" => path().is_dir().into(),
            b"executable" => {
                let runs = |path: &Path| {
                    let meta = fs::metadata(path);
                    meta.is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0)
                };
                let found = match first.contains(&b'/') {
                    true => runs(&path()),
                    false => std::env::var_os("PATH").is_some_and(|all| {
                        std::env::split_paths(&all).any(|folder| runs(&folder.join(path())))
                    }),
                };
                (found && !first.is_empty()).into()
            }
            b"len" | b"strlen" => Number(first.len() as i64),
            b"tolower" => Text(String::from_utf8_lossy(&first).to_lowercase().into()),
            b"toupper" => Text(String::from_utf8_lossy(&first).to_uppercase().into()),
            b"glob" => {
                let pattern = self.pattern_of(&first).unwrap_or_default();
                Text(pattern.files(&self.file_rules()).join(&b'\n'))
            }
            b"strftime" => Text(super::messages::clock(&first)),
            b"getline" => {
                let row = self.place_named(&first).map_or(0, |(row, _)| row);
                Text(self.buffer.line(row).unwrap_or_default().to_vec())
            }
            b"line" => Number(self.place_named(&first).map_or(0, |(row, _)| row as i64)),
            _ => Number(
                self.place_named(&first)
                    .map_or(0, |(_, col)| col as i64 + 1),
            ),
        })
    }
    /// The place that line() and col() name, or None if there is no such place.
    fn place_named(&self, text: &[u8]) -> Option<(usize, usize)> {
        let rows = self.buffer.len().max(1);
        let here = (self.buffer.dot.max(1), self.cursor);
        match text {
            b"." => Some(here),
            b"$" => {
                let line = self.buffer.line(here.0).unwrap_or_default();
                Some((rows, line.len()))
            }
            [b'\'', mark] => self.buffer.marked(*mark).ok(),
            _ => {
                let row = usize::try_from(Text(text.to_vec()).number()).ok()?;
                (1..=rows).contains(&row).then_some((row, 0))
            }
        }
    }

    /// Whether the lines that come now are in a part of an :if that does not run.
    pub(crate) fn skips(&self) -> bool {
        self.branches.last().is_some_and(|branch| !branch.runs)
    }
    /// Run a command that has expressions, or read over any command in a part of an :if that
    /// does not run. None if the command is another one.
    pub(crate) fn scripted<'a>(
        &mut self,
        line: &'a [u8],
        next: &mut Option<&'a [u8]>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Option<Result<()>> {
        let is_blank = |b: &&u8| matches!(b, b':' | b' ' | b'\t');
        let line = &line[line.iter().take_while(is_blank).count()..];
        let skips = self.skips();
        let known = line.first().is_some_and(|b| b"cefilu".contains(b));
        if !skips && !known {
            return None;
        }
        let count = line.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        let (word, args) = line.split_at(count);
        let is = |full: &[u8], least: usize| word.len() >= least && full.starts_with(word);
        if word == b"if" {
            return Some(self.begin_if(args, next));
        }
        if is(b"elseif", 5) || is(b"else", 2) {
            return Some(self.other_branch(word.len() > 4, args, next));
        }
        if is(b"endif", 2) {
            return Some(match self.branches.pop() {
                Some(_) => self.after(args).map(|rest| *next = rest),
                None => Err(NO_IF),
            });
        }
        if skips {
            let end = match is(b"finish", 4) {
                true => line.iter().position(|&b| b == b'|'),
                false => command_line_end(self, line),
            };
            *next = end.map(|at| &line[at + 1..]);
            return Some(Ok(()));
        }
        if is(b"finish", 4) {
            if self.sources.is_empty() {
                return Some(Err(NO_FILE));
            }
            self.ended = true;
            return Some(Ok(()));
        }
        if is(b"let", 3) && !args.trim_ascii_start().is_empty() {
            return Some(self.assign(args, next));
        }
        if is(b"unlet", 3) {
            return Some(self.forget_variables(args));
        }
        if word == b"echo" || word == b"ec" || is(b"echomsg", 5) {
            return Some(self.echo(args, is(b"echomsg", 5), next, out));
        }
        if is(b"execute", 3) {
            let result = self.values(args, next);
            return Some(result.and_then(|line| self.execute(&line, input, out)));
        }
        if is(b"call", 3) {
            return Some(self.last_value(args, next).map(drop));
        }
        None
    }
    fn begin_if<'a>(&mut self, args: &'a [u8], next: &mut Option<&'a [u8]>) -> Result<()> {
        let mut branch = Branch {
            runs: false,
            done: true,
            last: false,
        };
        if self.skips() {
            *next = self.unread_condition(args);
            self.branches.push(branch);
            return Ok(());
        }
        // Whatever is wrong with the condition, no part of this one runs.
        self.branches.push(branch.clone());
        let yes = self.last_value(args, next)?.is_true()?;
        (branch.runs, branch.done) = (yes, yes);
        self.branches.pop();
        self.branches.push(branch);
        Ok(())
    }
    fn other_branch<'a>(
        &mut self,
        asks: bool,
        args: &'a [u8],
        next: &mut Option<&'a [u8]>,
    ) -> Result<()> {
        let branch = self.branches.last().cloned().ok_or(NO_IF_ELSE)?;
        if branch.last {
            return Err(MORE_ELSE);
        }
        let turn = !branch.done;
        let mut new = Branch {
            runs: false,
            done: true,
            last: !asks,
        };
        self.branches.pop();
        self.branches.push(new.clone());
        let yes = match (asks, turn) {
            (true, true) => self.last_value(args, next)?.is_true()?,
            (true, false) => {
                *next = self.unread_condition(args);
                false
            }
            (false, turn) => {
                *next = self.after(args)?;
                turn
            }
        };
        (new.runs, new.done) = (yes, yes || !turn);
        self.branches.pop();
        self.branches.push(new);
        Ok(())
    }
    /// What comes after a condition that nobody asks about.
    fn unread_condition<'a>(&mut self, args: &'a [u8]) -> Option<&'a [u8]> {
        let rest = self.evaluate(args, true).map(|(_, rest)| rest);
        rest.and_then(|rest| self.after(rest)).unwrap_or(None)
    }
    /// The texts of some expressions, with a blank between them.
    fn values<'a>(&mut self, args: &'a [u8], next: &mut Option<&'a [u8]>) -> Result<Vec<u8>> {
        let mut parts = Vec::new();
        let mut rest = args.trim_ascii_start();
        while !matches!(rest, [] | [b'|', ..]) && !(rest[0] == b'"' && !rest[1..].contains(&b'"')) {
            let (value, tail) = self.evaluate(rest, false)?;
            parts.push(value.text());
            rest = tail.trim_ascii_start();
        }
        *next = self.after(rest)?;
        Ok(parts.join(&b' '))
    }
    fn echo<'a>(
        &mut self,
        args: &'a [u8],
        keeps: bool,
        next: &mut Option<&'a [u8]>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let text = self.values(args, next)?;
        if keeps {
            self.messages.push(text.clone());
        }
        let mut shown = seen(&text).into_owned();
        shown.push(b'\n');
        out.write_all(&shown).map_err(|_| WRITE)
    }
    /// :let: Vim's reference manual, :let-=.
    fn assign<'a>(&mut self, args: &'a [u8], next: &mut Option<&'a [u8]>) -> Result<()> {
        let mut s = args.trim_ascii_start();
        let kind = s[0];
        let target = match kind {
            b'&' | b'@' | b'$' => {
                s = &s[1..];
                match kind {
                    b'@' => {
                        let (target, rest) = s.split_at(s.len().min(1));
                        s = rest;
                        target
                    }
                    _ => {
                        let scope = usize::from(matches!(s, [b'g' | b'l', b':', ..])) * 2;
                        let count = s[scope..].iter().take_while(|b| is_name(b)).count();
                        let (target, rest) = s.split_at(scope + count);
                        s = rest;
                        target
                    }
                }
            }
            _ => name(&mut s),
        };
        s = s.trim_ascii_start();
        let signs: [&[u8]; 5] = [b"..=", b".=", b"+=", b"-=", b"="];
        let sign = signs.into_iter().find(|sign| s.starts_with(sign));
        let Some(sign) = sign.filter(|_| !target.is_empty() && !s.starts_with(b"=<<")) else {
            // Lists, and one that shows variables.
            return Err(SCRIPT);
        };
        let value = self.last_value(&s[sign.len()..], next)?;
        let before = |old: Option<Value>| {
            Ok(match sign {
                b"=" => value.clone(),
                b"+=" | b"-=" => old.unwrap_or(Number(0)).with(sign[0], &value)?,
                _ => Text([old.map_or(Vec::new(), |old| old.text()), value.text()].concat()),
            })
        };
        match kind {
            b'&' => {
                let old = match target {
                    [b'g' | b'l', b':', name @ ..] => self.option_for(name),
                    name => self.option_for(name),
                };
                let value = before(old)?;
                self.set_value(target, &value)
            }
            b'@' => {
                let register = target.first().copied().unwrap_or(b'"');
                let value = before(Some(Text(self.register_text(register))))?.text();
                self.fill_register(register, &value)
            }
            b'$' => Err("Variables of the environment cannot be set here"),
            _ => {
                if target.starts_with(b"v:") {
                    return Err(self.blame(target, LOCKED));
                }
                let value = before(self.variable(target))?;
                let name = self.variable_name(target);
                if let b"g:mapleader" | b"g:maplocalleader" = &name[..] {
                    let which = usize::from(name.ends_with(b"localleader"));
                    self.maps.set_leader(which, Some(value.text()));
                }
                self.variables.insert(name, value);
                Ok(())
            }
        }
    }
    fn fill_register(&mut self, register: u8, text: &[u8]) -> Result<()> {
        if register == b'/' {
            self.last_pattern = text.to_vec();
            return Ok(());
        }
        if !register.is_ascii_alphanumeric() && !b"\"@-".contains(&register) {
            return Err(self.blame(&[register], "Invalid register"));
        }
        let register = if register == b'@' { b'"' } else { register };
        let (lines, shape) = match text.strip_suffix(b"\n") {
            Some(text) => (text, super::buffer::RegisterShape::Lines),
            None => (text, super::buffer::RegisterShape::Chars),
        };
        let lines = lines.split(|&b| b == b'\n').map(Into::into).collect();
        self.buffer.set_register(register, lines, shape);
        Ok(())
    }
    fn forget_variables(&mut self, args: &[u8]) -> Result<()> {
        let force = args.starts_with(b"!");
        for name in trimmed(&args[usize::from(force)..]).split(|&b| b == b' ') {
            let whole = self.variable_name(name);
            if self.variables.remove(&whole).is_none() && !force {
                return Err(self.blame(name, NO_VARIABLE));
            }
            if let b"g:mapleader" | b"g:maplocalleader" = &whole[..] {
                let which = usize::from(whole.ends_with(b"localleader"));
                self.maps.set_leader(which, None);
            }
        }
        Ok(())
    }
}

/// The functions that are here, each with one argument but mkdir.
const FUNCTIONS: &[&[u8]] = &[
    b"abs",
    b"ceil",
    b"clearmatches",
    b"col",
    b"empty",
    b"executable",
    b"exists",
    b"expand",
    b"filereadable",
    b"float2nr",
    b"floor",
    b"getcwd",
    b"getline",
    b"glob",
    b"has",
    b"isdirectory",
    b"len",
    b"line",
    b"matchadd",
    b"matchdelete",
    b"mkdir",
    b"mode",
    b"round",
    b"sqrt",
    b"str2float",
    b"strftime",
    b"strlen",
    b"tolower",
    b"toupper",
    b"trunc",
];
