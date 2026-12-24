//! The tokens of a charmap(5), repertoiremap(5), or locale(5) source.
use crate::charmap::{Charmap, Repertoire};
use crate::ctype::Translit;
use crate::report::Report;
use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Eof,
    Eol,
    Number(u32),
    MinusOne,
    Word(Vec<u8>),
    /// A string in the character map, and as code points. Either is missing
    /// when one of its characters has no such form.
    Text(Option<Vec<u8>>, Option<Vec<u32>>),
    /// A character of the source, as `<U0041>` or in UTF-8.
    Code(u32),
    /// Another symbolic name, without its angle brackets.
    Symbol(Vec<u8>),
    /// A sequence of escaped bytes outside a string.
    Bytes(Vec<u8>),
    Semicolon,
    Comma,
    Open,
    Close,
    Range(Range),
    Other(u8),
}

/// How an ellipsis counts: `..` in hexadecimal and `....` in decimal over the
/// numbers in names, `...` over the encoded bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Range {
    Hexadecimal(u32),
    Decimal(u32),
    Absolute,
}

/// What a string needs from the rest of the locale to become bytes.
pub struct Names<'a> {
    pub charmap: &'a Charmap,
    pub repertoire: &'a Repertoire,
    pub translit: Option<&'a Translit>,
}

pub struct Lexer<'a> {
    pub file: Vec<u8>,
    data: Cow<'a, [u8]>,
    at: usize,
    next_line: usize,
    /// The line of the last token.
    pub line: usize,
    pub escape: u8,
    pub comment: u8,
    pub report: &'a Report,
    /// Whether errors are left out.
    pub muted: bool,
    /// The last token was the end of a line, or of the file.
    ended: bool,
}

/// The code point of `U0041` and of `U0001F600`: four or eight digits.
pub fn code(name: &[u8]) -> Option<u32> {
    let digits = name.strip_prefix(b"U")?;
    if !matches!(digits.len(), 4 | 8) || !digits.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    u32::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
}

/// The first character of UTF-8 text, and its length.
fn scalar(text: &[u8]) -> Option<(char, usize)> {
    let head = &text[..text.len().min(4)];
    let valid = match std::str::from_utf8(head) {
        Ok(s) => s,
        Err(e) => std::str::from_utf8(&head[..e.valid_up_to()]).ok()?,
    };
    valid.chars().next().map(|c| (c, c.len_utf8()))
}

impl<'a> Lexer<'a> {
    pub fn new(file: &[u8], data: impl Into<Cow<'a, [u8]>>, report: &'a Report) -> Self {
        Self {
            file: file.to_vec(),
            data: data.into(),
            at: 0,
            next_line: 1,
            line: 1,
            escape: b'\\',
            comment: b'#',
            report,
            muted: false,
            ended: true,
        }
    }

