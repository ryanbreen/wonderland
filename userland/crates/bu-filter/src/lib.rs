//! The filter language of the commands that list objects: scols-filter(5).
//! A command gives the columns it knows and the kind of value each one holds.
//!
//! What the manual page leaves open, such as which kind a comparison is made
//! in and what a cell without a value is equal to, follows util-linux 2.41.5,
//! observed as a black box through lsblk.
#![forbid(unsafe_code)]
use bu_regex::{Options, Regex};
use std::{
    cmp::Ordering,
    io::{self, Result},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    Number,
    Fraction,
    /// `1` for true, and `0` for false.
    Flag,
}

/// A value and its kind. None is a cell that has no value.
#[derive(Clone)]
enum Value {
    Text(Option<Vec<u8>>),
    Number(Option<u64>),
    Fraction(Option<f64>),
    Flag(Option<bool>),
}
use Value::{Flag, Fraction, Number, Text};

impl Value {
    fn kind(&self) -> Kind {
        match self {
            Text(_) => Kind::Text,
            Number(_) => Kind::Number,
            Fraction(_) => Kind::Fraction,
            Flag(_) => Kind::Flag,
        }
    }
    fn truth(&self) -> bool {
        match self {
            Text(v) => v.as_ref().is_some_and(|v| !v.is_empty()),
            Number(v) => v.is_some_and(|n| n != 0),
            Fraction(v) => v.is_some_and(|n| n != 0.),
            Flag(v) => *v == Some(true),
        }
    }
    /// The value as another kind. A whole number without a value becomes zero.
    /// A fraction or text without one stays without.
    fn to(self, kind: Kind) -> Result<Self> {
        if self.kind() == kind {
            return Ok(self);
        }
        let text = |v: Vec<u8>| String::from_utf8_lossy(v.trim_ascii()).into_owned();
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "a value is not a number");
        Ok(match (self, kind) {
            (Text(None), Kind::Number) => Number(None),
            (Text(None), Kind::Fraction) => Fraction(None),
            (Text(None), Kind::Flag) => Flag(None),
            (Text(Some(v)), Kind::Number) => Number(Some(text(v).parse().map_err(|_| invalid())?)),
            (Text(Some(v)), Kind::Fraction) => {
                let n: f64 = text(v).parse().map_err(|_| invalid())?;
                Fraction(Some(n).filter(|n| n.is_finite()))
            }
            (Text(Some(v)), _) => Flag(Some(v == b"1" || v.eq_ignore_ascii_case(b"true"))),
            (v, Kind::Flag) => Flag(Some(v.truth())),
            (v, Kind::Text) => Text(Some(match v {
                Number(n) => n.unwrap_or(0).to_string().into(),
                Fraction(n) => n.unwrap_or(0.).to_string().into(),
                v => v.truth().to_string().into(),
            })),
            (Number(n), _) => Fraction(Some(n.unwrap_or(0) as f64)),
            (Fraction(n), _) => Number(n.map(|n| n as u64)),
            (Flag(v), Kind::Number) => Number(Some(v.unwrap_or(false).into())),
            (Flag(v), _) => Fraction(Some(v.unwrap_or(false).into())),
        })
    }
}

/// Blanks around text do not count in a comparison.
fn trimmed(v: &[u8]) -> Vec<u8> {
    v.trim_ascii().to_vec()
}

#[derive(Clone, Copy)]
enum Op {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
}
impl Op {
    fn name(self) -> &'static str {
        match self {
            Op::Eq => "EQ",
            Op::Ne => "NE",
            Op::Lt => "LT",
            Op::Gt => "GT",
            Op::Le => "LE",
            Op::Ge => "GE",
        }
    }
    /// `order` is None where one side has no value.
    fn holds(self, order: Option<Ordering>) -> bool {
        order.is_some_and(|order| match self {
            Op::Eq => order.is_eq(),
            Op::Ne => order.is_ne(),
            Op::Lt => order.is_lt(),
            Op::Le => order.is_le(),
            Op::Ge => order.is_ge(),
            Op::Gt => order.is_gt(),
        })
    }
}

