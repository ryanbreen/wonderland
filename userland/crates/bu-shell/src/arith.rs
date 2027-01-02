//! Arithmetic expansion: C's signed integer expressions on 64-bit values,
//! POSIX.1-2024 XCU 2.6.4.
use crate::{ast::Bytes, variables::Key};

/// The variables an expression reads and assigns.
pub trait Variables {
    /// The value, or an error when `set -u` rejects an unset name.
    fn value(&mut self, name: &[u8]) -> Result<Option<Bytes>, Bytes>;
    fn assign(&mut self, name: &[u8], value: i64) -> Result<(), Bytes>;
    /// Whether the name can have a subscript.
    fn is_array(&self, name: &[u8]) -> bool;
    /// The text of a subscript after its expansions, which text from a string
    /// has not had.
    fn expand(&mut self, name: &[u8], subscript: &[u8]) -> Result<Bytes, Bytes>;
    /// What a subscript stands for. There is none if it is out of range.
    fn key(&mut self, name: &[u8], subscript: &[u8]) -> Result<Option<Key>, Bytes>;
    fn element(&mut self, name: &[u8], key: &Key) -> Result<Option<Bytes>, Bytes>;
    fn assign_element(&mut self, name: &[u8], key: &Key, value: i64) -> Result<(), Bytes>;
    /// Whether another level of nesting no longer fits on the stack.
    fn deep(&self) -> bool;
}

/// How the error for a name that `set -u` rejects ends.
pub const UNBOUND: &[u8] = b": unbound variable";

/// A value can be an expression that names other variables, or itself.
const MAX_DEPTH: usize = 64;

/// A variable or an element. A subscript that is out of range has no key.
enum Target<'a> {
    Whole(&'a [u8]),
    Element(&'a [u8], Option<Key>),
}

struct Reader<'a> {
    text: &'a [u8],
    /// Which bytes came from expansions, where a bracket ends no subscript.
    /// It is empty if there are none.
    made: &'a [bool],
    /// Whether the text is a string or a value, which had no expansions.
    string: bool,
    pos: usize,
    /// The current token, for a message.
    token: usize,
    variables: &'a mut dyn Variables,
    depth: usize,
}

type Value = Result<i64, Bytes>;

/// Binary operators with their precedence, the longest first.
const OPERATORS: [(&str, u8); 19] = [
    ("<<", 9),
    (">>", 9),
    ("<=", 8),
    (">=", 8),
    ("==", 7),
    ("!=", 7),
    ("&&", 3),
    ("||", 2),
    ("**", 12),
    ("<", 8),
    (">", 8),
    ("&", 6),
    ("^", 5),
    ("|", 4),
    ("+", 10),
    ("-", 10),
    ("*", 11),
    ("/", 11),
    ("%", 11),
];
const POWER: u8 = 12;

pub fn evaluate(text: &[u8], variables: &mut dyn Variables) -> Value {
    evaluate_at(text, None, variables, 0)
}

/// Evaluate text after its expansions. `made` says which bytes came from them.
pub fn evaluate_expanded(text: &[u8], made: &[bool], variables: &mut dyn Variables) -> Value {
    evaluate_at(text, Some(made), variables, 0)
}

fn evaluate_at(
    text: &[u8],
    made: Option<&[bool]>,
    variables: &mut dyn Variables,
    depth: usize,
) -> Value {
    let start = text.iter().position(|&b| !is_blank(b));
    let start = start.unwrap_or(text.len());
    let mut reader = Reader {
        text: &text[start..],
        made: made.and_then(|made| made.get(start..)).unwrap_or_default(),
        string: made.is_none(),
        pos: 0,
        token: 0,
        variables,
        depth,
    };
    if reader.peek().is_none() {
        return Ok(0);
    }
    let value = reader.comma(true)?;
    if let Some(next) = reader.peek() {
        reader.token = reader.pos;
        return reader.fail(match next {
            b'=' => "attempted assignment to non-variable",
            b if begins_token(b) => "syntax error in expression",
            _ => NO_OPERATOR,
        });
    }
    Ok(value)
}

const NO_OPERATOR: &str = "syntax error: invalid arithmetic operator";

/// Whether an expression can have this byte outside of a name, a number, and a subscript.
fn begins_token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_()~!:?=*/%+-<>&^|,".contains(&b)
}

fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n')
}

impl<'a> Reader<'a> {
    fn fail<T>(&self, reason: &str) -> Result<T, Bytes> {
        self.fail_before(self.text.len(), reason)
    }

