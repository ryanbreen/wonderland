//! Arithmetic of dash: the operators of C on signed 64-bit numbers, without
//! `++`, `--`, and the comma. The names are those of variables.
use crate::shell::{Flow, Shell, Unwind};

#[derive(Clone, Copy, PartialEq)]
enum Token {
    End,
    Number(i64),
    /// A name, by its place in the text.
    Name(usize, usize),
    Operator(&'static str),
    /// A byte that no expression has.
    Other,
}

/// The longer ones first, where one is the start of another.
const OPERATORS: [&str; 34] = [
    "<<=", ">>=", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+=", "-=", "*=", "/=", "%=",
    "&=", "|=", "^=", "+", "-", "*", "/", "%", "&", "|", "^", "<", ">", "=", "!", "~", "?", "(",
    ")",
];

/// How tight the binary operators bind, from the loosest.
fn strength(operator: &str) -> u8 {
    match operator {
        "||" => 1,
        "&&" => 2,
        "|" => 3,
        "^" => 4,
        "&" => 5,
        "==" | "!=" => 6,
        "<" | "<=" | ">" | ">=" => 7,
        "<<" | ">>" => 8,
        "+" | "-" => 9,
        "*" | "/" | "%" => 10,
        _ => 0,
    }
}

struct Expression<'a> {
    text: &'a [u8],
    next: usize,
    token: Token,
    shell: &'a mut Shell,
    /// Whether this part has no effect, as after `0 &&`.
    skipped: bool,
}

/// The value of an expression after its expansions.
pub fn evaluate(shell: &mut Shell, text: &[u8]) -> Flow<i64> {
    let mut all = Expression {
        text,
        next: 0,
        token: Token::End,
        shell,
        skipped: false,
    };
    all.advance();
    let value = all.assignment()?;
    if all.token != Token::End {
        return Err(all.wrong("expecting EOF"));
    }
    Ok(value)
}

/// The digits at the start of a text in base 8, 10, or 16, and their length.
/// One that is too large is the largest.
fn digits(text: &[u8]) -> (i64, usize) {
    let (base, start) = match text {
        [b'0', b'x' | b'X', digit, ..] if digit.is_ascii_hexdigit() => (16, 2),
        [b'0', ..] => (8, 0),
        _ => (10, 0),
    };
    let mut value = Some(0_i64);
    let mut end = start;
    while let Some(digit) = text.get(end).and_then(|&b| char::from(b).to_digit(base)) {
        value = value
            .and_then(|value| value.checked_mul(base.into()))
            .and_then(|value| value.checked_add(digit.into()));
        end += 1;
    }
    (value.unwrap_or(i64::MAX), end)
}

/// The number that the value of a variable is.
fn number(text: &[u8]) -> Option<i64> {
    let blank = |b: &u8| b.is_ascii_whitespace() || *b == b'\x0b';
    let start = text.iter().position(|b| !blank(b)).unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|b| !blank(b))
        .map_or(start, |i| i + 1);
    let text = &text[start..end];
    if text.is_empty() {
        return Some(0);
    }
    let (negative, rest) = match text {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, text),
    };
    let (value, length) = digits(rest);
    let fits = value != i64::MAX || {
        // The largest number itself is fine.
        let shown = rest.iter().position(|&b| b != b'0').unwrap_or(0);
        [&b"9223372036854775807"[..], b"777777777777777777777"].contains(&&rest[shown..])
            || rest[shown..].eq_ignore_ascii_case(b"x7fffffffffffffff")
    };
    let most = negative && rest == b"9223372036854775808";
    if length == 0 || length < rest.len() || !fits && !most {
        return None;
    }
    Some(match (negative, most) {
        (true, true) => i64::MIN,
        (true, false) => -value,
        _ => value,
    })
}