enum Node {
    /// A filter without an expression lets every row pass.
    All,
    Or(Box<Node>, Box<Node>),
    And(Box<Node>, Box<Node>),
    Not(Box<Node>),
    Column(String, Kind),
    Literal(Value),
    Compare(Box<Node>, Op, Box<Node>),
    /// The regular expression, its text, and whether it has to be absent.
    Match(Box<Node>, Box<Regex>, Vec<u8>, bool),
}

impl Node {
    /// The kind that a comparison with `self` on its left is made in: that of
    /// a literal beside a column, of a fraction beside an integer, and
    /// otherwise of the left side.
    fn common(&self, left: Kind, other: &Node, right: Kind) -> Kind {
        match (self, other) {
            (Node::Column(..), Node::Literal(_)) => right,
            _ if left == Kind::Number && right == Kind::Fraction => right,
            _ => left,
        }
    }

    fn value(&self, get: &impl Fn(&str) -> Vec<u8>) -> Result<Value> {
        let truth = |node: &Node| Ok::<_, io::Error>(node.value(get)?.truth());
        Ok(match self {
            Node::All => Flag(Some(true)),
            Node::Literal(v) => v.clone(),
            Node::Column(name, kind) => {
                let v = Some(get(name)).filter(|v| !v.is_empty());
                match kind {
                    Kind::Text => Text(v.map(|v| trimmed(&v))),
                    kind => Text(v).to(*kind)?,
                }
            }
            Node::Or(a, b) => Flag(Some(truth(a)? || truth(b)?)),
            Node::And(a, b) => Flag(Some(truth(a)? && truth(b)?)),
            Node::Not(a) => Flag(Some(!truth(a)?)),
            Node::Match(a, re, _, not) => {
                let Text(v) = a.value(get)?.to(Kind::Text)? else {
                    return Ok(Flag(None));
                };
                let found = re.is_match_bytes(&v.unwrap_or_default());
                Flag(Some(
                    found.map_err(|_| syntax("the pattern takes too long"))? != *not,
                ))
            }
            Node::Compare(a, op, b) => {
                let (x, y) = (a.value(get)?, b.value(get)?);
                let kind = a.common(x.kind(), b, y.kind());
                Flag(Some(op.holds(match (x.to(kind)?, y.to(kind)?) {
                    // Text is always comparable: having none comes first.
                    (Text(x), Text(y)) => Some(x.cmp(&y)),
                    (Number(x), Number(y)) => x.zip(y).map(|(x, y)| x.cmp(&y)),
                    (Fraction(x), Fraction(y)) => x.zip(y).and_then(|(x, y)| x.partial_cmp(&y)),
                    (Flag(x), Flag(y)) => x.zip(y).map(|(x, y)| x.cmp(&y)),
                    _ => None,
                })))
            }
        })
    }
}

fn syntax(reason: &str) -> io::Error {
    io::Error::other(reason)
}

/// The name of the column a word gives, and the kind of its values.
type Columns<'a> = &'a dyn Fn(&[u8]) -> Result<(String, Kind)>;
struct Parser<'a>(&'a [u8], Columns<'a>);

fn in_word(c: &u8) -> bool {
    c.is_ascii_alphanumeric() || b"_.%:/-".contains(c)
}

