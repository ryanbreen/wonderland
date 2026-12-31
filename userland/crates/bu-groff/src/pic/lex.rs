//! The words of the picture language. The input is a stack, on which macros, the
//! bodies of loops, and files are put, so that everything is read by one reader.
use super::Failure;
use std::{collections::HashMap, rc::Rc};

/// How deep macros may stand in one another, and how much text they may make in all.
/// Both only end what would never end by itself.
const DEEPEST: usize = 500;
const MOST: usize = 200 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Number(f64),
    /// `2nd`.
    Ordinal(usize),
    /// `'th`.
    Th,
    Name(String),
    Label(String),
    Text(Vec<u8>),
    /// `.ne`, `.x`, or `.Name`.
    Dot(String),
    Op(&'static str),
    /// A line for the formatter.
    Line(Vec<u8>),
    Newline,
    End,
    Other(char),
}

const OPERATORS: &[&str] = &[
    "<->", "<-", "->", "<=", ">=", "==", "!=", "&&", "||", ":=", "(", ")", "[", "]", "{", "}", ",",
    ";", ":", "+", "-", "*", "/", "%", "^", "<", ">", "=", "!", "'", "`", ".",
];

#[derive(Debug)]
enum Rest {
    Nothing,
    /// The body of a loop, which starts again as long as the loop goes on.
    Loop(Loop),
}

#[derive(Clone, Debug)]
pub struct Loop {
    pub variable: String,
    pub limit: f64,
    pub step: f64,
    pub times: bool,
}

#[derive(Debug)]
struct Frame {
    text: Rc<[u8]>,
    at: usize,
    rest: Rest,
    /// Whether the lines of this text are counted.
    counted: bool,
}

#[derive(Debug, Default)]
pub struct Input {
    frames: Vec<Frame>,
    pub line: usize,
    line_start: bool,
    made: usize,
    /// What counts the text that all pictures of a page make.
    reach: bu_roff::Reach,
    tex: bool,
    /// What was wrong, but is no reason to give the picture up.
    pub faults: Vec<&'static str>,
}

pub type Macros = HashMap<String, Rc<[u8]>>;

fn word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// A body with its parameters replaced.
pub fn fill_in(body: &[u8], arguments: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len());
    let mut i = 0;
    while let Some(&c) = body.get(i) {
        i += 1;
        let digits = body[i..]
            .iter()
            .take(2)
            .take_while(|c| c.is_ascii_digit())
            .count();
        if c != b'$' || digits == 0 || body[i] == b'0' {
            out.push(c);
            continue;
        }
        let number = body[i..i + digits]
            .iter()
            .fold(0, |n, d| n * 10 + usize::from(d - b'0'));
        i += digits;
        if let Some(argument) = arguments.get(number - 1) {
            out.extend_from_slice(argument);
        }
    }
    out
}

impl Input {
    pub fn new(text: &[u8], line: usize, tex: bool, reach: bu_roff::Reach) -> Input {
        let frame = Frame {
            text: text.into(),
            at: 0,
            rest: Rest::Nothing,
            counted: true,
        };
        Input {
            frames: vec![frame],
            line,
            line_start: true,
            made: 0,
            reach,
            tex,
            faults: Vec::new(),
        }
    }

    /// Count text that a macro or a loop makes. False means that it is too much.
    fn pay(&mut self, length: usize) -> bool {
        self.made += length;
        self.made <= MOST && self.reach.pay(1 + length / 4)
    }

    /// Put text before what is still to be read.
    pub fn push(&mut self, text: Rc<[u8]>, each: Option<Loop>) -> Result<(), Failure> {
        if self.frames.len() >= DEEPEST {
            return Err("macros or loops stand too deep in one another".into());
        }
        if !self.pay(text.len() + 1) {
            return Err("the macros and loops of this picture make too much text".into());
        }
        let rest = each.map_or(Rest::Nothing, Rest::Loop);
        self.frames.push(Frame {
            text,
            at: 0,
            rest,
            counted: false,
        });
        Ok(())
    }

