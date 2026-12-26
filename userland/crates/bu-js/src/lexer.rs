//! Source text to tokens (section 12).
use crate::{
    bigint::BigInt,
    heap::Heap,
    number,
    string::{Builder, JsStr},
    unicode,
    value::StrId,
};

#[derive(Clone, Debug)]
pub struct SyntaxError {
    pub message: String,
    pub pos: u32,
}
pub type Parsed<T> = Result<T, SyntaxError>;
pub fn fail<T>(message: impl Into<String>, pos: u32) -> Parsed<T> {
    Err(SyntaxError {
        message: message.into(),
        pos,
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tok {
    End,
    /// A name or a keyword.
    Name(StrId),
    Private(StrId),
    Num(f64),
    /// Its digits, in decimal.
    Big(StrId),
    Str(StrId),
    /// A part of a template: the text, unless an escape is wrong, the source, and whether
    /// it is the last part.
    Template(Option<StrId>, StrId, bool),
    P(P),
}

macro_rules! puncts {
    ($($name:ident $text:literal),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum P { $($name),* }
        impl P {
            pub fn text(self) -> &'static str {
                match self { $(P::$name => $text),* }
            }
        }
        /// From the longest to the shortest.
        const PUNCTS: &[(&str, P)] = &[$(($text, P::$name)),*];
    };
}
puncts! {
    UShrAssign ">>>=",
    Ellipsis "...", StrictEq "===", StrictNe "!==", ExpAssign "**=", ShlAssign "<<=",
    ShrAssign ">>=", UShr ">>>", AndAndAssign "&&=", OrOrAssign "||=", CoalesceAssign "??=",
    Arrow "=>", Eq "==", Ne "!=", Le "<=", Ge ">=", AndAnd "&&", OrOr "||", Coalesce "??",
    OptionalDot "?.", Inc "++", Dec "--", AddAssign "+=", SubAssign "-=", MulAssign "*=",
    DivAssign "/=", ModAssign "%=", AndAssign "&=", OrAssign "|=", XorAssign "^=",
    Shl "<<", Shr ">>", Exp "**",
    LBrace "{", RBrace "}", LParen "(", RParen ")", LBracket "[", RBracket "]", Dot ".",
    Semi ";", Comma ",", Lt "<", Gt ">", Add "+", Sub "-", Mul "*", Div "/", Mod "%",
    And "&", Or "|", Xor "^", Not "!", Tilde "~", Question "?", Colon ":", Assign "=",
}

#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub tok: Tok,
    pub start: u32,
    pub end: u32,
    /// A line end comes before it.
    pub newline: bool,
    /// A name that is spelled with an escape is no keyword.
    pub escaped: bool,
    /// Where it has an octal escape or number, which strict code may not have.
    pub octal: Option<u32>,
}

#[derive(Clone)]
pub struct Lexer {
    pub src: JsStr,
    pub pos: usize,
    /// Modules have no comments like those of HTML.
    pub module: bool,
}

const LS: u16 = 0x2028;
const PS: u16 = 0x2029;
pub fn is_line_end(u: u16) -> bool {
    matches!(u, 10 | 13 | LS | PS)
}
pub fn is_name_start(c: u32) -> bool {
    match u8::try_from(c) {
        Ok(b) if b < 128 => b.is_ascii_alphabetic() || b == b'$' || b == b'_',
        _ => unicode::is_id_start(c),
    }
}
pub fn is_name_part(c: u32) -> bool {
    match u8::try_from(c) {
        Ok(b) if b < 128 => b.is_ascii_alphanumeric() || b == b'$' || b == b'_',
        _ => unicode::is_id_continue(c) || c == 0x200C || c == 0x200D,
    }
}
fn is_digit(u: Option<u16>) -> bool {
    u.is_some_and(|u| (48..58).contains(&u))
}
fn hex(u: Option<u16>) -> Option<u32> {
    char::from_u32(u?.into())?.to_digit(16)
}
/// What an escape stands for.
enum Escape {
    Point(u32),
    Nothing,
    /// An octal one.
    Old(u32),
    Bad(&'static str),
}

impl Lexer {
    pub fn new(src: JsStr, module: bool) -> Self {
        let mut lexer = Self {
            src,
            pos: 0,
            module,
        };
        if lexer.looking_at("#!") {
            lexer.skip_line();
        }
        lexer
    }
    fn peek(&self) -> Option<u16> {
        self.src.get(self.pos)
    }
    fn ahead(&self, n: usize) -> Option<u16> {
        self.src.get(self.pos + n)
    }
    fn is(&self, c: char) -> bool {
        self.peek() == Some(c as u16)
    }
    fn looking_at(&self, text: &str) -> bool {
        (0..)
            .zip(text.bytes())
            .all(|(i, b)| self.ahead(i) == Some(b.into()))
    }
    fn skip_line(&mut self) {
        while self.peek().is_some_and(|u| !is_line_end(u)) {
            self.pos += 1;
        }
    }
    /// Skip space and comments, and say whether a line ended.
    fn skip_space(&mut self) -> Parsed<bool> {
        let mut newline = self.pos == 0;
        let mut crossed = false;
        while let Some(u) = self.peek() {
            if is_line_end(u) {
                newline = true;
                crossed = true;
                self.pos += 1;
            } else if crate::string::is_space(u) {
                self.pos += 1;
            } else if u == b'/'.into() && self.ahead(1) == Some(b'/'.into()) {
                self.skip_line();
            } else if u == b'/'.into() && self.ahead(1) == Some(b'*'.into()) {
                let start = self.pos;
                self.pos += 2;
                while !self.looking_at("*/") {
                    match self.peek() {
                        None => return fail("a comment has no end", start as u32),
                        Some(u) if is_line_end(u) => {
                            newline = true;
                            crossed = true;
                        }
                        _ => {}
                    }
                    self.pos += 1;
                }
                self.pos += 2;
            } else if !self.module && (self.looking_at("<!--") || newline && self.looking_at("-->"))
            {
                // Section B.1.1.
                self.skip_line();
            } else {
                break;
            }
        }
        Ok(crossed)
    }
    pub fn next(&mut self, heap: &mut Heap) -> Parsed<Token> {
        let newline = self.skip_space()?;
        let start = self.pos;
        let mut token = Token {
            tok: Tok::End,
            start: start as u32,
            end: 0,
            newline,
            escaped: false,
            octal: None,
        };
        let Some(u) = self.peek() else {
            token.end = start as u32;
            return Ok(token);
        };
        token.tok = match u8::try_from(u).unwrap_or(b'a') {
            b'"' | b'\'' => self.string(heap, u, &mut token)?,
            b'`' => {
                self.pos += 1;
                self.template(heap)?
            }
            b'0'..=b'9' => self.number(heap, &mut token)?,
            b'.' if is_digit(self.ahead(1)) => self.number(heap, &mut token)?,
            b'#' => {
                self.pos += 1;
                let (name, _) = self.name(heap)?;
                Tok::Private(name)
            }
            b if b.is_ascii_punctuation() && !matches!(b, b'$' | b'_' | b'\\' | b'@') => {
                let found = PUNCTS.iter().find(|(text, p)| {
                    self.looking_at(text)
                        // `a?.1:b` is a condition.
                        && !(*p == P::OptionalDot && is_digit(self.ahead(2)))
                });
                let Some((text, p)) = found else {
                    return fail("unexpected character", start as u32);
                };
                self.pos += text.len();
                Tok::P(*p)
            }
            _ => {
                let (name, escaped) = self.name(heap)?;
                token.escaped = escaped;
                Tok::Name(name)
            }
        };
        token.end = self.pos as u32;
        Ok(token)
    }
    fn name(&mut self, heap: &mut Heap) -> Parsed<(StrId, bool)> {
        let start = self.pos;
        while self
            .peek()
            .is_some_and(|u| u < 128 && is_name_part(u.into()))
        {
            self.pos += 1;
        }
        if self.pos > start
            && !is_digit(self.src.get(start))
            && self.peek().is_none_or(|u| u < 128 && u != b'\\'.into())
        {
            return Ok((heap.intern(self.src.slice(start..self.pos)), false));
        }
        self.pos = start;
        let mut out = Builder::new();
        let mut escaped = false;
        while let Some(u) = self.peek() {
            let at = self.pos as u32;
            let (c, n) = if u == b'\\'.into() {
                escaped = true;
                self.pos += 1;
                if !self.is('u') {
                    return fail("an escape in a name begins with \\u", at);
                }
                self.pos += 1;
                match self.unicode_escape() {
                    Some(c) if is_name_part(c) => (c, 0),
                    _ => return fail("this escape cannot be in a name", at),
                }
            } else {
                self.src.code_point(self.pos)
            };
            if !is_name_part(c) {
                break;
            }
            if out.len() == 0 && !is_name_start(c) {
                return fail("a name cannot begin like this", at);
            }
            self.pos += n;
            out.point(c);
        }
        if out.len() == 0 {
            return fail("unexpected character", start as u32);
        }
        Ok((heap.intern(out.finish()), escaped))
    }
    /// What follows `\u`.
    fn unicode_escape(&mut self) -> Option<u32> {
        if self.is('{') {
            self.pos += 1;
            let mut c = 0;
            let start = self.pos;
            while let Some(d) = hex(self.peek()) {
                c = c * 16 + d;
                if c > 0x10FFFF {
                    return None;
                }
                self.pos += 1;
            }
            if !self.is('}') || self.pos == start {
                return None;
            }
            self.pos += 1;
            return Some(c);
        }
        self.hex_digits(4)
    }
    fn hex_digits(&mut self, count: usize) -> Option<u32> {
        let mut c = 0;
        for _ in 0..count {
            c = c * 16 + hex(self.peek())?;
            self.pos += 1;
        }
        Some(c)
    }
    /// What follows a backslash.
    fn escape(&mut self) -> Escape {
        let Some(u) = self.peek() else {
            return Escape::Bad("a string has no end");
        };
        self.pos += 1;
        let c = match u8::try_from(u).unwrap_or(b' ') {
            b'n' => 10,
            b't' => 9,
            b'r' => 13,
            b'b' => 8,
            b'f' => 12,
            b'v' => 11,
            13 => {
                if self.peek() == Some(10) {
                    self.pos += 1;
                }
                return Escape::Nothing;
            }
            10 => return Escape::Nothing,
            b'x' => match self.hex_digits(2) {
                Some(c) => c,
                None => return Escape::Bad("\\x needs two hexadecimal digits"),
            },
            b'u' => match self.unicode_escape() {
                Some(c) => c,
                None => return Escape::Bad("this \\u escape is not valid"),
            },
            b'0' if !is_digit(self.peek()) => 0,
            d @ b'0'..=b'7' => {
                let mut c = u32::from(d - b'0');
                let most = if d < b'4' { 2 } else { 1 };
                for _ in 0..most {
                    match self.peek() {
                        Some(u @ 48..=55) => c = c * 8 + u32::from(u) - 48,
                        _ => break,
                    }
                    self.pos += 1;
                }
                return Escape::Old(c);
            }
            b'8' | b'9' => return Escape::Old(u.into()),
            _ if u == LS || u == PS => return Escape::Nothing,
            _ => u.into(),
        };
        Escape::Point(c)
    }
    fn string(&mut self, heap: &mut Heap, quote: u16, token: &mut Token) -> Parsed<Tok> {
        let start = self.pos;
        self.pos += 1;
        let mut out = Builder::new();
        loop {
            // The longest stretch that means itself.
            let from = self.pos;
            while self
                .peek()
                .is_some_and(|u| u != quote && u != b'\\'.into() && u != 10 && u != 13)
            {
                self.pos += 1;
            }
            out.part(&self.src, from..self.pos);
            let at = self.pos as u32;
            match self.peek() {
                Some(u) if u == quote => break,
                Some(u) if u == b'\\'.into() => {
                    self.pos += 1;
                    match self.escape() {
                        Escape::Point(c) => out.point(c),
                        Escape::Nothing => {}
                        Escape::Old(c) => {
                            token.octal.get_or_insert(at);
                            out.point(c);
                        }
                        Escape::Bad(why) => return fail(why, at),
                    }
                }
                _ => return fail("a string has no end", start as u32),
            }
        }
        self.pos += 1;
        Ok(Tok::Str(heap.string(out.finish())))
    }
    /// A part of a template, up to `${` or the last quote.
    pub fn template(&mut self, heap: &mut Heap) -> Parsed<Tok> {
        let start = self.pos;
        let (mut out, mut raw) = (Builder::new(), Builder::new());
        let mut good = true;
        let last = loop {
            let from = self.pos;
            match self.peek() {
                None => return fail("a template has no end", start as u32),
                Some(96) => {
                    self.pos += 1;
                    break true;
                }
                Some(36) if self.ahead(1) == Some(b'{'.into()) => {
                    self.pos += 2;
                    break false;
                }
                Some(92) => {
                    self.pos += 1;
                    match self.escape() {
                        Escape::Point(c) => out.point(c),
                        Escape::Nothing => {}
                        _ => good = false,
                    }
                    if self.pos > self.src.len() {
                        return fail("a template has no end", start as u32);
                    }
                    for i in from..self.pos {
                        match self.src.at(i) {
                            13 if i + 1 < self.pos && self.src.at(i + 1) == 10 => {}
                            13 => raw.unit(10),
                            u => raw.unit(u),
                        }
                    }
                }
                Some(13) => {
                    self.pos += 1;
                    if self.peek() == Some(10) {
                        self.pos += 1;
                    }
                    out.unit(10);
                    raw.unit(10);
                }
                Some(u) => {
                    self.pos += 1;
                    out.unit(u);
                    raw.unit(u);
                }
            }
        };
        let cooked = good.then(|| heap.string(out.finish()));
        Ok(Tok::Template(cooked, heap.string(raw.finish()), last))
    }
    /// Digits of a base, with single underscores between them.
    fn digits(&mut self, base: u32, separators: bool) -> Parsed<String> {
        let mut out = String::new();
        while let Some(u) = self.peek() {
            let c = char::from_u32(u.into()).unwrap_or(' ');
            if c == '_' {
                let next = self.ahead(1).and_then(|u| char::from_u32(u.into()));
                if !separators || out.is_empty() || !next.is_some_and(|c| c.is_digit(base)) {
                    return fail("an underscore stands between two digits", self.pos as u32);
                }
            } else if c.is_digit(base) {
                out.push(c);
            } else {
                break;
            }
            self.pos += 1;
        }
        Ok(out)
    }
    fn number(&mut self, heap: &mut Heap, token: &mut Token) -> Parsed<Tok> {
        let start = self.pos;
        let base = match self.ahead(1).and_then(|u| u8::try_from(u).ok()) {
            _ if !self.is('0') => 10,
            Some(b'x' | b'X') => 16,
            Some(b'o' | b'O') => 8,
            Some(b'b' | b'B') => 2,
            _ => 10,
        };
        let value;
        if base != 10 {
            self.pos += 2;
            let digits = self.digits(base, true)?;
            if digits.is_empty() {
                return fail("a number has no digits", start as u32);
            }
            if self.is('n') {
                self.pos += 1;
                let big = BigInt::parse(digits.as_bytes(), base).unwrap_or_default();
                value = Tok::Big(heap.string(big.to_text(10)));
            } else {
                value = Tok::Num(number::parse_radix(digits.as_bytes(), base));
            }
        } else if self.is('0') && (is_digit(self.ahead(1)) || self.ahead(1) == Some(95)) {
            // Section 12.9.3: 017 is octal, and 019 is not.
            token.octal = Some(start as u32);
            let mut digits = self.digits(10, false)?;
            if digits.bytes().all(|b| b < b'8') {
                value = Tok::Num(number::parse_radix(digits.as_bytes(), 8));
            } else {
                self.fraction(&mut digits)?;
                value = Tok::Num(digits.parse().unwrap_or(f64::NAN));
            }
        } else {
            let mut digits = self.digits(10, true)?;
            if self.is('n') && !digits.is_empty() {
                self.pos += 1;
                value = Tok::Big(heap.string(digits));
            } else {
                self.fraction(&mut digits)?;
                value = Tok::Num(digits.parse().unwrap_or(f64::NAN));
            }
        }
        if self.pos < self.src.len() {
            let (c, _) = self.src.code_point(self.pos);
            if is_name_part(c) || c == u32::from(b'\\') {
                return fail("a name follows a number without a space", self.pos as u32);
            }
        }
        Ok(value)
    }
    fn fraction(&mut self, digits: &mut String) -> Parsed<()> {
        if self.is('.') {
            self.pos += 1;
            digits.push('.');
            digits.push_str(&self.digits(10, true)?);
        }
        if self.is('e') || self.is('E') {
            self.pos += 1;
            digits.push('e');
            if self.is('+') || self.is('-') {
                digits.push(if self.is('-') { '-' } else { '+' });
                self.pos += 1;
            }
            let power = self.digits(10, true)?;
            if power.is_empty() {
                return fail("an exponent has no digits", self.pos as u32);
            }
            digits.push_str(&power);
        }
        Ok(())
    }
    /// A regular expression that begins at a slash: its text and its flags.
    pub fn regexp(&mut self, heap: &mut Heap, start: u32) -> Parsed<(StrId, StrId)> {
        self.pos = start as usize + 1;
        let from = self.pos;
        let mut class = false;
        loop {
            match self.peek() {
                None => return fail("a regular expression has no end", start),
                Some(u) if is_line_end(u) => return fail("a regular expression has no end", start),
                Some(92) => {
                    self.pos += 1;
                    if self.peek().is_none_or(is_line_end) {
                        return fail("a regular expression has no end", start);
                    }
                }
                Some(91) => class = true,
                Some(93) => class = false,
                Some(47) if !class => break,
                _ => {}
            }
            self.pos += 1;
        }
        let body = heap.string(self.src.slice(from..self.pos));
        self.pos += 1;
        let from = self.pos;
        while self.pos < self.src.len() {
            let (c, n) = self.src.code_point(self.pos);
            if c == u32::from(b'\\') {
                return fail("flags cannot have an escape", self.pos as u32);
            }
            if !is_name_part(c) {
                break;
            }
            self.pos += n;
        }
        Ok((body, heap.string(self.src.slice(from..self.pos))))
    }
}
