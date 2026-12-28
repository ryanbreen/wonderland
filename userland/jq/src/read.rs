//! Reading JSON: many values in a row, whole or as the events of `--stream`, from a source that
//! gives its text in pieces. A value is there as soon as its last byte is.
use crate::number;
use crate::object::Object;
use crate::value::{Text, Value};
use bu_bytes::{count_byte, find_byte};
use bu_json::text::{plain, unescape, Fault};
use std::collections::VecDeque;

/// How many arrays, objects, and names can be around a value.
const DEEPEST: usize = 256;
/// The least room for a piece of text.
const PIECE: usize = 1 << 16;
/// What begins a text in the format of `--seq` (RFC 7464).
const RECORD: u8 = 0x1e;
const PAIRS: &str = "Objects must consist of key:value pairs";

/// Where text comes from.
pub trait Source {
    /// Put more text into the buffer, and tell how much. Zero is the end of all of it.
    fn read(&mut self, buffer: &mut [u8]) -> usize;
    /// Whether what was read last is the first piece of another file.
    fn is_new(&mut self) -> bool;
}
/// No source: all of the text is in the buffer.
impl Source for () {
    fn read(&mut self, _: &mut [u8]) -> usize {
        0
    }
    fn is_new(&mut self) -> bool {
        false
    }
}

enum Token {
    /// One of `[]{}:,`, or what begins a text.
    Mark(u8),
    Value(Value),
    End,
}
/// An array or an object that is not at its end. An object may have a name that waits for its
/// value.
enum Open {
    Array(Vec<Value>),
    Object(Object, Option<Text>),
}
type Result<T> = std::result::Result<T, String>;

/// A container around a place in the text, for `--stream`.
struct Level {
    object: bool,
    /// Whether the member that is being read has its name.
    named: bool,
    /// Whether a comma was read.
    more: bool,
}
/// What came before a place in the text.
#[derive(Default)]
enum Before {
    #[default]
    Nothing,
    Leaf(Value),
    /// A container, whose events are out already.
    Container,
}
#[derive(Default)]
struct Events {
    path: Vec<Value>,
    open: Vec<Level>,
    before: Before,
    ready: VecDeque<Value>,
}

pub struct Reader<S> {
    pub source: S,
    buffer: Vec<u8>,
    /// What of the buffer is text that was not read yet.
    at: usize,
    end: usize,
    ended: bool,
    /// Whether the byte after a word was looked at. An error counts it.
    past: bool,
    /// Whether the rest of a line was left out, which an error does.
    skipped: bool,
    /// Where the text begins that the next two do not have.
    base: usize,
    /// The lines that ended in the text before that, and the bytes since.
    lines: usize,
    column: usize,
    /// The lines that ended in this file before this place in the buffer.
    counted: usize,
    file_lines: usize,
    /// Whether a value can only follow what begins a text.
    pub records: bool,
    /// Whether this is in a text, and whether there was any.
    inside: bool,
    any: bool,
    events: Events,
}

impl Reader<()> {
    /// A reader for a text that is there already.
    pub fn of(text: &[u8]) -> Self {
        let mut reader = Self::new(());
        reader.buffer = text.to_vec();
        reader.end = text.len();
        reader
    }
}

/// The only value in a text.
pub fn parse(text: &str) -> Result<Value> {
    let mut reader = Reader::of(text.as_bytes());
    let placed = |reason: String| format!("{reason} (while parsing '{text}')");
    let value = reader.value().map_err(placed)?;
    let value = value.ok_or_else(|| placed("Expected JSON value".into()))?;
    match reader.value().map_err(placed)? {
        None => Ok(value),
        Some(_) => Err(placed("Unexpected extra JSON values".into())),
    }
}

fn fault(fault: Fault) -> &'static str {
    match fault {
        Fault::Escape => "Invalid escape",
        Fault::Short => "Invalid \\uXXXX escape",
        Fault::Digits => "Invalid characters in \\uXXXX escape",
        Fault::Pair => "Invalid \\uXXXX\\uXXXX surrogate pair escape",
        Fault::Control => {
            "Invalid string: control characters from U+0000 through U+001F must be escaped"
        }
    }
}

/// The value of a word without quotes.
fn word(word: &[u8]) -> std::result::Result<Value, &'static str> {
    // Like the text of a C program, a word ends at a NUL.
    let word = word.split(|byte| *byte == 0).next().unwrap_or_default();
    let named = match word {
        [b't', ..] => (word == b"true").then_some(Value::Bool(true)),
        [b'f', ..] => (word == b"false").then_some(Value::Bool(false)),
        [b'n', b'u', ..] => (word == b"null").then_some(Value::Null),
        _ => return number::canonical(word).ok_or("Invalid numeric literal"),
    };
    named.ok_or("Invalid literal")
}