    fn peek_byte(&self, ahead: usize) -> Option<u8> {
        let mut ahead = ahead;
        for frame in self.frames.iter().rev() {
            let left = frame.text.len() - frame.at;
            if ahead < left {
                return Some(frame.text[frame.at + ahead]);
            }
            if matches!(frame.rest, Rest::Loop(_)) {
                return Some(b'\n');
            }
            ahead -= left;
        }
        None
    }

    fn byte(&mut self) -> Option<u8> {
        loop {
            let only = self.frames.len() == 1;
            let frame = self.frames.last_mut()?;
            if let Some(&c) = frame.text.get(frame.at) {
                frame.at += 1;
                if c == b'\n' && frame.counted {
                    self.line += 1;
                }
                self.line_start = c == b'\n';
                return Some(c);
            }
            if only || matches!(frame.rest, Rest::Loop(_)) {
                return None;
            }
            self.frames.pop();
        }
    }

    /// At the end of a loop's body, the loop. The caller decides whether it goes on.
    pub fn finished_loop(&mut self) -> Option<Loop> {
        while let Some(frame) = self.frames.last() {
            if frame.at < frame.text.len() {
                return None;
            }
            if let Rest::Loop(each) = &frame.rest {
                return Some(each.clone());
            }
            if self.frames.len() == 1 {
                return None;
            }
            self.frames.pop();
        }
        None
    }

    pub fn again(&mut self, goes_on: bool) -> Result<(), Failure> {
        if !goes_on {
            self.frames.pop();
            return Ok(());
        }
        let Some(frame) = self.frames.last_mut() else {
            return Ok(());
        };
        frame.at = 0;
        // A pass costs time also when its body is empty.
        let length = frame.text.len() + 64;
        match self.pay(length) {
            true => Ok(()),
            false => Err("a loop of this picture runs too long".into()),
        }
    }

    fn skip_blanks(&mut self) {
        loop {
            match self.peek_byte(0) {
                Some(b' ' | b'\t' | b'\r') => _ = self.byte(),
                Some(b'\\') if self.peek_byte(1) == Some(b'\n') => {
                    self.byte();
                    self.byte();
                    self.line_start = false;
                }
                Some(b'#') => {
                    while !matches!(self.peek_byte(0), None | Some(b'\n')) {
                        self.byte();
                    }
                }
                _ => return,
            }
        }
    }

    /// A body between braces, or between two of any character. Strings are skipped.
    pub fn body(&mut self) -> Result<Vec<u8>, Failure> {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.peek_byte(0) {
            self.byte();
        }
        let first = self.byte().ok_or("missing delimiter of a body")?;
        self.body_from(first)
    }

    fn body_from(&mut self, first: u8) -> Result<Vec<u8>, Failure> {
        let mut out = Vec::new();
        let (mut depth, mut quoted) = (0, false);
        while let Some(c) = self.byte() {
            if quoted {
                quoted = c != b'"' && c != b'\n';
                out.push(c);
                if c == b'\\' && self.peek_byte(0) == Some(b'"') {
                    out.push(b'"');
                    self.byte();
                }
                continue;
            }
            if first == b'{' {
                match c {
                    b'{' => depth += 1,
                    b'}' if depth == 0 => return Ok(out),
                    b'}' => depth -= 1,
                    _ => (),
                }
            } else if c == first {
                return Ok(out);
            }
            quoted = c == b'"';
            out.push(c);
        }
        Err(format!(
            "missing '{}' at the end of a body",
            if first == b'{' { '}' } else { first as char }
        )
        .into())
    }

