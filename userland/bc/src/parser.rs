use crate::{
    names::{Name, Names},
    stack::Stack,
    Map, N,
};
use std::{cell::RefCell, ops::Range, rc::Rc};

pub enum Expr {
    /// A constant as it is written, the bytes of code that it takes, and its value in the base
    /// of its last use.
    Literal(Box<str>, usize, RefCell<Option<(u32, N)>>),
    Var(Name),
    Index(Name, Box<Expr>),
    Array(Name),
    Call(Name, Vec<Expr>),
    Group(Box<Expr>),
    Negative(Box<Expr>),
    Not(Box<Expr>),
    /// ++ and --.
    Count(Box<Expr>, Count),
    /// An assignment, and what it does with the old value.
    Assign(Option<Op>, Box<Expr>, Box<Expr>),
    /// Operators side by side, each with what is behind it. They apply from left to right, and
    /// there can be a million of them.
    Chain(Box<Expr>, Vec<(Op, Expr)>),
    Text(String),
}
#[derive(Clone, Copy)]
pub struct Count {
    pub up: bool,
    /// Whether the value is the one before.
    pub post: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Equal,
    Unequal,
    Less,
    Greater,
    AtMost,
    AtLeast,
    And,
    Or,
}
impl Op {
    /// The bytes of code that it takes.
    fn size(self) -> usize {
        match self {
            Op::And | Op::Or => 11,
            _ => 1,
        }
    }
}
/// An operator between two operands, or behind one.
#[derive(Clone, Copy)]
enum Operator {
    Binary(Op),
    Assign(Option<Op>),
    Count(bool),
}
/// The operator of a token, and how tightly it binds.
fn operator(s: &str) -> Option<(Operator, u8)> {
    let calculation = |b: u8| {
        Some(match b {
            b'+' => (Op::Add, 6),
            b'-' => (Op::Sub, 6),
            b'*' => (Op::Mul, 7),
            b'/' => (Op::Div, 7),
            b'%' => (Op::Rem, 7),
            b'^' => (Op::Pow, 8),
            _ => return None,
        })
    };
    let (op, p) = match *s.as_bytes() {
        [b'='] => return Some((Operator::Assign(None), 5)),
        [b'<'] => (Op::Less, 4),
        [b'>'] => (Op::Greater, 4),
        [b] => calculation(b)?,
        [b'+', b'+'] => return Some((Operator::Count(true), 10)),
        [b'-', b'-'] => return Some((Operator::Count(false), 10)),
        [b'|', b'|'] => (Op::Or, 1),
        [b'&', b'&'] => (Op::And, 2),
        [b'=', b'='] => (Op::Equal, 4),
        [b'!', b'='] => (Op::Unequal, 4),
        [b'<', b'='] => (Op::AtMost, 4),
        [b'>', b'='] => (Op::AtLeast, 4),
        [b, b'='] => return Some((Operator::Assign(Some(calculation(b)?.0)), 5)),
        _ => return None,
    };
    Some((Operator::Binary(op), p))
}
pub struct Param {
    pub name: Name,
    pub array: bool,
    pub reference: bool,
}
pub struct Function {
    pub params: Vec<Param>,
    pub locals: Vec<Param>,
    pub body: Vec<Step>,
}
/// A statement and the offset of its code, which run-time diagnostics name.
pub struct Step {
    pub at: usize,
    pub stmt: Stmt,
}
type At = Option<(usize, Expr)>;
pub enum Stmt {
    Block(Vec<Step>),
    If(Expr, Box<Step>, Option<Box<Step>>),
    Loop(Option<Expr>, At, At, Box<Step>),
    /// A definition, and what is wrong with its header, which its automatic
    /// variables belong to, and with its body.
    Define(Name, Rc<Function>, [Part; 2]),
    Return(Option<Expr>),
    Print(Vec<Expr>),
    Command(String),
    Text(String),
    /// An expression, and whether its value is printed.
    Eval(Expr, bool),
}
/// A part of a definition.
#[derive(Clone)]
pub struct Part {
    /// Which of the notes are about it.
    pub notes: Range<usize>,
    /// Whether it holds an illegal character, or does not end.
    pub broken: bool,
}
/// Whether a statement of this expression is an assignment, which prints
/// nothing. One behind a sign or a negation is still one.
fn assigns(e: &Expr) -> bool {
    match e {
        Expr::Assign(..) => true,
        Expr::Negative(e) | Expr::Not(e) => assigns(e),
        _ => false,
    }
}
/// A constant as the program stores it: without the zeros before it and the
/// point after it.
fn constant(s: &str) -> &str {
    let s = s.trim_start_matches('0');
    s.strip_suffix('.').unwrap_or(s)
}
/// The bytes of code a constant takes: 0 and 1 have operations of their own.
fn constant_size(s: &str) -> usize {
    match constant(s) {
        "" | "1" => 1,
        s => s.len() + 2,
    }
}
/// The bytes of code an expression takes. The evaluator counts the same
/// bytes as it goes; this counts those that it skips.
pub fn size(e: &Expr) -> usize {
    match e {
        Expr::Literal(_, size, _) => *size,
        Expr::Var(_) => 2,
        Expr::Array(_) => 3,
        Expr::Index(_, i) => size(i) + 2,
        Expr::Group(e) => size(e),
        Expr::Text(s) => s.chars().count() + 2,
        Expr::Negative(e) | Expr::Not(e) => size(e) + 1,
        Expr::Count(e, count) => match &**e {
            Expr::Index(_, i) => size(i) + 5 + usize::from(count.post),
            _ => 4,
        },
        Expr::Assign(op, a, b) => {
            size(b)
                + match (op, &**a) {
                    (None, Expr::Index(_, i)) => size(i) + 2,
                    (None, _) => 2,
                    (_, Expr::Index(_, i)) => size(i) + 6,
                    _ => 5,
                }
        }
        Expr::Chain(first, rest) => {
            let rest = rest.iter().map(|(op, e)| size(e) + op.size());
            size(first) + rest.sum::<usize>()
        }
        Expr::Call(name, args) => {
            let user = !name.built_in();
            args.iter().map(size).sum::<usize>() + 2 + if user { args.len() + 1 } else { 0 }
        }
    }
}
/// Tokens, one behind the other.
#[derive(Default)]
pub struct Tokens {
    text: String,
    /// Where each token ends.
    ends: Vec<usize>,
}
impl Tokens {
    pub fn len(&self) -> usize {
        self.ends.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }
    pub fn clear(&mut self) {
        self.text.clear();
        self.ends.clear();
    }
    pub fn get(&self, at: usize) -> Option<&str> {
        let end = *self.ends.get(at)?;
        let start = at.checked_sub(1).map_or(0, |before| self.ends[before]);
        Some(&self.text[start..end])
    }
    pub fn last(&self) -> Option<&str> {
        self.get(self.len().checked_sub(1)?)
    }
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        (0..self.len()).filter_map(|at| self.get(at))
    }
    /// What was added since the last token becomes one.
    fn end(&mut self) {
        self.ends.push(self.text.len());
    }
    pub fn push(&mut self, token: &str) {
        self.text.push_str(token);
        self.end();
    }
}
/// Tokens of the statements that a line completes. A new line that does not
/// complete them, inside braces or after a header, is a token of its own.
#[derive(Default)]
pub struct Lexer {
    pub tokens: Tokens,
    /// The line of each token. A new line belongs to the line it starts.
    pub rows: Vec<usize>,
    /// Bytes that no token can hold, with their lines and the number of tokens
    /// before them.
    pub illegal: Vec<(usize, u8, usize)>,
    pub comment: bool,
    /// The text after an opening quote, and the line of that quote.
    pub string: Option<(usize, String)>,
    depth: i32,
    continued_number: bool,
}
impl Lexer {
    /// Begin with other statements, in the same memory.
    pub fn clear(&mut self) {
        self.tokens.clear();
        self.rows.clear();
        self.illegal.clear();
        self.comment = false;
        self.string = None;
        self.depth = 0;
        self.continued_number = false;
    }
    fn push(&mut self, token: &str, row: usize) {
        self.tokens.push(token);
        self.rows.push(row);
    }
    pub fn line(&mut self, line: &[u8], row: usize, strict: bool) -> bool {
        let before = self.tokens.len();
        let mut chars = line.iter().copied().map(char::from).peekable();
        while let Some(c) = chars.next() {
            if self.comment {
                if c == '*' && chars.next_if_eq(&'/').is_some() {
                    self.comment = false
                }
                continue;
            }
            if let Some((_, s)) = &mut self.string {
                if c == '"' {
                    let s = self.string.take().unwrap().1;
                    self.push(&format!("\"{s}"), row)
                } else {
                    s.push(c)
                }
                continue;
            }
            let resume = std::mem::take(&mut self.continued_number);
            match c {
                '/' if chars.next_if_eq(&'*').is_some() => {
                    self.comment = true;
                    continue;
                }
                '#' if !strict => break,
                '"' => {
                    self.string = Some((row, String::new()));
                    continue;
                }
                '\\' if chars.peek() == Some(&'\n') => return false,
                ' ' | '\t' | '\n' => continue,
                '{' => {
                    self.depth += 1;
                    self.tokens.text.push(c)
                }
                '}' => {
                    self.depth -= 1;
                    self.tokens.text.push(c)
                }
                'a'..='z' => {
                    self.tokens.text.push(c);
                    while let Some(x) =
                        chars.next_if(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || *x == '_')
                    {
                        self.tokens.text.push(x)
                    }
                }
                '0'..='9' | 'A'..='Z' | '.' => {
                    // A number holds one point.
                    let mut point = false;
                    if resume {
                        point = self.tokens.last().is_some_and(|s| s.contains('.'));
                        if c == '.' && point {
                            point = false;
                        } else {
                            self.tokens.ends.pop();
                            self.rows.pop();
                        }
                    }
                    point |= c == '.';
                    self.tokens.text.push(c);
                    while let Some(x) = chars.next_if(|x| {
                        x.is_ascii_digit() || x.is_ascii_uppercase() || *x == '.' && !point
                    }) {
                        point |= x == '.';
                        self.tokens.text.push(x)
                    }
                    if chars.peek() == Some(&'\\') && chars.clone().eq("\\\n".chars()) {
                        self.continued_number = true;
                        self.push("", row);
                        return false;
                    }
                }
                '+' | '-' | '*' | '/' | '%' | '^' | '<' | '>' | '!' | '=' | '&' | '|' | '('
                | ')' | '[' | ']' | ',' | ';' => {
                    if let Some(x) = chars.next_if(|x| {
                        *x == '=' && "+-*/%^<>!=".contains(c) || *x == c && "+-&|".contains(c)
                    }) {
                        self.tokens.text.extend([c, x])
                    } else if c == '|' {
                        self.illegal.push((row, c as u8, self.tokens.len()));
                        continue;
                    } else {
                        self.tokens.text.push(c)
                    }
                }
                _ => {
                    self.illegal.push((row, c as u8, self.tokens.len()));
                    continue;
                }
            }
            self.push("", row)
        }
        if self.string.is_some() || self.comment {
            return false;
        }
        if !line.ends_with(b"\n") {
            self.depth = self.depth.max(0);
            return self.depth == 0;
        }
        if self.depth > 0 {
            self.push("\n", row + 1);
            return false;
        }
        // A completed header still needs a statement, which one new line may
        // precede. An ordinary call ending in ')' must execute immediately,
        // even on an interactive pipe.
        let header = match self.tokens.last() {
            Some("else") => self.tokens.iter().any(|s| s == "if"),
            Some(")") => opening_paren(&self.tokens).is_some_and(|i| {
                let before = |n| self.tokens.get(i.checked_sub(n)?);
                matches!(before(1), Some("if" | "while" | "for"))
                    || before(2) == Some("define")
                    || before(2) == Some("void") && before(3) == Some("define")
            }),
            _ => false,
        };
        if header {
            self.push("\n", row + 1);
            return false;
        }
        // A comment may still leave a header waiting; an empty line may not.
        if before == self.tokens.len()
            && self.tokens.last().is_some_and(|s| s == "\n")
            && !line.trim_ascii().is_empty()
        {
            return false;
        }
        self.depth = 0;
        true
    }
}
/// Where the parenthesis opened that the last token closes.
fn opening_paren(words: &Tokens) -> Option<usize> {
    let mut nested = 0;
    for i in (0..words.len() - 1).rev() {
        match words.get(i)? {
            ")" => nested += 1,
            "(" if nested == 0 => return Some(i),
            "(" => nested -= 1,
            _ => (),
        }
    }
    None
}
/// Something to report about the statements, on a line.
pub struct Note {
    pub row: usize,
    /// How many tokens were read before it.
    pub at: usize,
    pub message: String,
    /// Standard syntax lacks this, though this program accepts it.
    pub extension: bool,
}
/// A syntax error, at the token that the parser has reached.
struct Unexpected;
type Result<T> = std::result::Result<T, Unexpected>;
struct Parser<'a> {
    words: &'a Tokens,
    rows: &'a [usize],
    illegal: &'a [(usize, u8, usize)],
    /// The line that the end of the statements counts for.
    end: usize,
    at: usize,
    notes: Vec<Note>,
    /// Whether the last definition of each function is of a void one. The calls
    /// in its own body and after it follow that, even when it had an error.
    voids: &'a mut Map<Name, bool>,
    names: &'a mut Names,
    /// Definitions whose bodies do not end.
    broken: Vec<Step>,
    /// Inside a definition, and whether that is of a void function.
    function: Option<bool>,
    loops: usize,
    /// The value of the expression so far is that of a comparison, which
    /// standard syntax keeps to conditions.
    compared: bool,
    /// Where the current line or definition began: a definition stands alone.
    start: usize,
    /// Where parsing went on after the last syntax error, which is below zero
    /// when that was in the statements before.
    resumed: Option<isize>,
    code: usize,
    stack: Stack,
    /// The statements nest too deeply, and nothing after that is read.
    exhausted: bool,
}
/// Parse the statements of `lexer`, whose end counts for line `end`. The notes
/// are in the order of the statements and include the syntax errors. The
/// statements are None when they nest too deeply. `resumed` is kept from the
/// statements before for the ones after.
pub fn parse(
    lexer: &Lexer,
    end: usize,
    (voids, names): (&mut Map<Name, bool>, &mut Names),
    stack: Stack,
    resumed: &mut Option<isize>,
) -> (Vec<Note>, Option<Vec<Step>>) {
    let mut p = Parser {
        words: &lexer.tokens,
        rows: &lexer.rows,
        illegal: &lexer.illegal,
        end,
        at: 0,
        notes: vec![],
        voids,
        names,
        broken: vec![],
        function: None,
        loops: 0,
        compared: false,
        start: 0,
        resumed: *resumed,
        code: 0,
        stack,
        exhausted: false,
    };
    let mut list = p.list();
    // A closing brace that nothing opened, or an end within the last line.
    while p.at != p.words.len() && !p.exhausted {
        p.recover();
        list.extend(p.list());
    }
    // The end of the line is a token too. An error that nothing but this end
    // follows is over with it.
    let count = p.words.len() as isize;
    *resumed = p
        .resumed
        .filter(|at| *at < count)
        .map(|at| at - count - 1)
        .filter(|at| *at > -3);
    list.append(&mut p.broken);
    (p.notes, (!p.exhausted).then_some(list))
}
const KEYWORDS: [&str; 18] = [
    "auto", "break", "continue", "define", "else", "for", "halt", "if", "length", "limits",
    "print", "quit", "random", "read", "return", "sqrt", "void", "warranty",
];
fn keyword(s: &str) -> bool {
    KEYWORDS.contains(&s) || s == "while"
}
impl<'a> Parser<'a> {
    fn peek(&self) -> &'a str {
        self.words.get(self.at).unwrap_or_default()
    }
    /// The line of the next token.
    fn row(&self) -> usize {
        self.rows.get(self.at).copied().unwrap_or(self.end)
    }
    fn fail<T>(&self) -> Result<T> {
        Err(Unexpected)
    }
    /// Fail for good when there is no room for another level.
    fn room(&mut self) -> Result<()> {
        if !self.stack.full() {
            return Ok(());
        }
        self.mistake("memory exhausted");
        self.exhausted = true;
        self.fail()
    }
    /// Report a syntax error, unless fewer than three tokens followed the last
    /// one, and go on at the next token that can begin a statement.
    fn recover(&mut self) {
        let at = self.at as isize;
        if self.resumed.is_none_or(|resumed| at >= resumed + 3) {
            self.mistake("syntax error");
        } else if self.resumed == Some(at) {
            self.at += 1;
        }
        while self.words.get(self.at).is_some_and(|s| {
            matches!(s, "" | "define" | "auto" | "else" | "void")
                || !s.starts_with(|c: char| c.is_ascii_alphanumeric() || "{(-!.\"".contains(c))
                    && s != "++"
                || s == "!="
        }) {
            self.at += 1;
        }
        self.at = self.at.min(self.words.len());
        self.resumed = Some(self.at as isize);
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.peek() == s {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn need(&mut self, s: &str) -> Result<()> {
        if self.eat(s) {
            Ok(())
        } else {
            self.fail()
        }
    }
    fn note_at(&mut self, row: usize, extension: bool, message: impl Into<String>) {
        self.notes.push(Note {
            row,
            at: self.at,
            message: message.into(),
            extension,
        })
    }
    fn extension(&mut self, message: impl Into<String>) {
        self.note_at(self.row(), true, message)
    }
    fn mistake(&mut self, message: impl Into<String>) {
        self.note_at(self.row(), false, message)
    }
    /// Whether the expression has no value.
    fn void(&self, e: &Expr) -> bool {
        matches!(e, Expr::Call(s, _) if self.voids.get(s) == Some(&true))
    }
    /// Report `message` when the expression has no value.
    fn value(&mut self, e: &Expr, message: impl Into<String>) {
        if self.void(e) {
            self.mistake(message)
        }
    }
    fn long_name(&mut self, name: &str) {
        if name.len() > 1 && !matches!(name, "ibase" | "obase" | "scale" | "last") {
            self.extension(format!("multiple letter name - {name}"))
        }
    }
    fn name(&mut self) -> Result<&'a str> {
        let s = self.peek();
        if !s.starts_with(|c: char| c.is_ascii_lowercase())
            || keyword(s)
            || matches!(s, "ibase" | "obase" | "scale" | "last")
        {
            return self.fail();
        }
        self.at += 1;
        Ok(s)
    }
    fn argument(&mut self) -> Result<Expr> {
        let next = |n| self.words.get(self.at + n);
        if next(1) == Some("[")
            && next(2) == Some("]")
            && self.peek().starts_with(|c: char| c.is_ascii_lowercase())
        {
            let name = self.name()?;
            self.at += 2;
            self.long_name(name);
            return Ok(Expr::Array(self.names.number(name)));
        }
        let e = self.expr(1)?;
        if std::mem::take(&mut self.compared) {
            self.extension("comparison in argument");
        }
        self.value(&e, "void argument");
        Ok(e)
    }
    fn word(&mut self, s: &'a str) -> Result<Expr> {
        let row = self.row();
        self.at += 1;
        if self.peek() == "(" && (matches!(s, "length" | "scale" | "sqrt") || !keyword(s)) {
            if matches!(s, "ibase" | "obase" | "last") {
                return self.fail();
            }
            self.at += 1;
            if matches!(s, "length" | "scale" | "sqrt") {
                let e = self.expr(1)?;
                self.compared = false;
                self.value(&e, format!("void expression in {s}()"));
                self.need(")")?;
                return Ok(Expr::Call(self.names.number(s), vec![e]));
            }
            self.long_name(s);
            let mut args = vec![];
            if !self.eat(")") {
                loop {
                    args.push(self.argument()?);
                    if !self.eat(",") {
                        break;
                    }
                }
                self.need(")")?
            }
            return Ok(Expr::Call(self.names.number(s), args));
        }
        if matches!(s, "read" | "random") {
            self.need("(")?;
            self.need(")")?;
            self.note_at(row, true, format!("{s} function"));
            return Ok(Expr::Call(self.names.number(s), vec![]));
        }
        if matches!(s, "length" | "sqrt") {
            return self.fail();
        }
        if keyword(s) {
            self.at -= 1;
            return self.fail();
        }
        if s == "last" {
            self.note_at(row, true, "Last variable");
        } else if self.peek() == "[" {
            self.at += 1;
            let i = self.expr(1)?;
            self.value(&i, "void expression as subscript");
            self.need("]")?;
            let row = self.rows[self.at - 1];
            if std::mem::take(&mut self.compared) {
                self.note_at(row, true, "comparison in subscript");
            }
            if s.len() > 1 {
                self.note_at(row, true, format!("multiple letter name - {s}"));
            }
            return Ok(Expr::Index(self.names.number(s), Box::new(i)));
        } else {
            self.long_name(s);
        }
        Ok(Expr::Var(self.names.number(s)))
    }
    /// Parse an expression, and leave in `compared` whether it is a comparison.
    fn expr(&mut self, min: u8) -> Result<Expr> {
        self.room()?;
        self.compared = false;
        let first = self.peek();
        let mut x = match first {
            "(" => {
                self.at += 1;
                let e = self.expr(1)?;
                self.value(&e, "void expression in parenthesis");
                self.need(")")?;
                Expr::Group(Box::new(e))
            }
            "-" => {
                self.at += 1;
                let e = self.expr(9)?;
                let row = self.rows[self.at - 1];
                if self.void(&e) {
                    self.note_at(row, false, "void expression with unary -");
                }
                Expr::Negative(Box::new(e))
            }
            "!" => {
                self.at += 1;
                let e = self.expr(4)?;
                self.extension("! operator");
                self.value(&e, "void expression with !");
                Expr::Not(Box::new(e))
            }
            "++" | "--" => {
                self.at += 1;
                let start = self.at;
                // A precedence above every operator leaves the operand alone.
                let e = self.expr(u8::MAX)?;
                if !matches!(e, Expr::Var(_) | Expr::Index(..)) {
                    self.at = start;
                    return self.fail();
                }
                let up = first == "++";
                Expr::Count(Box::new(e), Count { up, post: false })
            }
            "." => {
                self.extension("Last variable");
                self.at += 1;
                Expr::Var(Name::LAST)
            }
            s if s.starts_with(|c: char| c.is_ascii_lowercase()) => self.word(s)?,
            s if s.starts_with(|c: char| {
                c == '.' || c.is_ascii_digit() || c.is_ascii_uppercase()
            }) =>
            {
                self.at += 1;
                Expr::Literal(s.into(), constant_size(s), RefCell::default())
            }
            _ => return self.fail(),
        };
        loop {
            let op = self.peek();
            let Some((kind, p)) = operator(op) else {
                break;
            };
            // An assignment binds to the adjacent lvalue even inside a sum.
            let lvalue = matches!(x, Expr::Var(_) | Expr::Index(..));
            if min == u8::MAX || p < min && !(p == 5 && lvalue) {
                break;
            }
            if matches!(p, 5 | 10) && !lvalue {
                return self.fail();
            }
            if p < 3 {
                self.extension(format!("{op} operator"));
            }
            self.at += 1;
            if let Operator::Count(up) = kind {
                x = Expr::Count(Box::new(x), Count { up, post: true });
                continue;
            }
            let left = self.compared;
            let y = self.expr(if p == 5 || p == 8 { p } else { p + 1 })?;
            if p == 5 {
                self.value(&y, "Assignment of a void expression");
            } else {
                let what = if p == 4 { "comparison" } else { op };
                let count = self.notes.len();
                for side in [&x, &y] {
                    if self.notes.len() == count && self.void(side) {
                        self.mistake(format!("void expression with {what}"));
                    }
                }
            }
            self.compared = p == 4 || p != 5 && (left || self.compared);
            x = match (kind, x) {
                (Operator::Assign(op), x) => Expr::Assign(op, Box::new(x), Box::new(y)),
                (Operator::Binary(op), Expr::Chain(first, mut rest)) => {
                    rest.push((op, y));
                    Expr::Chain(first, rest)
                }
                (Operator::Binary(op), x) => Expr::Chain(Box::new(x), vec![(op, y)]),
                (Operator::Count(_), _) => unreachable!(),
            }
        }
        Ok(x)
    }
    fn list(&mut self) -> Vec<Step> {
        let mut list = vec![];
        while !matches!(self.peek(), "" | "}") {
            if self.eat(";") || self.eat("\n") {
                continue;
            }
            let function = self.function;
            match self.step() {
                Ok(step) => {
                    // Nothing need separate a definition from what follows it.
                    let define = matches!(step.stmt, Stmt::Define(..));
                    if define {
                        self.start = self.at;
                    }
                    list.push(step);
                    if define || matches!(self.peek(), "" | "}" | ";" | "\n") {
                        continue;
                    }
                }
                Err(Unexpected) => self.function = function,
            }
            if self.exhausted {
                break;
            }
            self.recover();
        }
        list
    }
    fn params(&mut self) -> Result<Vec<Param>> {
        let mut params: Vec<Param> = vec![];
        loop {
            let reference = self.eat("*");
            let name = self.name()?;
            let array = self.eat("[");
            if array {
                self.need("]")?
            }
            if reference {
                if !array {
                    return self.fail();
                }
                self.extension("Call by variable arrays");
            }
            self.long_name(name);
            params.push(Param {
                name: self.names.number(name),
                array,
                reference,
            });
            if !self.eat(",") {
                break;
            }
        }
        Ok(params)
    }
    fn unique(&mut self, list: &[Param], others: &[Param], message: &str) {
        let same = |a: &Param, b: &Param| a.name == b.name && a.array == b.array;
        if list
            .iter()
            .enumerate()
            .any(|(i, p)| others.iter().chain(&list[..i]).any(|q| same(p, q)))
        {
            self.mistake(message)
        }
    }
    /// A clause of a for statement: the expression and its code's offset.
    fn clause(&mut self, end: &str, which: &str) -> Result<At> {
        let at = self.code;
        if self.peek() == end {
            self.extension("Missing expression in for statement");
            self.at += 1;
            return Ok(None);
        }
        let e = self.expr(1)?;
        self.value(&e, format!("{which} expression is void"));
        if self.compared && which != "second" {
            self.extension(format!("Comparison in {which} for expression"));
        }
        self.need(end)?;
        self.code += size(&e);
        Ok(Some((at, e)))
    }
    fn condition(&mut self) -> Result<Expr> {
        self.need("(")?;
        let cond = self.expr(1)?;
        self.value(&cond, "void expression");
        self.need(")")?;
        self.code += size(&cond);
        Ok(cond)
    }
    /// The statement that a header controls, on the same line or the next.
    fn body(&mut self) -> Result<Box<Step>> {
        self.eat("\n");
        Ok(Box::new(self.step()?))
    }
    fn step(&mut self) -> Result<Step> {
        self.room()?;
        let at = self.code;
        Ok(Step {
            at,
            stmt: self.stmt()?,
        })
    }
    fn define(&mut self) -> Result<Stmt> {
        if self.at != self.start + 1 {
            self.at -= 1;
            return self.fail();
        }
        let notes = self.notes.len();
        let void = self.eat("void");
        if void {
            self.extension("void functions");
        }
        let name = self.name()?;
        self.need("(")?;
        let params = if self.peek() == ")" {
            vec![]
        } else {
            self.params()?
        };
        self.need(")")?;
        self.unique(&params, &[], "duplicate parameter names");
        if self.peek() == "\n" {
            self.extension("newline not allowed");
            self.at += 1;
        }
        self.need("{")?;
        if self.peek() != "\n" {
            self.extension("End of line required");
        } else {
            self.at += 1;
            while self.peek() == "\n" {
                self.extension("Too many end of lines");
                self.at += 1;
            }
        }
        self.long_name(name);
        if params.iter().any(|p| p.reference) {
            self.extension("Variable array parameter");
        }
        let mut locals = vec![];
        if self.eat("auto") {
            locals = self.params()?;
            if !self.eat(";") {
                self.need("\n")?;
            }
            self.unique(&locals, &[], "duplicate auto variable names");
            for p in &params {
                self.unique(
                    std::slice::from_ref(p),
                    &locals,
                    "variable in both parameter and auto lists",
                );
            }
        }
        let name = self.names.number(name);
        self.voids.insert(name, void);
        let first = self.at;
        // The end of the automatic variables ends the header. Without them only
        // the first word of the body does.
        let start = first + usize::from(locals.is_empty());
        let header = Part {
            notes: notes..self.notes.len(),
            broken: self.illegal.iter().any(|&(.., at)| at < start),
        };
        self.function = Some(void);
        let outer = std::mem::take(&mut self.code);
        let body = self.list();
        let ends = self.eat("}");
        self.code = outer;
        self.function = None;
        let inside = start..self.at;
        let rest = Part {
            notes: header.notes.end..self.notes.len(),
            broken: !ends || self.illegal.iter().any(|(.., at)| inside.contains(at)),
        };
        let function = Rc::new(Function {
            params,
            locals,
            body,
        });
        let stmt = Stmt::Define(name, function, [header, rest]);
        if ends {
            return Ok(stmt);
        }
        self.broken.push(Step { at: 0, stmt });
        self.fail()
    }
    fn stmt(&mut self) -> Result<Stmt> {
        let word = self.peek();
        let row = self.row();
        if let Some(text) = word.strip_prefix('"') {
            self.at += 1;
            self.code += size(&Expr::Text(text.into()));
            return Ok(Stmt::Text(text.into()));
        }
        if !matches!(
            word,
            "{" | "define"
                | "if"
                | "while"
                | "for"
                | "print"
                | "return"
                | "break"
                | "continue"
                | "halt"
                | "quit"
                | "limits"
                | "warranty"
        ) {
            let e = self.expr(1)?;
            if self.compared {
                self.extension("comparison in expression");
            }
            self.code += size(&e) + 1;
            let shown = !self.void(&e) && !assigns(&e);
            return Ok(Stmt::Eval(e, shown));
        }
        self.at += 1;
        Ok(match word {
            "{" => {
                let v = self.list();
                self.need("}")?;
                Stmt::Block(v)
            }
            "define" => self.define()?,
            "if" => {
                let cond = self.condition()?;
                self.code += 3;
                let body = self.body()?;
                let mut other = None;
                if self.peek() == "else" {
                    self.extension("else clause in if statement");
                    self.at += 1;
                    self.code += 3;
                    other = Some(self.body()?);
                }
                Stmt::If(cond, body, other)
            }
            "while" => {
                let at = self.code;
                self.loops += 1;
                let cond = self.condition()?;
                self.code += 3;
                let body = self.body()?;
                self.loops -= 1;
                self.code += 3;
                Stmt::Loop(None, Some((at, cond)), None, body)
            }
            "for" => {
                self.loops += 1;
                self.need("(")?;
                let first = self.clause(";", "first")?.map(|(_, e)| e);
                self.code += usize::from(first.is_some());
                let cond = self.clause(";", "second")?;
                // A missing condition is the constant 1.
                self.code += 6 + usize::from(cond.is_none());
                let step = self.clause(")", "third")?;
                self.code += 3 + usize::from(step.is_some());
                let body = self.body()?;
                self.loops -= 1;
                self.code += 3;
                Stmt::Loop(first, cond, step, body)
            }
            "print" => {
                self.note_at(row, true, "print statement");
                let mut v = vec![];
                loop {
                    if let Some(text) = self.peek().strip_prefix('"') {
                        self.at += 1;
                        let text = Expr::Text(text.into());
                        self.code += size(&text);
                        v.push(text);
                    } else {
                        let e = self.expr(1)?;
                        self.value(&e, "void expression in print");
                        self.code += size(&e) + 1;
                        v.push(e);
                    }
                    if !self.eat(",") {
                        break;
                    }
                }
                Stmt::Print(v)
            }
            "return" => {
                let mut value = None;
                self.code += 2;
                if !matches!(self.peek(), "" | ";" | "}" | "\n") {
                    let bare = self.peek() != "(";
                    let e = self.expr(1)?;
                    if self.compared {
                        self.extension("comparison in return expression");
                    }
                    if bare {
                        self.extension("return expression requires parenthesis");
                    }
                    self.value(&e, "return requires non-void expression");
                    if self.function == Some(true) {
                        self.mistake("Return expression in a void function.");
                    }
                    self.code += size(&e) - 1;
                    value = Some(e);
                }
                if self.function.is_none() {
                    self.mistake("Return outside of a function.");
                }
                Stmt::Return(value)
            }
            _ => {
                match word {
                    "break" => {
                        self.code += 3;
                        if self.loops == 0 {
                            self.note_at(row, false, "Break outside a for/while");
                        }
                    }
                    "continue" => {
                        self.code += 3;
                        self.note_at(row, true, "Continue statement");
                        if self.loops == 0 {
                            self.note_at(row, false, "Continue outside a for");
                        }
                    }
                    "halt" => self.code += 1,
                    _ => (),
                }
                Stmt::Command(word.into())
            }
        })
    }
}