impl<S: Source> Reader<S> {
    pub fn new(source: S) -> Self {
        Self {
            source,
            buffer: Vec::new(),
            at: 0,
            end: 0,
            ended: false,
            past: false,
            skipped: false,
            base: 0,
            lines: 0,
            column: 0,
            counted: 0,
            file_lines: 0,
            records: false,
            inside: false,
            any: false,
            events: Events::default(),
        }
    }

    /// Get more text after what is left, which moves to the start of the buffer.
    #[cold]
    fn fill(&mut self) -> bool {
        if self.ended {
            return false;
        }
        let gone = &self.buffer[..self.at];
        (self.lines, self.column) = self.position(self.at);
        self.base = 0;
        self.file_lines += newlines(&gone[self.counted.min(self.at)..]);
        self.counted = self.counted.saturating_sub(self.at);
        self.buffer.copy_within(self.at..self.end, 0);
        self.end -= self.at;
        self.at = 0;
        if self.buffer.len() - self.end < PIECE / 2 {
            self.buffer.resize((self.buffer.len() * 2).max(PIECE), 0);
        }
        let count = self.source.read(&mut self.buffer[self.end..]);
        if self.source.is_new() {
            self.file_lines = 0;
            self.counted = self.end;
        }
        self.end += count;
        self.ended = count == 0;
        !self.ended
    }

    /// The lines before a place in the buffer, and the bytes since the last one.
    fn position(&self, place: usize) -> (usize, usize) {
        let text = &self.buffer[self.base..place];
        match text.iter().rposition(|byte| *byte == b'\n') {
            None => (self.lines, self.column + text.len()),
            Some(last) => (self.lines + newlines(text), text.len() - last - 1),
        }
    }

    /// The lines of this file that were read, with the one that holds this place unless each
    /// line is a value.
    pub fn line_number(&mut self, whole: bool) -> usize {
        if !whole || self.skipped {
            self.file_lines += newlines(&self.buffer[self.counted..self.at.max(self.counted)]);
            self.counted = self.at.max(self.counted);
            return self.file_lines;
        }
        // The line of this place counts already, or nothing of it was read.
        if self.at <= self.counted {
            return self.file_lines;
        }
        let rest = &self.buffer[self.at..self.end];
        let line = find_byte(rest, b'\n').map_or(self.end, |newline| self.at + newline + 1);
        self.file_lines += newlines(&self.buffer[self.counted..line]);
        self.counted = line;
        self.file_lines
    }

    /// What comes now is the start of no line.
    pub fn forget_lines(&mut self) {
        self.file_lines = 0;
        self.counted = self.at;
    }

    fn error(&self, reason: &str) -> String {
        let (line, column) = self.position(self.at + usize::from(self.past));
        let end = if self.ended && self.at == self.end { " at EOF" } else { "" };
        format!("{reason}{end} at line {}, column {column}", line + 1)
    }

    /// The next mark or value.
    #[inline]
    fn token(&mut self) -> Result<Token> {
        self.past = false;
        self.skipped = false;
        loop {
            if self.at == self.end && !self.fill() {
                return Ok(Token::End);
            }
            let byte = self.buffer[self.at];
            match byte {
                b' ' | b'\t' | b'\n' | b'\r' => self.at += 1,
                b'"' => return self.string().map(|text| Token::Value(text.into())),
                b'[' | b']' | b'{' | b'}' | b':' | b',' => {
                    self.at += 1;
                    return Ok(Token::Mark(byte));
                }
                RECORD if self.records => {
                    self.at += 1;
                    return Ok(Token::Mark(byte));
                }
                0xef if self.at == 0 && self.lines == 0 && self.column == 0 => self.mark()?,
                _ => return self.word().map(Token::Value),
            }
        }
    }

    /// Go over the mark that some programs put before UTF-8.
    fn mark(&mut self) -> Result<()> {
        while self.end - self.at < 3 && self.fill() {}
        if self.buffer[self.at..self.end].starts_with(b"\xef\xbb\xbf") {
            self.at += 3;
            return Ok(());
        }
        Err("Malformed BOM".into())
    }

