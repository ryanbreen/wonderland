//! Integer expressions from the GNU M4 manual, chapter 12.
type Result<T> = std::result::Result<T, &'static str>;
struct Parser<'a> {
    rest: &'a [u8],
    whole: usize,
    /// How many times a single equal sign compared two values.
    loose: usize,
}

/// The one mistake that also changes the exit status.
pub const INVALID: &str = "invalid operator in eval";
const BAD: &str = "bad expression in eval";
const BAD_INPUT: &str = "bad expression in eval (bad input)";
const EXCESS: &str = "bad expression in eval (excess input)";

/// The value, and the number of comparisons spelled with one equal sign.
pub fn evaluate(input: &[u8]) -> (Result<i32>, usize) {
    let mut p = Parser {
        rest: input,
        whole: input.len(),
        loose: 0,
    };
    let value = p.expr(0, true, 0).and_then(|value| {
        p.valid()?;
        match p.rest.first() {
            None => Ok(value),
            Some(c) if c.is_ascii_digit() || b"!~()".contains(c) => Err(EXCESS),
            Some(_) => Err(BAD_INPUT),
        }
    });
    (value, p.loose)
}

impl Parser<'_> {
    /// Refuse the assignment operators of C, wherever they stand.
    fn valid(&mut self) -> Result<()> {
        self.rest = self.rest.trim_ascii_start();
        let two = self.rest.get(..2).unwrap_or_default();
        let assigns = matches!(self.rest.get(..3), Some(b"<<=" | b">>="))
            || two == b"++"
            || two == b"--"
            || matches!(
                two,
                [b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^', b'=']
            );
        if assigns {
            Err(INVALID)
        } else {
            Ok(())
        }
    }
    fn expr(&mut self, min: u8, run: bool, depth: u8) -> Result<i32> {
        if depth > 96 {
            return Err("expression too deeply nested");
        }
        self.valid()?;
        let bad = if self.rest.len() == self.whole {
            BAD
        } else {
            BAD_INPUT
        };
        let Some((&first, rest)) = self.rest.split_first() else {
            return Err(BAD);
        };
        self.rest = rest;
        let mut n = match first {
            b'(' => {
                let v = self.expr(0, run, depth + 1)?;
                self.rest = match self.rest {
                    [b')', rest @ ..] => rest,
                    // What can be no part of any expression.
                    [c, ..] if !c.is_ascii_digit() && !b"(~!+-*/%<>=&|^?:".contains(c) => {
                        return Err(BAD_INPUT)
                    }
                    _ => return Err("bad expression in eval (missing right parenthesis)"),
                };
                v
            }
            b'-' => self.expr(12, run, depth + 1)?.wrapping_neg(),
            b'+' => self.expr(12, run, depth + 1)?,
            b'~' => !self.expr(12, run, depth + 1)?,
            b'!' => i32::from(self.expr(12, run, depth + 1)? == 0),
            b'0'..=b'9' => {
                let mut v = i32::from(first - b'0');
                let mut base = 10;
                if first == b'0' {
                    base = 8;
                    match rest.first() {
                        Some(b'x' | b'X') => (base, self.rest) = (16, &rest[1..]),
                        Some(b'b' | b'B') => (base, self.rest) = (2, &rest[1..]),
                        Some(b'r' | b'R') => {
                            let pos = rest.iter().position(|&c| c == b':').ok_or(bad)?;
                            base = std::str::from_utf8(&rest[1..pos])
                                .ok()
                                .and_then(|s| s.parse().ok())
                                .filter(|n| (1..=36).contains(n))
                                .ok_or(bad)?;
                            self.rest = &rest[pos + 1..];
                        }
                        _ => (),
                    }
                }
                if base == 1 {
                    // Each 1 counts, after any zeros.
                    let zeros = self.rest.iter().take_while(|&&c| c == b'0').count();
                    let ones = self.rest[zeros..].iter().take_while(|&&c| c == b'1');
                    let ones = ones.count();
                    v = ones as i32;
                    self.rest = &self.rest[zeros + ones..];
                }
                while let Some(c) = self
                    .rest
                    .first()
                    .filter(|_| base > 1)
                    .and_then(|&b| char::from(b).to_digit(base))
                {
                    v = v.wrapping_mul(base as i32).wrapping_add(c as i32);
                    self.rest = &self.rest[1..];
                }
                v
            }
            b')' | b'*' | b'/' | b'%' | b'<' | b'>' | b'=' | b'&' | b'|' | b'^' => return Err(BAD),
            _ => return Err(bad),
        };
        loop {
            self.valid()?;
            let Some(&(op, prec)) = [
                ("||", 1),
                ("&&", 2),
                ("==", 6),
                ("!=", 6),
                ("<<", 8),
                (">>", 8),
                ("<=", 7),
                (">=", 7),
                ("**", 11),
                ("|", 3),
                ("^", 4),
                ("&", 5),
                ("=", 6),
                ("<", 7),
                (">", 7),
                ("+", 9),
                ("-", 9),
                ("*", 10),
                ("/", 10),
                ("%", 10),
            ]
            .iter()
            .find(|(op, _)| self.rest.starts_with(op.as_bytes())) else {
                break;
            };
            if prec < min {
                break;
            }
            self.rest = &self.rest[op.len()..];
            self.loose += usize::from(op == "=");
            let active = run && !(op == "&&" && n == 0 || op == "||" && n != 0);
            let r = self.expr(prec + u8::from(op != "**"), active, depth + 1)?;
            if !run {
                continue;
            }
            n = match op {
                "||" => i32::from(n != 0 || r != 0),
                "&&" => i32::from(n != 0 && r != 0),
                "==" | "=" => i32::from(n == r),
                "!=" => i32::from(n != r),
                ">" => i32::from(n > r),
                "<" => i32::from(n < r),
                ">=" => i32::from(n >= r),
                "<=" => i32::from(n <= r),
                "|" => n | r,
                "^" => n ^ r,
                "&" => n & r,
                "<<" => n.wrapping_shl(r as u32),
                ">>" => n.wrapping_shr(r as u32),
                "+" => n.wrapping_add(r),
                "-" => n.wrapping_sub(r),
                "*" => n.wrapping_mul(r),
                "/" if r == 0 => return Err("divide by zero in eval"),
                "%" if r == 0 => return Err("modulo by zero in eval"),
                "/" => n.wrapping_div(r),
                "%" => n.wrapping_rem(r),
                "**" if n == 0 && r == 0 => return Err("divide by zero in eval"),
                "**" if r >= 0 => n.wrapping_pow(r as u32),
                _ => return Err("negative exponent in eval"),
            };
        }
        Ok(n)
    }
}

/// Write a number in a base from 1 through 36, with at least `width` digits.
pub fn number(n: i32, base: i32, width: usize) -> Result<Vec<u8>> {
    if width > 1_000_000 {
        return Err("excessive width in eval");
    }
    let mut value = n.unsigned_abs();
    let mut v = Vec::new();
    if base == 1 {
        if value > 1_000_000 {
            return Err("excessive width in eval");
        }
        v.resize(value as usize, b'1');
        value = 0;
    }
    while value > 0 || base > 1 && v.is_empty() {
        v.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(value % base as u32) as usize]);
        value /= base as u32;
    }
    v.resize(v.len().max(width), b'0');
    if n < 0 {
        v.push(b'-')
    }
    v.reverse();
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_and_short_circuit() {
        assert_eq!(evaluate(b"0 || 7 == (1+2*3) || 1 / 0").0, Ok(1));
        assert_eq!(evaluate(b"2 ** 3 ** 2").0, Ok(512));
        assert!(evaluate(b"1 % 0").0.is_err());
    }
}