impl Parser<'_> {
    /// Whether the next token is this symbol, or this word in one case.
    fn eat(&mut self, symbol: &str, word: &str) -> bool {
        self.0 = self.0.trim_ascii_start();
        let mut rest = self.0.strip_prefix(symbol.as_bytes());
        if rest.is_none() && !word.is_empty() {
            let upper = word.to_uppercase();
            let found = self
                .0
                .strip_prefix(word.as_bytes())
                .or(self.0.strip_prefix(upper.as_bytes()));
            rest = found.filter(|rest| !rest.first().is_some_and(in_word));
        }
        self.0 = rest.unwrap_or(self.0);
        rest.is_some()
    }

    fn string(&mut self) -> Result<Option<Vec<u8>>> {
        self.0 = self.0.trim_ascii_start();
        let [quote @ (b'\'' | b'"'), tail @ ..] = self.0 else {
            return Ok(None);
        };
        let n = tail
            .iter()
            .position(|c| c == quote)
            .ok_or_else(|| syntax("a quote is not closed"))?;
        self.0 = &tail[n + 1..];
        Ok(Some(trimmed(&tail[..n])))
    }

    fn number(&mut self) -> Result<Value> {
        let digits = |text: &[u8]| text.iter().take_while(|c| c.is_ascii_digit()).count();
        let mut n = digits(self.0);
        let bytes = self.0;
        let part = |from: usize, to: usize| String::from_utf8_lossy(&bytes[from..to]).into_owned();
        let more = bytes[n..].strip_prefix(b".").map_or(0, digits);
        let value = if more > 0 {
            n += 1 + more;
            Fraction(part(0, n).parse().ok())
        } else {
            let mut number: Option<u64> = Some(part(0, n).parse().unwrap_or(u64::MAX));
            if let Some(power) = bytes
                .get(n)
                .and_then(|c| b"KMGTPEZY".iter().position(|x| x == c))
            {
                number = number.and_then(|n| n.checked_mul(1024u64.checked_pow(power as u32 + 1)?));
                n += if bytes[n + 1..].starts_with(b"iB") {
                    3
                } else {
                    1
                };
            }
            Number(Some(number.ok_or_else(|| {
                syntax(&format!("{} is too large", part(0, n)))
            })?))
        };
        if bytes.get(n).is_some_and(in_word) {
            let end = n + bytes[n..].iter().take_while(|c| in_word(c)).count();
            return Err(syntax(&format!("{} is not a number", part(0, end))));
        }
        self.0 = &bytes[n..];
        Ok(value)
    }

    /// A literal, a column, or an expression in parentheses.
    fn operand(&mut self, depth: u8) -> Result<Node> {
        if self.eat("(", "") {
            let inner = self.any(depth + 1)?;
            return if self.eat(")", "") {
                Ok(inner)
            } else {
                Err(syntax("a parenthesis is not closed"))
            };
        }
        if self.eat("!", "not") {
            if depth > 48 {
                return Err(syntax("it is nested too deeply"));
            }
            return Ok(Node::Not(Box::new(self.operand(depth + 1)?)));
        }
        if let Some(text) = self.string()? {
            return Ok(Node::Literal(Text(Some(text))));
        }
        for (word, value) in [("true", true), ("false", false)] {
            if self.eat(word, word) {
                return Ok(Node::Literal(Flag(Some(value))));
            }
        }
        match self.0.first() {
            None => Err(syntax("it ends too early")),
            Some(b'0'..=b'9') => Ok(Node::Literal(self.number()?)),
            Some(c) if c.is_ascii_alphabetic() => {
                let (word, rest) = self
                    .0
                    .split_at(self.0.iter().take_while(|c| in_word(c)).count());
                self.0 = rest;
                let (name, kind) = self.1(word)?;
                Ok(Node::Column(name, kind))
            }
            Some(_) => Err(self.unexpected()),
        }
    }

    fn unexpected(&self) -> io::Error {
        syntax(&format!(
            "unexpected text: {}",
            String::from_utf8_lossy(self.0)
        ))
    }

    /// Comparisons group from the left, and bind closer than `and` and `or`.
    fn comparison(&mut self, depth: u8) -> Result<Node> {
        const OPS: [(&str, &str, Op); 6] = [
            ("==", "eq", Op::Eq),
            ("!=", "ne", Op::Ne),
            (">=", "ge", Op::Ge),
            ("<=", "le", Op::Le),
            (">", "gt", Op::Gt),
            ("<", "lt", Op::Lt),
        ];
        let mut left = self.operand(depth)?;
        loop {
            let not = self.eat("!~", "");
            if not || self.eat("=~", "") {
                let pattern = self
                    .string()?
                    .ok_or_else(|| syntax("a pattern has to be in quotes"))?;
                let options = Options {
                    extended: true,
                    ..Default::default()
                };
                let regex =
                    Regex::new_bytes(&pattern, options).map_err(|e| syntax(e.regcomp(&pattern)))?;
                left = Node::Match(Box::new(left), Box::new(regex), pattern, not);
            } else if let Some(op) = OPS.iter().find(|op| self.eat(op.0, op.1)) {
                left = Node::Compare(Box::new(left), op.2, Box::new(self.operand(depth)?));
            } else {
                return Ok(left);
            }
        }
    }

    /// `and` and `or` have the same precedence, and group from the left.
    fn any(&mut self, depth: u8) -> Result<Node> {
        if depth > 48 {
            return Err(syntax("it is nested too deeply"));
        }
        let mut left = self.comparison(depth)?;
        loop {
            let or = self.eat("||", "or");
            if !or && !self.eat("&&", "and") {
                return Ok(left);
            }
            let right = Box::new(self.comparison(depth)?);
            left = if or {
                Node::Or(Box::new(left), right)
            } else {
                Node::And(Box::new(left), right)
            };
        }
    }
}