    /// The same, where the message shows the expression up to a place.
    fn fail_before<T>(&self, end: usize, reason: &str) -> Result<T, Bytes> {
        let mut message = self.text[..end].to_vec();
        message.extend(format!(": {reason} (error token is \"").as_bytes());
        message.extend(&self.text[self.token.min(end)..end]);
        message.extend(b"\")");
        Err(message)
    }

    fn peek(&mut self) -> Option<u8> {
        while self.text.get(self.pos).is_some_and(|&b| is_blank(b)) {
            self.pos += 1;
        }
        self.text.get(self.pos).copied()
    }

    fn starts(&mut self, operator: &str) -> bool {
        self.peek() == operator.bytes().next() && self.here(operator)
    }

    fn here(&self, operator: &str) -> bool {
        self.text[self.pos..].starts_with(operator.as_bytes())
    }

    /// What follows a name or a number is read before the value counts for anything.
    fn look_ahead(&mut self) -> Result<(), Bytes> {
        if self.peek().is_some_and(|b| !begins_token(b)) {
            self.token = self.pos;
            return self.fail(NO_OPERATOR);
        }
        Ok(())
    }

    fn take(&mut self, operator: &str) -> bool {
        let found = self.starts(operator);
        if found {
            self.token = self.pos;
            self.pos += operator.len();
        }
        found
    }

    /// `live` is false in a part that is parsed but not evaluated.
    fn comma(&mut self, live: bool) -> Value {
        let mut value = self.assignment(live)?;
        while self.take(",") {
            value = self.assignment(live)?;
        }
        Ok(value)
    }