impl Expression<'_> {
    fn wrong(&mut self, what: &str) -> Unwind {
        let start = format!("arithmetic expression: {what}: \"").into_bytes();
        self.shell.error(&[&start[..], self.text, b"\""].concat());
        self.shell.abort()
    }

    fn advance(&mut self) {
        let blank = |b: &u8| matches!(b, b' ' | b'\t' | b'\n');
        while self.text.get(self.next).is_some_and(blank) {
            self.next += 1;
        }
        let rest = &self.text[self.next..];
        let Some(&first) = rest.first() else {
            self.token = Token::End;
            return;
        };
        let length;
        (self.token, length) = if first.is_ascii_digit() {
            let (value, length) = digits(rest);
            (Token::Number(value), length)
        } else if crate::parser::name_byte(first) {
            let other = |&b: &u8| !crate::parser::name_byte(b);
            let length = rest.iter().position(other).unwrap_or(rest.len());
            (Token::Name(self.next, self.next + length), length)
        } else {
            let starts = |operator: &&&str| rest.starts_with(operator.as_bytes());
            match OPERATORS.iter().find(starts) {
                Some(operator) => (Token::Operator(operator), operator.len()),
                None if first == b':' => (Token::Operator(":"), 1),
                None => (Token::Other, 1),
            }
        };
        self.next += length;
    }

    fn is(&self, operator: &str) -> bool {
        matches!(self.token, Token::Operator(own) if own == operator)
    }

    /// Evaluate a part, without its effects if `skipped` says so.
    fn part(&mut self, skipped: bool, run: impl FnOnce(&mut Self) -> Flow<i64>) -> Flow<i64> {
        let outer = self.skipped;
        self.skipped |= skipped;
        let value = run(self);
        self.skipped = outer;
        value
    }

    fn assignment(&mut self) -> Flow<i64> {
        if crate::input::Host::deep(self.shell) {
            return Err(self.wrong("too many levels"));
        }
        let (token, next) = (self.token, self.next);
        if let Token::Name(start, end) = token {
            self.advance();
            let operator = match self.token {
                Token::Operator("=") => Some(""),
                Token::Operator(operator) if operator.len() > 1 => operator
                    .strip_suffix('=')
                    .filter(|o| strength(o) > 7 || ["&", "|", "^"].contains(o)),
                _ => None,
            };
            if let Some(operator) = operator {
                self.advance();
                let mut value = self.assignment()?;
                let name = self.text[start..end].to_vec();
                if !operator.is_empty() {
                    let own = self.value(&name)?;
                    value = self.apply(operator, own, value)?;
                }
                if !self.skipped {
                    self.shell.assign(&name, value.to_string().into())?;
                }
                return Ok(value);
            }
            (self.token, self.next) = (token, next);
        }
        self.choice()
    }

    fn choice(&mut self) -> Flow<i64> {
        let condition = self.binary(1)?;
        if !self.is("?") {
            return Ok(condition);
        }
        self.advance();
        let first = self.part(condition == 0, Self::assignment)?;
        if !self.is(":") {
            return Err(self.wrong("expecting ':'"));
        }
        self.advance();
        let second = self.part(condition != 0, Self::choice)?;
        Ok(if condition != 0 { first } else { second })
    }

    fn binary(&mut self, least: u8) -> Flow<i64> {
        let mut left = self.unary()?;
        loop {
            let Token::Operator(operator) = self.token else {
                return Ok(left);
            };
            let strength = strength(operator);
            if strength < least || strength == 0 {
                return Ok(left);
            }
            self.advance();
            let decided = match operator {
                "&&" => left == 0,
                "||" => left != 0,
                _ => false,
            };
            let right = self.part(decided, |own| own.binary(strength + 1))?;
            left = self.apply(operator, left, right)?;
        }
    }

    fn unary(&mut self) -> Flow<i64> {
        let mut signs = Vec::new();
        while let Token::Operator(sign @ ("+" | "-" | "!" | "~")) = self.token {
            signs.push(sign);
            self.advance();
        }
        let value = self.primary()?;
        Ok(signs.iter().rev().fold(value, |value, sign| match *sign {
            "-" => value.wrapping_neg(),
            "!" => (value == 0).into(),
            "~" => !value,
            _ => value,
        }))
    }

    fn primary(&mut self) -> Flow<i64> {
        match self.token {
            Token::Number(value) => {
                self.advance();
                Ok(value)
            }
            Token::Name(start, end) => {
                self.advance();
                let name = self.text[start..end].to_vec();
                self.value(&name)
            }
            Token::Operator("(") => {
                self.advance();
                let value = self.assignment()?;
                if !self.is(")") {
                    return Err(self.wrong("expecting ')'"));
                }
                self.advance();
                Ok(value)
            }
            _ => Err(self.wrong("expecting primary")),
        }
    }

    fn value(&mut self, name: &[u8]) -> Flow<i64> {
        if self.skipped {
            return Ok(0);
        }
        let text = self.shell.value(name).unwrap_or_default();
        number(&text).ok_or_else(|| {
            self.shell.error(&[b"Illegal number: ", &text[..]].concat());
            self.shell.abort()
        })
    }

    fn apply(&mut self, operator: &str, a: i64, b: i64) -> Flow<i64> {
        if self.skipped {
            return Ok(0);
        }
        Ok(match operator {
            "||" => (a != 0 || b != 0).into(),
            "&&" => (a != 0 && b != 0).into(),
            "|" => a | b,
            "^" => a ^ b,
            "&" => a & b,
            "==" => (a == b).into(),
            "!=" => (a != b).into(),
            "<" => (a < b).into(),
            "<=" => (a <= b).into(),
            ">" => (a > b).into(),
            ">=" => (a >= b).into(),
            "<<" => a.wrapping_shl(b as u32),
            ">>" => a.wrapping_shr(b as u32),
            "+" => a.wrapping_add(b),
            "-" => a.wrapping_sub(b),
            "*" => a.wrapping_mul(b),
            _ if b == 0 => return Err(self.wrong("division by zero")),
            "/" => a.wrapping_div(b),
            _ => a.wrapping_rem(b),
        })
    }
}
