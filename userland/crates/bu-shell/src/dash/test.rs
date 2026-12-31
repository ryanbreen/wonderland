//! `test` and `[` of dash.
use crate::{
    ast::Bytes,
    shell::{Flow, Shell},
};
use bu_jobs::input;

/// The operators between two operands.
const BINARY: [&str; 13] = [
    "=", "!=", "<", ">", "-eq", "-ne", "-lt", "-le", "-gt", "-ge", "-nt", "-ot", "-ef",
];

fn is_binary(word: &[u8]) -> bool {
    BINARY.iter().any(|own| own.as_bytes() == word)
}

/// Whether a word is an operator before an operand.
fn is_unary(word: &[u8]) -> bool {
    matches!(word, [b'-', letter] if b"rwxefdcbpugksLhSOGnzt".contains(letter))
}

struct Reader<'a> {
    words: &'a [Bytes],
    at: usize,
}

/// A message about the expression.
type Known = Result<bool, Bytes>;

fn about(word: &[u8], reason: &str) -> Bytes {
    if word.is_empty() {
        return reason.into();
    }
    [word, b": ", reason.as_bytes()].concat()
}

fn number(word: &[u8]) -> Result<i64, Bytes> {
    input::number(word).ok_or_else(|| [b"Illegal number: ", word].concat())
}

impl<'a> Reader<'a> {
    fn word(&self, ahead: usize) -> Option<&'a [u8]> {
        self.words.get(self.at + ahead).map(Vec::as_slice)
    }

    fn any(&mut self) -> Known {
        let mut result = self.all()?;
        while self.word(0) == Some(b"-o") {
            self.at += 1;
            result |= self.all()?;
        }
        Ok(result)
    }

    fn all(&mut self) -> Known {
        let mut result = self.not()?;
        while self.word(0) == Some(b"-a") {
            self.at += 1;
            result &= self.not()?;
        }
        Ok(result)
    }

    fn not(&mut self) -> Known {
        if self.word(0) == Some(b"!") && self.word(1).is_some() {
            self.at += 1;
            return Ok(!self.not()?);
        }
        self.primary()
    }

    fn primary(&mut self) -> Known {
        let Some(first) = self.word(0) else {
            return Ok(false);
        };
        if first == b"(" && self.word(1).is_some() {
            self.at += 1;
            if self.word(0) == Some(b")") {
                self.at += 1;
                return Ok(false);
            }
            let result = self.any()?;
            if self.word(0) != Some(b")") {
                return Err(b"closing paren expected".to_vec());
            }
            self.at += 1;
            return Ok(result);
        }
        if let Some(operator) = self.word(1).filter(|word| is_binary(word)) {
            if let Some(second) = self.word(2) {
                self.at += 3;
                return binary(first, operator, second);
            }
        }
        if is_unary(first) {
            if let Some(operand) = self.word(1) {
                self.at += 2;
                return unary(first, operand);
            }
        }
        if let Some(operator) = self.word(1).filter(|word| is_binary(word)) {
            return Err(about(operator, "argument expected"));
        }
        self.at += 1;
        Ok(!first.is_empty())
    }
}

fn binary(first: &[u8], operator: &[u8], second: &[u8]) -> Known {
    Ok(match operator {
        b"=" => first == second,
        b"!=" => first != second,
        b"<" => first < second,
        b">" => first > second,
        b"-nt" | b"-ot" | b"-ef" => {
            let words = [first, operator, second];
            return test_expr::decide(&words, &mut |_, _| None).or(Ok(false));
        }
        _ => {
            let (first, second) = (number(first)?, number(second)?);
            match operator {
                b"-eq" => first == second,
                b"-ne" => first != second,
                b"-lt" => first < second,
                b"-le" => first <= second,
                b"-gt" => first > second,
                _ => first >= second,
            }
        }
    })
}

fn unary(operator: &[u8], operand: &[u8]) -> Known {
    match operator {
        b"-n" => Ok(!operand.is_empty()),
        b"-z" => Ok(operand.is_empty()),
        b"-t" => {
            let number = number(operand)?;
            Ok(u32::try_from(number).is_ok_and(bu_sys::isatty_fd))
        }
        _ => test_expr::decide(&[operator, operand], &mut |_, _| None).or(Ok(false)),
    }
}

/// The value of a whole expression. Of three and of four words, the count says
/// what they are, as in POSIX; then `!` negates all that follows, however many
/// of them there are.
fn decide(mut words: &[Bytes]) -> Known {
    let mut negate = false;
    while let 3 | 4 = words.len() {
        match words {
            [first, operator, second] if is_binary(operator) => {
                return Ok(binary(first, operator, second)? != negate);
            }
            [first, rest @ ..] if first == b"!" => {
                negate = true;
                words = rest;
            }
            [first, inner @ .., last] if first == b"(" && last == b")" => {
                words = inner;
                break;
            }
            _ => break,
        }
    }
    let mut reader = Reader { words, at: 0 };
    let result = reader.any()?;
    match reader.word(0) {
        None => Ok(result != negate),
        Some(_) => Err(about(&words[reader.at - 1], "unexpected operator")),
    }
}

pub fn test(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let mut words = &args[1..];
    if args[0] == b"[" {
        match words.split_last() {
            Some((last, rest)) if last == b"]" => words = rest,
            _ => {
                shell.error(b"missing ]");
                return Ok(super::ERROR);
            }
        }
    }
    Ok(match decide(words) {
        Ok(result) => (!result).into(),
        Err(message) => {
            shell.error(&message);
            super::ERROR
        }
    })
}