    /// Whether this word comes next in the line; it is read if so.
    pub fn accept(&mut self, word: &[u8]) -> bool {
        let mut blanks = 0;
        while matches!(self.peek_byte(blanks), Some(b' ' | b'\t')) {
            blanks += 1;
        }
        let fits = word
            .iter()
            .enumerate()
            .all(|(i, c)| self.peek_byte(blanks + i) == Some(*c));
        if !fits || self.peek_byte(blanks + word.len()).is_some_and(word_byte) {
            return false;
        }
        for _ in 0..blanks + word.len() {
            self.byte();
        }
        true
    }

    /// The macro and its body after `define`.
    pub fn definition(&mut self) -> Result<(String, Vec<u8>), Failure> {
        let name = self.bare_name()?;
        Ok((name, self.body()?))
    }

    /// A name that is not looked up as a macro.
    pub fn bare_name(&mut self) -> Result<String, Failure> {
        self.skip_blanks();
        let mut name = String::new();
        while let Some(c) = self.peek_byte(0).filter(|c| word_byte(*c)) {
            name.push(c as char);
            self.byte();
        }
        match name.is_empty() {
            true => Err("a name is missing".into()),
            false => Ok(name),
        }
    }

    /// What `copy thru` calls for every line: a macro, or a body of its own.
    pub fn through(&mut self, macros: &Macros) -> Result<Rc<[u8]>, Failure> {
        self.skip_blanks();
        let mut length = 0;
        let mut name = String::new();
        while let Some(c) = self.peek_byte(length).filter(|c| word_byte(*c)) {
            name.push(c as char);
            length += 1;
        }
        if let Some(body) = macros.get(&name) {
            for _ in 0..length {
                self.byte();
            }
            return Ok(body.clone());
        }
        Ok(self.body()?.into())
    }

    /// The rest of the lines, up to one that begins with this word.
    pub fn lines_until(&mut self, end: Option<&[u8]>) -> Vec<Vec<u8>> {
        while !matches!(self.byte(), None | Some(b'\n')) {}
        let mut lines = Vec::new();
        while self.peek_byte(0).is_some() {
            let mut line = Vec::new();
            while let Some(c) = self.byte().filter(|c| *c != b'\n') {
                line.push(c);
            }
            if end.is_some() && line.split(u8::is_ascii_whitespace).find(|w| !w.is_empty()) == end {
                break;
            }
            lines.push(line);
        }
        lines
    }

    fn arguments(&mut self) -> Result<Vec<Vec<u8>>, Failure> {
        self.byte();
        let mut all = vec![Vec::new()];
        let (mut depth, mut quoted) = (0, false);
        while let Some(c) = self.byte() {
            match c {
                b'"' => quoted = !quoted,
                b'\\' if quoted && self.peek_byte(0) == Some(b'"') => {
                    self.byte();
                    all.last_mut().into_iter().for_each(|last| last.push(b'\\'));
                }
                _ if quoted => (),
                b'(' => depth += 1,
                b')' if depth == 0 => {
                    if all.len() == 1 && all[0].is_empty() {
                        all.clear();
                    }
                    return Ok(all);
                }
                b')' => depth -= 1,
                b',' if depth == 0 => {
                    all.push(Vec::new());
                    continue;
                }
                _ => (),
            }
            let c = if quoted && c == b'\\' { b'"' } else { c };
            all.last_mut().into_iter().for_each(|last| last.push(c));
        }
        Err("missing ')' after the arguments of a macro".into())
    }