    pub fn error(&self, message: impl AsRef<[u8]>) {
        if !self.muted {
            self.report.source(&self.file, self.line, message);
        }
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.at).copied()
    }
    fn after(&self, n: usize) -> Option<u8> {
        self.data.get(self.at + n).copied()
    }

    /// Pass an escaped line end, which joins two lines.
    fn joined(&mut self) -> bool {
        if self.peek() != Some(self.escape) || self.after(1) != Some(b'\n') {
            return false;
        }
        self.at += 2;
        self.next_line += 1;
        true
    }

    /// The value of `escape_char` or `comment_char`: the next byte.
    pub fn setting(&mut self) -> Option<u8> {
        while self.peek().is_some_and(|b| b == b' ' || b == b'\t') {
            self.at += 1;
        }
        let byte = self.peek().filter(|&b| b != b'\n')?;
        self.at += 1;
        self.skip_line();
        Some(byte)
    }

    /// Drop the lines up to `END` and this name, or up to the end.
    pub fn skip_section(&mut self, name: &[u8]) {
        while self.at < self.data.len() {
            let rest = &self.data[self.at..];
            let end = rest.iter().position(|&b| b == b'\n');
            let line = &rest[..end.unwrap_or(rest.len())];
            let mut words = line
                .split(u8::is_ascii_whitespace)
                .filter(|word| !word.is_empty());
            let found = words.next() == Some(b"END") && words.next() == Some(name);
            self.at += line.len() + usize::from(end.is_some());
            self.next_line += usize::from(end.is_some());
            if found {
                break;
            }
        }
        self.ended = true;
    }

    /// Drop the rest of the line, with its end.
    pub fn skip_line(&mut self) {
        if self.ended {
            return;
        }
        self.ended = true;
        while let Some(b) = self.peek() {
            if self.joined() {
                continue;
            }
            self.at += 1;
            if b == b'\n' {
                self.next_line += 1;
                return;
            }
        }
    }

    /// Drop the rest of the line, which `complain` says must be empty.
    pub fn finish_line(&mut self, names: &Names<'_>, complain: impl FnOnce(&Self)) {
        match self.next(names) {
            Token::Eol | Token::Eof => {}
            _ => {
                complain(self);
                self.skip_line();
            }
        }
    }

    /// The characters and names in a string, when one is next. There are none
    /// after an error.
    pub fn parts(&mut self) -> Option<Option<Vec<Token>>> {
        while self.joined() || matches!(self.peek(), Some(b' ' | b'\t')) {
            if matches!(self.peek(), Some(b' ' | b'\t')) {
                self.at += 1;
            }
        }
        if self.peek() != Some(b'"') {
            return None;
        }
        self.at += 1;
        self.line = self.next_line;
        let mut parts = Vec::new();
        loop {
            while self.joined() {}
            let Some(b) = self.peek().filter(|&b| b != b'\n') else {
                self.error("unterminated string");
                return Some(None);
            };
            self.at += 1;
            parts.push(match b {
                b'"' => return Some(Some(parts)),
                b'<' => match self.symbol() {
                    Token::Other(_) => return Some(None),
                    token => token,
                },
                _ if b == self.escape => {
                    let Some(b) = self.peek() else {
                        continue;
                    };
                    self.at += 1;
                    Token::Code(u32::from(b))
                }
                _ => match scalar(&self.data[self.at - 1..]) {
                    Some((c, len)) => {
                        self.at += len - 1;
                        Token::Code(c as u32)
                    }
                    None => {
                        self.error("invalid UTF-8 sequence in string");
                        return Some(None);
                    }
                },
            });
        }
    }

    /// Whether nothing follows on this line. If so, its end is read too.
    pub fn at_line_end(&mut self, names: &Names<'_>) -> bool {
        let before = (self.at, self.next_line, self.line, self.muted);
        self.muted = true;
        self.ended = matches!(self.token(names), Token::Eol | Token::Eof);
        self.muted = before.3;
        if !self.ended {
            (self.at, self.next_line, self.line, _) = before;
        }
        self.ended
    }

    pub fn next(&mut self, names: &Names<'_>) -> Token {
        let token = self.token(names);
        self.ended = matches!(token, Token::Eol | Token::Eof);
        token
    }

    fn token(&mut self, names: &Names<'_>) -> Token {
        loop {
            while self.joined() {}
            self.line = self.next_line;
            let Some(b) = self.peek() else {
                return Token::Eof;
            };
            match b {
                b'\n' => {
                    self.at += 1;
                    self.next_line += 1;
                    return Token::Eol;
                }
                _ if b.is_ascii_whitespace() || b == 0x0b => self.at += 1,
                _ if b == self.comment => {
                    // An escaped line end carries the line on, comment or not.
                    while !self.joined() && self.peek().is_some_and(|b| b != b'\n') {
                        self.at += 1;
                    }
                }
                _ => break,
            }
        }
        let b = self.data[self.at];
        if b == self.escape {
            return self.escaped();
        }
        self.at += 1;
        match b {
            b';' => Token::Semicolon,
            b',' => Token::Comma,
            b'(' => Token::Open,
            b')' => Token::Close,
            b'"' => self.text(names),
            b'<' => self.symbol(),
            b'.' if self.peek() == Some(b'.') => self.range(),
            b'-' if self.peek() == Some(b'1') && !self.after(1).is_some_and(word_byte) => {
                self.at += 1;
                Token::MinusOne
            }
            b'0'..=b'9' => {
                let mut value = u32::from(b - b'0');
                while let Some(b @ b'0'..=b'9') = self.peek() {
                    // The reference keeps the low 32 bits of a long number.
                    value = value.wrapping_mul(10).wrapping_add(u32::from(b - b'0'));
                    self.at += 1;
                }
                Token::Number(value)
            }
            _ if b.is_ascii_alphabetic() || b == b'_' => {
                let start = self.at - 1;
                while self.peek().is_some_and(word_byte) {
                    self.at += 1;
                }
                Token::Word(self.data[start..self.at].to_vec())
            }
            0x80.. => match scalar(&self.data[self.at - 1..]) {
                Some((c, len)) => {
                    self.at += len - 1;
                    Token::Code(c as u32)
                }
                None => Token::Other(b),
            },
            _ => Token::Other(b),
        }
    }

    fn range(&mut self) -> Token {
        let mut dots = 1;
        while dots < 4 && self.peek() == Some(b'.') {
            self.at += 1;
            dots += 1;
        }
        let mut step = 1;
        if dots != 3 && self.peek() == Some(b'(') {
            let digits: Vec<u8> = self.data[self.at + 1..]
                .iter()
                .copied()
                .take_while(u8::is_ascii_digit)
                .take(9)
                .collect();
            let end = self.at + 1 + digits.len();
            let close = &vec![b'.'; dots];
            if self.data.get(end) == Some(&b')') && self.data[end + 1..].starts_with(close) {
                step = digits.iter().fold(0, |n, b| n * 10 + u32::from(b - b'0'));
                self.at = end + 1 + dots;
            }
        }
        match dots {
            2 => Token::Range(Range::Hexadecimal(step)),
            3 => Token::Range(Range::Absolute),
            _ => Token::Range(Range::Decimal(step)),
        }
    }

    /// The value of an escaped byte such as `/x41`, `/d65`, or `/101`.
    fn byte(&mut self) -> Option<u8> {
        let (base, max, skip) = match self.after(1)? {
            b'x' => (16, 2, 2),
            b'd' => (10, 3, 2),
            b'0'..=b'7' => (8, 3, 1),
            _ => return None,
        };
        let digits = self.data[self.at + skip..]
            .iter()
            .take(max)
            .take_while(|&&b| char::from(b).is_digit(base))
            .count();
        let from = self.at + skip;
        let value = std::str::from_utf8(&self.data[from..from + digits]).ok()?;
        // At least two digits, as POSIX says.
        if digits < 2 {
            return None;
        }
        let value = u32::from_str_radix(value, base).ok()?;
        self.at = from + digits;
        Some(value as u8)
    }

    fn escaped(&mut self) -> Token {
        let mut out = Vec::new();
        while self.peek() == Some(self.escape) {
            match self.byte() {
                Some(b) => out.push(b),
                None => {
                    self.at += 1;
                    if out.is_empty() {
                        return Token::Other(self.escape);
                    }
                    self.error("garbage at end of character code specification");
                    break;
                }
            }
        }
        Token::Bytes(out)
    }

    /// The name after `<`, up to its `>`.
    fn name(&mut self) -> Option<Vec<u8>> {
        let mut name = Vec::new();
        loop {
            let b = self.peek()?;
            if b == b'\n' {
                return None;
            }
            self.at += 1;
            if b == b'>' {
                return Some(name);
            }
            if b == self.escape {
                match self.peek() {
                    Some(b'\n') | None => return None,
                    Some(b) => {
                        name.push(b);
                        self.at += 1;
                    }
                }
            } else {
                name.push(b);
            }
        }
    }

    fn symbol(&mut self) -> Token {
        match self.name() {
            None => {
                self.error("unterminated symbolic name");
                Token::Other(b'<')
            }
            Some(name) => match code(&name) {
                Some(c) => Token::Code(c),
                None => Token::Symbol(name),
            },
        }
    }

    fn text(&mut self, names: &Names<'_>) -> Token {
        let mut bytes = Some(Vec::new());
        let mut wide = Some(Vec::new());
        fn add<T: Copy>(to: &mut Option<Vec<T>>, more: Option<&[T]>) {
            match (to.as_mut(), more) {
                (Some(to), Some(more)) => to.extend(more),
                _ => *to = None,
            }
        }
        loop {
            while self.joined() {}
            let Some(b) = self.peek().filter(|&b| b != b'\n') else {
                self.error("unterminated string");
                return Token::Text(None, None);
            };
            self.at += 1;
            let c = match b {
                b'"' => return Token::Text(bytes, wide),
                _ if b == self.escape => {
                    let Some(b) = self.peek() else {
                        continue;
                    };
                    self.at += 1;
                    add(&mut bytes, Some(&[b]));
                    add(&mut wide, Some(&[u32::from(b)]));
                    continue;
                }
                b'<' => {
                    let Some(name) = self.name() else {
                        self.error("unterminated string");
                        return Token::Text(None, None);
                    };
                    if name.is_empty() {
                        (bytes, wide) = (None, None);
                        continue;
                    }
                    match code(&name) {
                        Some(c) => c,
                        None => {
                            self.named(&name, names, &mut bytes, &mut wide);
                            continue;
                        }
                    }
                }
                0x80.. => match scalar(&self.data[self.at - 1..]) {
                    Some((c, len)) => {
                        self.at += len - 1;
                        c as u32
                    }
                    None => {
                        self.error("invalid UTF-8 sequence in string");
                        (bytes, wide) = (None, None);
                        continue;
                    }
                },
                _ => {
                    add(&mut bytes, Some(&[b]));
                    add(&mut wide, Some(&[u32::from(b)]));
                    continue;
                }
            };
            add(&mut wide, Some(&[c]));
            let encoded = names.charmap.encode(c).map(<[u8]>::to_vec).or_else(|| {
                names
                    .translit
                    .and_then(|t| t.representable(c, names.charmap))
            });
            add(&mut bytes, encoded.as_deref());
        }
    }

    fn named(
        &self,
        name: &[u8],
        names: &Names<'_>,
        bytes: &mut Option<Vec<u8>>,
        wide: &mut Option<Vec<u32>>,
    ) {
        let encoded = names.charmap.named(name);
        let value = names.repertoire.code(name);
        for (missing, table) in [
            (encoded.is_none(), "charmap"),
            (value.is_none(), "repertoire map"),
        ] {
            if missing {
                self.error([b"symbol `", name, b"' not in ", table.as_bytes()].concat());
            }
        }
        match (bytes.as_mut(), encoded) {
            (Some(to), Some(more)) => to.extend(more),
            _ => *bytes = None,
        }
        match (wide.as_mut(), value) {
            (Some(to), Some(c)) => to.push(c),
            _ => *wide = None,
        }
    }
}

fn word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}