    fn name(&mut self) -> Option<&'a [u8]> {
        self.peek();
        let text = self.text;
        let rest = &text[self.pos..];
        let len = rest
            .iter()
            .take_while(|&&b| b.is_ascii_alphanumeric() || b == b'_')
            .count();
        (len > 0 && !rest[0].is_ascii_digit()).then(|| &rest[..len])
    }

    /// The assignment operator here, as the operator it applies.
    fn assigns(&mut self) -> Option<&'static str> {
        const ASSIGNMENTS: [&str; 10] = ["*", "/", "%", "+", "-", "<<", ">>", "&", "^", "|"];
        self.peek().filter(|b| b"=*/%+-<>&^|".contains(b))?;
        if self.here("=") && !self.here("==") {
            return Some("");
        }
        let mut all = ASSIGNMENTS.into_iter();
        all.find(|op| self.text.get(self.pos + op.len()) == Some(&b'=') && self.here(op))
    }

    /// Refuse more operators and parentheses than the stack holds.
    fn nest(&self) -> Result<(), Bytes> {
        if self.variables.deep() {
            return self.fail("expression recursion level exceeded");
        }
        Ok(())
    }

    fn assignment(&mut self, live: bool) -> Value {
        self.nest()?;
        if let Some(name) = self.name() {
            let start = self.pos;
            self.pos += name.len();
            let subscript = self.subscript(name)?;
            if let Some(operator) = self.assigns() {
                let target = self.target(name, subscript, live)?;
                self.token = self.pos;
                self.pos += operator.len() + 1;
                let mut value = self.assignment(live)?;
                if live {
                    if !operator.is_empty() {
                        let old = self.read(&target)?;
                        value = self.apply(operator, old, value)?;
                    }
                    self.write(&target, value)?;
                }
                return Ok(value);
            }
            self.pos = start;
        }
        let condition = self.binary(0, live)?;
        if !self.take("?") {
            return Ok(condition);
        }
        let yes = self.comma(live && condition != 0)?;
        if !self.take(":") {
            return self.fail("`:' expected for conditional expression");
        }
        let no = self.assignment(live && condition == 0)?;
        Ok(if condition != 0 { yes } else { no })
    }

    fn binary(&mut self, least: u8, live: bool) -> Value {
        self.nest()?;
        let mut left = self.unary(live)?;
        loop {
            let start = self.peek().filter(|b| b"<>=!&|*^+-/%".contains(b));
            let mut all = OPERATORS.into_iter().filter(|_| start.is_some());
            let found = all.find(|(op, _)| start == op.bytes().next() && self.here(op));
            let Some((operator, level)) = found.filter(|&(_, level)| level >= least) else {
                return Ok(left);
            };
            // `a = b` is an assignment only after a name.
            if self.assigns().is_some() {
                self.token = self.pos;
                return self.fail("attempted assignment to non-variable");
            }
            self.take(operator);
            self.peek();
            let operand = self.pos;
            // Only the power operator groups from the right.
            let next = if level == POWER { level } else { level + 1 };
            let needed = match operator {
                "&&" => left != 0,
                "||" => left == 0,
                _ => true,
            };
            let right = self.binary(next, live && needed)?;
            if right == 0 && matches!(operator, "/" | "%") {
                // The message shows the whole divisor.
                self.token = operand;
            }
            left = match operator {
                "&&" => (left != 0 && right != 0).into(),
                "||" => (left != 0 || right != 0).into(),
                _ if live => self.apply(operator, left, right)?,
                _ => 0,
            };
        }
    }

    fn apply(&mut self, operator: &str, a: i64, b: i64) -> Value {
        Ok(match operator {
            "*" => a.wrapping_mul(b),
            "/" | "%" if b == 0 => return self.fail("division by 0"),
            "/" => a.wrapping_div(b),
            "%" => a.wrapping_rem(b),
            "+" => a.wrapping_add(b),
            "-" => a.wrapping_sub(b),
            "<<" => a.wrapping_shl(b as u32),
            ">>" => a.wrapping_shr(b as u32),
            "<" => (a < b).into(),
            ">" => (a > b).into(),
            "<=" => (a <= b).into(),
            ">=" => (a >= b).into(),
            "==" => (a == b).into(),
            "!=" => (a != b).into(),
            "&" => a & b,
            "^" => a ^ b,
            "|" => a | b,
            _ => {
                if b < 0 {
                    if self.peek().is_some() {
                        self.token = self.pos;
                    }
                    return self.fail("exponent less than 0");
                }
                let (mut base, mut power, mut result) = (a, b, 1_i64);
                while power > 0 {
                    if power & 1 == 1 {
                        result = result.wrapping_mul(base);
                    }
                    base = base.wrapping_mul(base);
                    power >>= 1;
                }
                result
            }
        })
    }

    fn unary(&mut self, live: bool) -> Value {
        self.nest()?;
        for (operator, step) in [("++", 1), ("--", -1)] {
            if self.starts(operator) {
                let start = self.pos;
                self.take(operator);
                if let Some(name) = self.name() {
                    self.token = self.pos;
                    self.pos += name.len();
                    let subscript = self.subscript(name)?;
                    let target = self.target(name, subscript, live)?;
                    return self.step(&target, step, live);
                }
                // Without a name these are two signs.
                self.pos = start;
            }
        }
        if self.take("!") {
            return Ok((self.unary(live)? == 0).into());
        }
        if self.take("~") {
            return Ok(!self.unary(live)?);
        }
        if self.take("+") {
            return self.unary(live);
        }
        if self.take("-") {
            return Ok(self.unary(live)?.wrapping_neg());
        }
        if self.take("(") {
            let value = self.comma(live)?;
            if !self.take(")") {
                self.token = self.pos;
                return self.fail("missing `)'");
            }
            return Ok(value);
        }
        if let Some(name) = self.name() {
            self.token = self.pos;
            self.pos += name.len();
            let subscript = self.subscript(name)?;
            self.look_ahead()?;
            let target = self.target(name, subscript, live)?;
            for (operator, step) in [("++", 1), ("--", -1)] {
                if self.take(operator) {
                    let new = self.step(&target, step, live)?;
                    return Ok(new.wrapping_sub(step));
                }
            }
            return if live { self.read(&target) } else { Ok(0) };
        }
        match self.peek() {
            Some(b) if b.is_ascii_digit() => {
                let value = self.number()?;
                self.look_ahead()?;
                Ok(value)
            }
            Some(_) => {
                self.token = self.pos;
                self.fail("syntax error: operand expected")
            }
            // The message names the operator that lacks its operand.
            None => self.fail("syntax error: operand expected"),
        }
    }

    /// Read the subscript after a name, if there is one. Quotes in it that
    /// were in the source have done their work.
    fn subscript(&mut self, name: &[u8]) -> Result<Option<Bytes>, Bytes> {
        if self.text.get(self.pos) != Some(&b'[') || !self.variables.is_array(name) {
            return Ok(None);
        }
        let made = |i: usize| self.made.get(i).copied().unwrap_or(false);
        let (mut depth, mut quote) = (0, None);
        let mut subscript = Vec::new();
        for i in self.pos + 1..self.text.len() {
            let b = self.text[i];
            match b {
                _ if made(i) => {}
                _ if quote == Some(b) => {
                    quote = None;
                    if !self.string {
                        continue;
                    }
                }
                _ if quote.is_some() => {}
                b'\'' | b'"' => {
                    quote = Some(b);
                    if !self.string {
                        continue;
                    }
                }
                b'[' => depth += 1,
                b']' if depth == 0 => {
                    self.pos = i + 1;
                    return Ok(Some(subscript));
                }
                b']' => depth -= 1,
                _ => {}
            }
            subscript.push(b);
        }
        self.token = self.pos - name.len();
        self.fail("bad array subscript")
    }

    fn target(
        &mut self,
        name: &'a [u8],
        subscript: Option<Bytes>,
        live: bool,
    ) -> Result<Target<'a>, Bytes> {
        Ok(match subscript {
            Some(subscript) => {
                let key = if live {
                    let subscript = match self.string {
                        true => self.variables.expand(name, &subscript)?,
                        false => subscript,
                    };
                    self.variables.key(name, &subscript)?
                } else {
                    None
                };
                Target::Element(name, key)
            }
            None => Target::Whole(name),
        })
    }

    fn step(&mut self, target: &Target, step: i64, live: bool) -> Value {
        if !live {
            return Ok(0);
        }
        let value = self.read(target)?.wrapping_add(step);
        self.write(target, value)?;
        Ok(value)
    }

    fn read(&mut self, target: &Target) -> Value {
        let text = match target {
            Target::Whole(name) => self.variables.value(name)?,
            Target::Element(name, Some(key)) => self.variables.element(name, key)?,
            Target::Element(_, None) => None,
        };
        text.map_or(Ok(0), |text| self.contents(&text))
    }

    fn write(&mut self, target: &Target, value: i64) -> Result<(), Bytes> {
        match target {
            Target::Whole(name) => self.variables.assign(name, value),
            Target::Element(name, Some(key)) => self.variables.assign_element(name, key, value),
            // The message is already written.
            Target::Element(_, None) => Err(Vec::new()),
        }
    }

    /// The number that the text of a variable stands for.
    fn contents(&mut self, text: &[u8]) -> Value {
        if let Some(number) = std::str::from_utf8(text).ok().and_then(plain_number) {
            return Ok(number);
        }
        if self.depth == MAX_DEPTH {
            return self.fail("expression recursion level exceeded");
        }
        evaluate_at(text, None, self.variables, self.depth + 1)
    }

    fn number(&mut self) -> Value {
        self.token = self.pos;
        let rest = &self.text[self.pos..];
        let len = rest
            .iter()
            .take_while(|&&b| b.is_ascii_alphanumeric() || b"_@#".contains(&b))
            .count();
        self.pos += len;
        let text = &rest[..len];
        let (radix, digits) = match text {
            [b'0', b'x' | b'X', rest @ ..] => (16, rest),
            [b'0', rest @ ..] => (8, rest),
            _ => match text.iter().position(|&b| b == b'#') {
                Some(end) => (self.base(&text[..end])?, &text[end + 1..]),
                None => (10, text),
            },
        };
        if digits.contains(&b'#') {
            return self.fail_before(self.pos, "invalid number");
        }
        if digits.is_empty() && text.ends_with(b"#") {
            return self.fail_before(self.pos, "invalid integer constant");
        }
        let mut value = 0_i64;
        for &b in digits {
            let Some(digit) = digit(b, radix) else {
                return self.fail_before(self.pos, "value too great for base");
            };
            value = value.wrapping_mul(radix).wrapping_add(digit);
        }
        Ok(value)
    }

    /// The base of a constant such as `16#ff`.
    fn base(&self, text: &[u8]) -> Value {
        let base = std::str::from_utf8(text).ok().and_then(plain_number);
        match base.filter(|base| (2..=64).contains(base)) {
            Some(base) => Ok(base),
            None => self.fail_before(self.pos, "invalid arithmetic base"),
        }
    }
}

/// The value of a digit in a base up to 64. Letters have two cases only in a
/// base over 36.
fn digit(b: u8, radix: i64) -> Option<i64> {
    let value = match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'z' => b - b'a' + 10,
        b'A'..=b'Z' if radix <= 36 => b - b'A' + 10,
        b'A'..=b'Z' => b - b'A' + 36,
        b'@' => 62,
        b'_' => 63,
        _ => return None,
    };
    Some(value.into()).filter(|value| *value < radix)
}

/// A decimal value that does not start with 0, which is the usual variable.
pub fn plain_number(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.starts_with('0') && digits.len() > 1 || digits.starts_with('+') {
        return None;
    }
    text.parse().ok()
}