    fn word(&mut self) -> Result<Value> {
        let mut length = 0;
        loop {
            let rest = &self.buffer[self.at + length..self.end];
            let more = rest.iter().position(|&byte| {
                matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'[' | b']' | b'{' | b'}')
                    || matches!(byte, b':' | b',' | b'"')
                    || byte == RECORD && self.records
            });
            if let Some(more) = more {
                length += more;
                self.past = true;
                break;
            }
            length += rest.len();
            if !self.fill() {
                break;
            }
        }
        let value = word(&self.buffer[self.at..self.at + length]);
        self.at += length;
        value.map_err(|reason| self.error(reason))
    }

    #[inline]
    fn string(&mut self) -> Result<Text> {
        let mut length = 1;
        let mut simple = true;
        loop {
            let (more, _) = plain::<false>(&self.buffer[self.at + length..self.end]);
            length += more;
            match self.buffer[self.at..self.end].get(length) {
                Some(b'"') => break,
                Some(&RECORD) if self.records => {
                    self.at += length;
                    self.past = true;
                    return Err(self.error("Truncated value"));
                }
                // Whatever follows a backslash does not end the string.
                Some(byte) => {
                    simple = false;
                    length += if *byte == b'\\' { 2 } else { 1 };
                    if self.at + length < self.end {
                        continue;
                    }
                    length -= if *byte == b'\\' { 2 } else { 1 };
                }
                None => {}
            }
            if !self.fill() {
                self.at = self.end;
                return Err(self.error("Unfinished string"));
            }
        }
        let text = self.at + 1..self.at + length;
        self.at = text.end + 1;
        if simple {
            return Ok(self.buffer[text].into());
        }
        let mut out = Vec::with_capacity(text.len());
        match unescape(&self.buffer[text], &mut out) {
            Ok(()) => Ok(out[..].into()),
            Err(wrong) => Err(self.error(fault(wrong))),
        }
    }

    /// Go to the start of the next text, if texts have one.
    fn start(&mut self) -> Result<bool> {
        while self.records && !self.inside {
            let rest = &self.buffer[self.at..self.end];
            if let Some(more) = find_byte(rest, RECORD) {
                self.at += more + 1;
                self.inside = true;
                self.any = true;
                break;
            }
            self.at = self.end;
            if !self.fill() {
                self.past = false;
                let any = std::mem::replace(&mut self.any, true);
                return if any { Ok(false) } else { Err(self.error("Unfinished abandoned text")) };
            }
        }
        Ok(true)
    }

    /// The next value, or nothing at the end.
    #[inline]
    pub fn value(&mut self) -> Result<Option<Value>> {
        if !self.records {
            return self.whole();
        }
        if !self.start()? {
            return Ok(None);
        }
        let value = self.whole().and_then(|value| self.finished(value));
        self.inside &= value.is_ok();
        value
    }
    /// Go on after an error with the next line. What is left out has no part in later places.
    pub fn skip(&mut self) {
        self.events = Events::default();
        self.skipped = true;
        let place = self.position((self.at + usize::from(self.past)).min(self.end));
        loop {
            if let Some(more) = find_byte(&self.buffer[self.at..self.end], b'\n') {
                self.at += more + 1;
                break;
            }
            self.at = self.end;
            if !self.fill() {
                break;
            }
        }
        self.base = self.at;
        (self.lines, self.column) = place;
    }

    /// Whether a number has ended, and was not cut off.
    fn finished(&mut self, value: Option<Value>) -> Result<Option<Value>> {
        let number = value.as_ref().is_some_and(|value| value.number().is_some());
        let next = self.buffer[self.at..self.end].first();
        match next {
            None if number => {}
            Some(&RECORD) if self.past => {
                if !number {
                    return Err(self.error("Truncated value"));
                }
            }
            _ => return Ok(value),
        }
        Err(self.error("Potentially truncated top-level numeric value"))
    }

    /// Whether a word at the top is followed by what cannot be there, which is an error soon.
    #[inline]
    fn is_joined(&self) -> bool {
        let next = self.buffer[self.at..self.end].first();
        self.past && matches!(next, Some(b',' | b':' | b']' | b'}'))
    }

    fn whole(&mut self) -> Result<Option<Value>> {
        let mut open: Vec<Open> = Vec::new();
        let mut depth = 0;
        let mut value: Option<Value> = None;
        loop {
            let mark = match self.token()? {
                Token::Value(new) => {
                    if open.is_empty() {
                        // What is before a comma was not a value of its own.
                        if self.is_joined() {
                            continue;
                        }
                        return Ok(Some(new));
                    }
                    if value.is_some() {
                        return Err(self.error("Expected separator between values"));
                    }
                    value = Some(new);
                    continue;
                }
                Token::End if open.is_empty() => return Ok(None),
                Token::End => return Err(self.error("Unfinished JSON term")),
                Token::Mark(mark) => mark,
            };
            match (mark, value.take()) {
                (b'[' | b'{', None) => {
                    if depth == DEEPEST {
                        return Err(self.error("Exceeds depth limit for parsing"));
                    }
                    depth += 1;
                    open.push(match mark {
                        b'[' => Open::Array(Vec::new()),
                        _ => Open::Object(Object::default(), None),
                    });
                }
                (b'[' | b'{', _) => return Err(self.error("Expected separator between values")),
                (b':', None) => return Err(self.error("Expected string key before ':'")),
                (b':', Some(key)) => match open.last_mut() {
                    Some(Open::Object(_, name @ None)) => {
                        let Ok(key) = key.into_text() else {
                            return Err(self.error("Object keys must be strings"));
                        };
                        if depth == DEEPEST {
                            return Err(self.error("Exceeds depth limit for parsing"));
                        }
                        depth += 1;
                        *name = Some(key);
                    }
                    _ => return Err(self.error("':' not as part of an object")),
                },
                (b',', None) => return Err(self.error("Expected value before ','")),
                (b',', Some(new)) => match open.last_mut() {
                    Some(Open::Array(items)) => items.push(new),
                    Some(Open::Object(object, name)) => {
                        let Some(name) = name.take() else {
                            return Err(self.error(PAIRS));
                        };
                        object.insert(name, new);
                        depth -= 1;
                    }
                    None => return Err(self.error("Expected value before ','")),
                },
                (b']', last) => {
                    let Some(Open::Array(mut items)) = open.pop() else {
                        return Err(self.error("Unmatched ']'"));
                    };
                    match last {
                        Some(last) => items.push(last),
                        None if items.is_empty() => {}
                        None => return Err(self.error("Expected another array element")),
                    }
                    depth -= 1;
                    value = Some(items.into());
                }
                (b'}', last) => {
                    let object = match (open.pop(), last) {
                        (Some(Open::Object(mut object, Some(name))), Some(last)) => {
                            object.insert(name, last);
                            depth -= 1;
                            object
                        }
                        (Some(Open::Object(_, None) | Open::Array(_)), Some(_)) => {
                            return Err(self.error(PAIRS));
                        }
                        (Some(Open::Object(object, None)), None) if object.len() == 0 => object,
                        (Some(Open::Object(_, None)), None) => {
                            return Err(self.error("Expected another key-value pair"));
                        }
                        _ => return Err(self.error("Unmatched '}'")),
                    };
                    depth -= 1;
                    value = Some(object.into());
                }
                // The start of another text. At the top it says nothing.
                _ if open.is_empty() => {}
                _ => {
                    self.at -= 1;
                    self.past = true;
                    return Err(self.error("Truncated value"));
                }
            }
            if open.is_empty() && value.is_some() {
                return Ok(value);
            }
        }
    }

    /// The next event of `--stream`: a path with a leaf, or alone at the end of a container.
    pub fn event(&mut self) -> Result<Option<Value>> {
        loop {
            if let Some(event) = self.events.ready.pop_front() {
                return Ok(Some(event));
            }
            if self.events.open.is_empty() && !self.start()? {
                return Ok(None);
            }
            let event = self.next_event();
            self.inside &= event.is_ok();
            if let Some(event) = event? {
                return Ok(event);
            }
        }
    }

    fn next_event(&mut self) -> Result<Option<Option<Value>>> {
        let token = self.token()?;
        let events = &mut self.events;
        let reason = match token {
            Token::End if events.open.is_empty() => return Ok(Some(None)),
            Token::End => "Unfinished JSON term".into(),
            Token::Value(value) if events.open.is_empty() => {
                if self.is_joined() {
                    return Ok(None);
                }
                let value = if self.records { self.finished(Some(value))? } else { Some(value) };
                let event = value.map(|value| vec![Vec::new().into(), value].into());
                return Ok(Some(event));
            }
            Token::Value(value) => match events.before {
                Before::Nothing => {
                    events.before = Before::Leaf(value);
                    return Ok(None);
                }
                _ => "Expected separator between values".into(),
            },
            Token::Mark(RECORD) if events.open.is_empty() => return Ok(None),
            Token::Mark(RECORD) => {
                self.at -= 1;
                self.past = true;
                "Truncated value".into()
            }
            Token::Mark(mark) => match events.mark(mark) {
                Ok(()) => return Ok(None),
                Err(reason) => reason,
            },
        };
        Err(self.error(&reason))
    }

    /// The path to the place of an error in the events, which are over with it.
    pub fn place(&mut self) -> Value {
        std::mem::take(&mut self.events).path.into()
    }

    /// The next line without its end, or nothing at the end. A line can go on in the next file.
    pub fn line(&mut self) -> Option<Value> {
        let mut length = 0;
        loop {
            let rest = &self.buffer[self.at + length..self.end];
            if let Some(more) = find_byte(rest, b'\n') {
                length += more;
                break;
            }
            length += rest.len();
            if !self.fill() {
                break;
            }
        }
        if length == 0 && self.at == self.end {
            return None;
        }
        let line = Text::from(&self.buffer[self.at..self.at + length]);
        self.at = (self.at + length + 1).min(self.end);
        Some(line.into())
    }

    /// All text that is left.
    pub fn rest(&mut self) -> Value {
        while self.fill() {}
        let text = Text::from(&self.buffer[self.at..self.end]);
        self.at = self.end;
        text.into()
    }
}