    pub fn token(&mut self, macros: &Macros) -> Result<Token, Failure> {
        loop {
            let first = self.line_start;
            if first
                && self.peek_byte(0) == Some(if self.tex { b'\\' } else { b'.' })
                && !self.peek_byte(1).is_some_and(|c| c.is_ascii_digit())
            {
                let mut line = Vec::new();
                while let Some(c) = self.byte().filter(|c| *c != b'\n') {
                    line.push(c);
                }
                return Ok(Token::Line(line));
            }
            self.skip_blanks();
            let Some(c) = self.peek_byte(0) else {
                return Ok(Token::End);
            };
            if c == b'\n' {
                if self.byte().is_none() {
                    return Ok(Token::End);
                }
                return Ok(Token::Newline);
            }
            if c.is_ascii_digit()
                || (c == b'.' && self.peek_byte(1).is_some_and(|c| c.is_ascii_digit()))
            {
                return Ok(self.number());
            }
            if c.is_ascii_alphabetic() {
                let name = self.bare_name()?;
                let Some(body) = macros.get(&name).cloned() else {
                    return Ok(match c.is_ascii_uppercase() {
                        true => Token::Label(name),
                        false => Token::Name(name),
                    });
                };
                let text = match self.peek_byte(0) {
                    Some(b'(') => fill_in(&body, &self.arguments()?).into(),
                    _ => body,
                };
                self.push(text, None)?;
                continue;
            }
            if c == b'"' {
                self.byte();
                let mut text = Vec::new();
                loop {
                    match self.byte() {
                        Some(b'"') => return Ok(Token::Text(text)),
                        Some(b'\\') if self.peek_byte(0) == Some(b'"') => {
                            self.byte();
                            text.push(b'"');
                        }
                        end @ (None | Some(b'\n')) => {
                            self.faults.push("newline in string");
                            if end.is_some() {
                                let newline = Rc::from(&b"\n"[..]);
                                self.push(newline, None)?;
                            }
                            return Ok(Token::Text(text));
                        }
                        Some(c) => text.push(c),
                    }
                }
            }
            if c == b'.' && self.peek_byte(1).is_some_and(|c| c.is_ascii_alphabetic()) {
                self.byte();
                return Ok(Token::Dot(self.bare_name()?));
            }
            if c == b'\''
                && self.peek_byte(1) == Some(b't')
                && self.peek_byte(2) == Some(b'h')
                && !self.peek_byte(3).is_some_and(word_byte)
            {
                (0..3).for_each(|_| _ = self.byte());
                return Ok(Token::Th);
            }
            let fits = |op: &&&str| {
                op.bytes()
                    .enumerate()
                    .all(|(i, c)| self.peek_byte(i) == Some(c))
            };
            if let Some(op) = OPERATORS.iter().find(fits) {
                (0..op.len()).for_each(|_| _ = self.byte());
                return Ok(Token::Op(op));
            }
            self.byte();
            return Ok(Token::Other(c as char));
        }
    }

    fn number(&mut self) -> Token {
        let mut text = String::new();
        let take = |input: &mut Input, text: &mut String| {
            while let Some(c) = input.peek_byte(0).filter(u8::is_ascii_digit) {
                text.push(c as char);
                input.byte();
            }
        };
        take(self, &mut text);
        if let Ok(ordinal) = text.parse() {
            let next = [self.peek_byte(0), self.peek_byte(1)];
            let known = [b"st", b"nd", b"rd", b"th"]
                .iter()
                .any(|w| next == [Some(w[0]), Some(w[1])]);
            if known && !self.peek_byte(2).is_some_and(word_byte) {
                self.byte();
                self.byte();
                return Token::Ordinal(ordinal);
            }
        }
        if self.peek_byte(0) == Some(b'.') {
            self.byte();
            text.push('.');
            take(self, &mut text);
        }
        if let Some(b'e' | b'E') = self.peek_byte(0) {
            let sign = usize::from(matches!(self.peek_byte(1), Some(b'+' | b'-')));
            if self.peek_byte(1 + sign).is_some_and(|c| c.is_ascii_digit()) {
                for _ in 0..=sign {
                    text.extend(self.byte().map(char::from));
                }
                take(self, &mut text);
            }
        }
        if let Some(b'i' | b'I') = self.peek_byte(0) {
            if !self.peek_byte(1).is_some_and(word_byte) {
                self.byte();
            }
        }
        Token::Number(text.parse().unwrap_or(0.0))
    }
}