/// `{`, the members of an object that are not empty, and `}`.
fn object(depth: usize, members: &[String]) -> String {
    let pad = " ".repeat(3 * depth);
    let lines: Vec<String> = members.iter().map(|m| format!("{pad}   {m}")).collect();
    format!("{{\n{}\n{pad}}}", lines.join(",\n"))
}

impl Node {
    /// A member of the JSON that shows the expression, `depth` levels deep.
    fn dump(&self, depth: usize) -> String {
        let quoted = |text: &[u8]| format!("{:?}", String::from_utf8_lossy(text));
        let param = |name: &str, value: String| {
            let member = format!("\"{name}\": {value}");
            format!("\"param\": {}", object(depth, &[member]))
        };
        let expr = |name: &str, parts: &[String]| {
            let head = [format!("\"type\": \"{name}\"")];
            format!("\"expr\": {}", object(depth, &[&head, parts].concat()))
        };
        let pair = |a: &Node, b: &Node| [a.dump(depth + 1), b.dump(depth + 1)];
        match self {
            Node::All => String::new(),
            Node::Or(a, b) => expr("OR", &pair(a, b)),
            Node::And(a, b) => expr("AND", &pair(a, b)),
            Node::Not(a) => expr("NOT", &[a.dump(depth + 1)]),
            Node::Compare(a, op, b) => expr(op.name(), &pair(a, b)),
            Node::Match(a, _, pattern, not) => {
                let pattern = Node::Literal(Text(Some(pattern.clone())));
                expr(if *not { "NREG" } else { "REG" }, &pair(a, &pattern))
            }
            Node::Column(name, _) => param("column", quoted(name.as_bytes())),
            Node::Literal(value) => match value {
                Text(v) => param("string", quoted(v.as_deref().unwrap_or_default())),
                Number(v) => param("number", v.unwrap_or(0).to_string()),
                Fraction(v) => param("float", v.unwrap_or(0.).to_string()),
                Flag(v) => param("bool", (*v == Some(true)).to_string()),
            },
        }
    }
}

pub struct Filter(Node);
impl Filter {
    /// The filter that lets every row pass.
    pub fn all() -> Self {
        Self(Node::All)
    }
    /// The filter for what passes both.
    pub fn and(self, other: Self) -> Self {
        match (self.0, other.0) {
            (Node::All, node) | (node, Node::All) => Self(node),
            (a, b) => Self(Node::And(Box::new(a), Box::new(b))),
        }
    }
    /// The expression as JSON, for `--debug-filter`.
    pub fn dump(&self) -> String {
        match &self.0 {
            Node::All => "{\n\n}\n".into(),
            node => object(0, &[node.dump(1)]) + "\n",
        }
    }
    /// Whether a row passes. `get` gives its value for a column, empty where
    /// it has none. A value that has to be a number and is not is an error.
    pub fn test(&self, get: &impl Fn(&str) -> Vec<u8>) -> Result<bool> {
        Ok(self.0.value(get)?.truth())
    }
}

/// Read an expression. An error is that of `columns`, or says what is wrong
/// with the text.
pub fn parse(text: &[u8], columns: Columns<'_>) -> Result<Filter> {
    if text.len() > 4096 {
        return Err(syntax("it is too long"));
    }
    let mut parser = Parser(text, columns);
    let node = parser.any(0)?;
    if !parser.0.trim_ascii().is_empty() {
        return Err(parser.unexpected());
    }
    Ok(Filter(node))
}

#[cfg(test)]
mod tests;