fn newlines(text: &[u8]) -> usize {
    count_byte(text, b'\n')
}

impl Events {
    fn leaf(&mut self, value: Value) {
        self.ready.push_back(vec![self.path.clone().into(), value].into());
    }

    fn mark(&mut self, mark: u8) -> Result<()> {
        let before = std::mem::take(&mut self.before);
        let level = self.open.last_mut();
        match (mark, before) {
            (b'[' | b'{', Before::Nothing) => {
                match level {
                    Some(Level { object: true, named: false, more }) => {
                        let after = if *more { "',' in object" } else { "'{'" };
                        let mark = char::from(mark);
                        return Err(format!("Expected string key after {after}, not '{mark}'"));
                    }
                    _ => {}
                }
                let object = mark == b'{';
                self.open.push(Level { object, named: false, more: false });
                self.path.push(if object { Value::Null } else { 0.0.into() });
            }
            (b'[' | b'{', _) => return Err("Expected a separator between values".into()),
            (b':', before) => {
                let Some(level) = level.filter(|level| level.object) else {
                    return Err("':' not as part of an object".into());
                };
                match before {
                    Before::Leaf(key) if key.text().is_some() && !level.named => {
                        level.named = true;
                        self.path.pop();
                        self.path.push(key);
                    }
                    Before::Leaf(_) => return Err("Object keys must be strings".into()),
                    _ => return Err("Expected string key before ':'".into()),
                }
            }
            (b',', Before::Nothing) => return Err("Expected value before ','".into()),
            (b',', before) => {
                let Some(level) = level else { return Err("Expected value before ','".into()) };
                if level.object && !level.named {
                    return Err(PAIRS.into());
                }
                let array = !level.object;
                (level.named, level.more) = (false, true);
                if let Before::Leaf(value) = before {
                    self.leaf(value);
                }
                let last = self.path.pop().and_then(|last| last.number());
                self.path.push(match last {
                    Some(number) if array => (number + 1.0).into(),
                    _ => Value::Null,
                });
            }
            (_, before) => {
                let object = mark == b'}';
                let mark = char::from(mark);
                let nothing = matches!(before, Before::Nothing);
                match level {
                    None => return Err(format!("Unmatched '{mark}' at the top-level")),
                    Some(level) if nothing && level.more && !level.named => {
                        return Err(match object {
                            true => "Expected another key:value pair".into(),
                            false => "Expected another array element".into(),
                        });
                    }
                    Some(level) if level.object != object => {
                        let around = if object { "array" } else { "object" };
                        return Err(format!("Unmatched '{mark}' in the middle of an {around}"));
                    }
                    Some(level) if level.named && nothing => {
                        return Err("Missing value in key:value pair".into());
                    }
                    Some(level) if object && !level.named && !nothing => return Err(PAIRS.into()),
                    Some(_) => {}
                }
                if let Before::Leaf(value) = before {
                    self.leaf(value);
                }
                if !nothing {
                    self.ready.push_back(vec![self.path.clone().into()].into());
                }
                self.open.pop();
                self.path.pop();
                if nothing {
                    self.leaf(if object { Object::default().into() } else { Vec::new().into() });
                }
                if !self.open.is_empty() {
                    self.before = Before::Container;
                }
            }
        }
        Ok(())
    }
}
