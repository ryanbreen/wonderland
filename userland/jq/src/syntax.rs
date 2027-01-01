//! From the text of a program to its tree.
use crate::number;
use crate::operate::told;
use crate::read;
use crate::value::Value;

/// A mistake in a program, with the place that it is told for: the line, and how far the token
/// is from its start.
pub struct Mistake {
    pub message: String,
    pub at: Option<(usize, usize)>,
}
type Result<T> = std::result::Result<T, Vec<Mistake>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Operator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Equal,
    Unequal,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

/// What an update does with the value at each path.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    /// `=`
    Set,
    /// `|=`
    Through,
    Calculate(Operator),
    /// `//=`
    Default,
}

pub enum Ast {
    Identity,
    /// `..`
    Descend,
    Literal(Value),
    Format(String),
    /// A string with expressions in it, and the format for those.
    Text(Option<String>, Vec<Piece>),
    Index(Box<Ast>, Box<Ast>),
    Slice(Box<Ast>, Option<Box<Ast>>, Option<Box<Ast>>),
    Iterate(Box<Ast>),
    Try(Box<Ast>, Option<Box<Ast>>),
    Array(Option<Box<Ast>>),
    Object(Vec<(Ast, Member)>),
    Negate(Box<Ast>),
    Pipe(Box<Ast>, Box<Ast>),
    Comma(Box<Ast>, Box<Ast>),
    Alternative(Box<Ast>, Box<Ast>),
    And(Box<Ast>, Box<Ast>),
    Or(Box<Ast>, Box<Ast>),
    Binary(Operator, Box<Ast>, Box<Ast>),
    Update(Change, Box<Ast>, Box<Ast>),
    If(Box<Ast>, Box<Ast>, Option<Box<Ast>>),
    Reduce(Box<Ast>, Vec<Pattern>, Box<[Ast; 2]>),
    Foreach(Box<Ast>, Vec<Pattern>, Box<[Ast; 2]>, Option<Box<Ast>>),
    As(Box<Ast>, Vec<Pattern>, Box<Ast>),
    Label(String, Box<Ast>),
    Break(String, usize),
    Call(String, Vec<Ast>, usize),
    Variable(String, usize),
    Define(Box<Definition>, Box<Ast>),
}
pub enum Piece {
    Text(String),
    Value(Ast),
}
/// The value of a member of an object.
pub enum Member {
    Value(Ast),
    /// `{a}` is `{a: .a}`.
    Same,
}
pub struct Definition {
    pub name: String,
    /// The names, and whether each is a value: `$name`.
    pub parameters: Vec<(String, bool)>,
    pub body: Ast,
}
pub enum Pattern {
    Variable(String),
    Array(Vec<Pattern>),
    /// Each name, the variable that gets its value, and the pattern for it.
    Object(Vec<(Ast, Option<String>, Option<Pattern>)>),
}
pub struct Import {
    pub path: String,
    /// The name before `::`. An `include` has none.
    pub name: Option<String>,
    /// Whether it is data: `as $name`.
    pub data: bool,
    pub about: Option<Value>,
}
pub struct Program {
    /// What `module` says.
    pub about: Option<Value>,
    pub imports: Vec<Import>,
    pub definitions: Vec<Definition>,
    pub body: Option<Ast>,
}

#[derive(Clone, PartialEq)]
enum Token {
    End,
    Mark(&'static str),
    Word(&'static str),
    Name(String),
    Field(String),
    Variable(String),
    Format(String),
    Number(Value),
    Quote,
    Text(String),
    Open,
    Close,
    Unquote,
    Bad,
}
const WORDS: [&str; 20] = [
    "as", "import", "include", "module", "def", "if", "then", "else", "elif", "end", "and", "or",
    "not", "reduce", "foreach", "try", "catch", "label", "break", "__loc__",
];
/// The longest ones come first.
const MARKS: [&str; 34] = [
    "?//=", "?//", "//=", "|=", "+=", "-=", "*=", "/=", "%=", "==", "!=", "<=", ">=", "//", "..",
    "?", "|", ",", "=", "+", "-", "*", "/", "%", "<", ">", "[", "]", "{", "}", "(", ")", ":", ";",
];

struct Lexeme {
    token: Token,
    at: usize,
}

fn lex(text: &str) -> Vec<Lexeme> {
    let bytes = text.as_bytes();
    let mut out: Vec<Lexeme> = Vec::new();
    // What closes the brackets around this place. A quote is a string, and an i is an
    // expression in one.
    let mut around: Vec<u8> = Vec::new();
    let mut at = 0;
    // Where the last token starts, or blanks or a comment behind it.
    let mut last = 0;
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let name = |from: usize| {
        let starts = |at: usize| bytes.get(at).is_some_and(|b| is_name(*b) && !b.is_ascii_digit());
        let mut end = from;
        while starts(end) {
            end += bytes[end..].iter().take_while(|byte| is_name(**byte)).count();
            if !text[end..].starts_with("::") || !starts(end + 2) {
                return end;
            }
            end += 2;
        }
        end
    };
    let plain = |from: usize| match bytes.get(from) {
        Some(first) if !first.is_ascii_digit() => {
            from + bytes[from..].iter().take_while(|byte| is_name(**byte)).count()
        }
        _ => from,
    };
    while at < bytes.len() {
        let start = at;
        let byte = bytes[at];
        let token = if around.last() == Some(&b'"') {
            match byte {
                b'"' => {
                    around.pop();
                    at += 1;
                    Token::Unquote
                }
                b'\\' if bytes.get(at + 1) == Some(&b'(') => {
                    around.push(b'i');
                    at += 2;
                    Token::Open
                }
                b'\\' => {
                    while bytes.get(at) == Some(&b'\\') && bytes.get(at + 1) != Some(&b'(') {
                        let mut escape = text[at..].char_indices().skip(1);
                        let digits = match escape.next() {
                            Some((_, 'u')) => {
                                let digits = bytes[at + 2..].iter().take(4);
                                digits.take_while(|byte| byte.is_ascii_hexdigit()).count()
                            }
                            _ => 0,
                        };
                        at += escape.next().map_or(text.len() - at, |(next, _)| next) + digits;
                    }
                    Token::Text(text[start..at].into())
                }
                _ => {
                    let end = bytes[at..].iter().position(|byte| matches!(byte, b'"' | b'\\'));
                    at = end.map_or(bytes.len(), |end| at + end);
                    Token::Text(text[start..at].into())
                }
            }
        } else if byte.is_ascii_whitespace() {
            last = at;
            at += bytes[at..].iter().take_while(|byte| byte.is_ascii_whitespace()).count();
            continue;
        } else if byte == b'#' {
            let end = bytes[at..].iter().position(|byte| *byte == b'\n');
            last = at;
            at = end.map_or(bytes.len(), |end| at + end);
            continue;
        } else if byte == b'"' {
            around.push(b'"');
            at += 1;
            Token::Quote
        } else if byte.is_ascii_digit()
            || byte == b'.' && bytes.get(at + 1).is_some_and(u8::is_ascii_digit)
        {
            let digits = |at: usize| bytes[at..].iter().take_while(|b| b.is_ascii_digit()).count();
            at += digits(at);
            if bytes.get(at) == Some(&b'.') {
                at += 1 + digits(at + 1);
            }
            if matches!(bytes.get(at), Some(b'e' | b'E')) {
                let sign = usize::from(matches!(bytes.get(at + 1), Some(b'+' | b'-')));
                let power = digits(at + 1 + sign);
                at += if power > 0 { 1 + sign + power } else { 0 };
            }
            number::canonical(&bytes[start..at]).map_or(Token::Bad, Token::Number)
        } else if byte == b'.' && plain(at + 1) > at + 1 {
            at = plain(at + 1);
            Token::Field(text[start + 1..at].into())
        } else if byte == b'$' && name(at + 1) > at + 1 {
            at = name(at + 1);
            Token::Variable(text[start + 1..at].into())
        } else if byte == b'@' && bytes.get(at + 1).is_some_and(|byte| is_name(*byte)) {
            at += 1;
            at += bytes[at..].iter().take_while(|byte| is_name(**byte)).count();
            Token::Format(text[start + 1..at].into())
        } else if name(at) > at {
            at = name(at);
            match WORDS.into_iter().find(|word| *word == &text[start..at]) {
                Some(word) if word != "not" => Token::Word(word),
                _ => Token::Name(text[start..at].into()),
            }
        } else if let Some(mark) = MARKS.into_iter().find(|mark| text[at..].starts_with(mark)) {
            let mark = if mark == "?//=" { "?//" } else { mark };
            at += mark.len();
            match mark {
                "(" => around.push(b')'),
                "[" => around.push(b']'),
                "{" => around.push(b'}'),
                _ => {}
            }
            match (mark, around.last()) {
                (")", Some(b'i')) => {
                    around.pop();
                    Token::Close
                }
                (")" | "]" | "}", last) if last != Some(&mark.as_bytes()[0]) => Token::Bad,
                (")" | "]" | "}", _) => {
                    around.pop();
                    Token::Mark(mark)
                }
                _ => Token::Mark(mark),
            }
        } else if byte == b'.' || byte == b'$' {
            at += 1;
            Token::Mark(if byte == b'.' { "." } else { "$" })
        } else {
            at += text[at..].chars().next().map_or(1, char::len_utf8);
            Token::Bad
        };
        last = start;
        out.push(Lexeme { token, at: start });
    }
    out.push(Lexeme { token: Token::End, at: last });
    out
}

/// How a token is called in a message.
fn called(token: &Token) -> String {
    match token {
        Token::End => "end of file".into(),
        Token::Mark(mark) if mark.len() == 1 => format!("'{mark}'"),
        Token::Mark(mark) => (*mark).into(),
        Token::Word(word) => (*word).into(),
        Token::Name(_) => "IDENT".into(),
        Token::Field(_) => "FIELD".into(),
        Token::Variable(name) if name == "__loc__" => "$__loc__".into(),
        Token::Variable(_) => "BINDING".into(),
        Token::Format(_) => "FORMAT".into(),
        Token::Number(_) => "LITERAL".into(),
        Token::Quote => "QQSTRING_START".into(),
        Token::Text(_) => "QQSTRING_TEXT".into(),
        Token::Open => "QQSTRING_INTERP_START".into(),
        Token::Close => "QQSTRING_INTERP_END".into(),
        Token::Unquote => "QQSTRING_END".into(),
        Token::Bad => "INVALID_CHARACTER".into(),
    }
}

/// The line of a place, and how far it is from its start.
pub fn place(text: &str, at: usize) -> (usize, usize) {
    let before = &text[..at.min(text.len())];
    let start = before.rfind('\n').map_or(0, |newline| newline + 1);
    (before.matches('\n').count() + 1, at - start)
}

pub struct Parser<'a> {
    text: &'a str,
    /// What the text is called in messages.
    file: &'a str,
    tokens: Vec<Lexeme>,
    at: usize,
    /// How deeply this is nested.
    depth: usize,
}

/// What an operator can be next to: how tightly it binds, and whether the same can follow on
/// its left and on its right.
fn binding(token: &Token) -> Option<(u8, u8, u8)> {
    let Token::Mark(mark) = token else {
        return match token {
            Token::Word("or") => Some((5, 5, 6)),
            Token::Word("and") => Some((6, 6, 7)),
            _ => None,
        };
    };
    Some(match *mark {
        "|" => (1, 2, 1),
        "," => (2, 2, 3),
        "//" => (3, 4, 3),
        "=" | "|=" | "+=" | "-=" | "*=" | "/=" | "%=" | "//=" => (4, 5, 5),
        "==" | "!=" | "<" | "<=" | ">" | ">=" => (7, 8, 8),
        "+" | "-" => (8, 8, 9),
        "*" | "/" | "%" => (9, 9, 10),
        _ => return None,
    })
}
/// More than this many brackets in brackets are no program that anybody wrote.
const DEEPEST: usize = 10_000;

impl<'a> Parser<'a> {
    pub fn new(text: &'a str, file: &'a str) -> Self {
        Self { text, file, tokens: lex(text), at: 0, depth: 0 }
    }
    /// The line of a place in the text, and how far it is from its start.
    fn place(&self, at: usize) -> (usize, usize) {
        place(self.text, at)
    }
    fn peek(&self) -> &Token {
        &self.tokens[self.at].token
    }
    fn after(&self) -> &Token {
        &self.tokens[(self.at + 1).min(self.tokens.len() - 1)].token
    }
    fn here(&self) -> usize {
        self.tokens[self.at].at
    }
    fn next(&mut self) -> Token {
        let token = std::mem::replace(&mut self.tokens[self.at].token, Token::End);
        if self.at + 1 < self.tokens.len() {
            self.at += 1;
        }
        token
    }
    fn is(&self, mark: &str) -> bool {
        matches!(self.peek(), Token::Mark(this) if *this == mark)
    }
    fn eat(&mut self, mark: &str) -> bool {
        let is = self.is(mark);
        if is {
            self.next();
        }
        is
    }
    fn eat_word(&mut self, word: &str) -> bool {
        let is = matches!(self.peek(), Token::Word(this) if *this == word);
        if is {
            self.next();
        }
        is
    }
    fn mistake<T>(&self, message: impl Into<String>, at: usize) -> Result<T> {
        Err(vec![Mistake { message: message.into(), at: Some(self.place(at)) }])
    }
    fn unexpected<T>(&self, expected: &str) -> Result<T> {
        let mut message = format!("syntax error, unexpected {}", called(self.peek()));
        if !expected.is_empty() {
            message.push_str(", expecting ");
            message.push_str(expected);
        }
        message.push_str(" (Unix shell quoting issues?)");
        self.mistake(message, self.here())
    }
    fn expect(&mut self, mark: &str, expected: &str) -> Result<()> {
        if self.eat(mark) {
            return Ok(());
        }
        self.unexpected(expected)
    }
    /// Add a second message to a mistake in what begins at a place. Only the innermost one has
    /// something to say.
    fn also<T>(&self, result: Result<T>, message: &str, at: usize) -> Result<T> {
        let (line, _) = self.place(at);
        result.map_err(|mut mistakes| {
            if mistakes.len() == 1 && mistakes[0].message.starts_with("syntax") {
                mistakes.push(Mistake { message: message.into(), at: Some((line, 0)) });
            }
            mistakes
        })
    }

    pub fn program(mut self) -> Result<Program> {
        let mut program =
            Program { about: None, imports: Vec::new(), definitions: Vec::new(), body: None };
        if self.eat_word("module") {
            program.about = Some(self.about()?);
            self.expect(";", "")?;
        }
        loop {
            let include = matches!(self.peek(), Token::Word("include"));
            if !include && !matches!(self.peek(), Token::Word("import")) {
                break;
            }
            self.next();
            if !matches!(self.peek(), Token::Quote | Token::Format(_)) {
                return self.unexpected("FORMAT or QQSTRING_START");
            }
            let start = self.here();
            let Ast::Literal(path) = self.string()? else {
                return self.mistake("Import path must be constant", start);
            };
            let mut data = false;
            let mut name = None;
            if !include {
                if !self.eat_word("as") {
                    return self.unexpected("as");
                }
                match self.next() {
                    Token::Name(word) => name = Some(word),
                    Token::Variable(word) => (name, data) = (Some(word), true),
                    token => {
                        self.at -= usize::from(token != Token::End);
                        self.tokens[self.at].token = token;
                        return self.unexpected("IDENT or BINDING");
                    }
                }
            }
            let about = if self.is(";") { None } else { Some(self.about()?) };
            self.expect(";", "")?;
            let path = path.text().unwrap_or_default().into();
            program.imports.push(Import { path, name, data, about });
        }
        while matches!(self.peek(), Token::Word("def")) {
            program.definitions.push(self.definition()?);
        }
        if *self.peek() != Token::End {
            if !self.starts() {
                return self.unexpected("end of file");
            }
            program.body = Some(self.expression(1)?);
            if *self.peek() != Token::End {
                return self.unexpected("end of file");
            }
        }
        Ok(program)
    }

    /// The constant object that says something about a module.
    fn about(&mut self) -> Result<Value> {
        let (line, _) = self.place(self.here());
        let tree = self.term()?;
        let message = match constant(&tree) {
            Some(Value::Object(object)) => return Ok(Value::Object(object)),
            Some(_) => "Module metadata must be an object",
            None => "Module metadata must be constant",
        };
        Err(vec![Mistake { message: message.into(), at: Some((line, 0)) }])
    }

    fn definition(&mut self) -> Result<Definition> {
        self.next();
        let name = match self.peek() {
            Token::Name(_) => match self.next() {
                Token::Name(name) => name,
                _ => String::new(),
            },
            Token::Word(word) => {
                let name = (*word).to_string();
                self.next();
                name
            }
            _ => return self.unexpected("IDENT"),
        };
        let mut parameters = Vec::new();
        if self.eat("(") {
            loop {
                match self.peek() {
                    Token::Name(name) => parameters.push((name.clone(), false)),
                    Token::Variable(name) => parameters.push((name.clone(), true)),
                    Token::Word(word) => parameters.push(((*word).into(), false)),
                    _ => return self.unexpected("IDENT or BINDING"),
                }
                self.next();
                if !self.eat(";") {
                    break;
                }
            }
            self.expect(")", "';' or ')'")?;
            self.expect(":", "':'")?;
        } else {
            self.expect(":", "'(' or ':'")?;
        }
        while matches!(self.peek(), Token::Word("def")) {
            let inner = self.definition()?;
            let rest = self.definition_body()?;
            self.expect(";", "")?;
            let body = Ast::Define(inner.into(), rest.into());
            return Ok(Definition { name, parameters, body });
        }
        let body = self.definition_body()?;
        self.expect(";", "")?;
        Ok(Definition { name, parameters, body })
    }
    fn definition_body(&mut self) -> Result<Ast> {
        self.expression(1)
    }

    /// Whether an expression can begin here.
    fn starts(&self) -> bool {
        match self.peek() {
            Token::Mark(mark) => matches!(*mark, "." | ".." | "-" | "(" | "[" | "{" | "$"),
            Token::Word(word) => !matches!(
                *word,
                "as" | "then" | "else" | "elif" | "end" | "and" | "or" | "catch" | "import"
                    | "include" | "module"
            ),
            Token::Quote | Token::Name(_) | Token::Field(_) | Token::Variable(_) => true,
            Token::Format(_) | Token::Number(_) => true,
            _ => false,
        }
    }

    /// An expression of operators that bind at least so tightly.
    fn expression(&mut self, least: u8) -> Result<Ast> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return self.mistake("the program is nested too deeply", self.here());
        }
        let mut left = self.prefix()?;
        // What an operator that does not go in a row must bind more tightly than.
        let mut most = u8::MAX;
        while let Some((binds, on_left, on_right)) = binding(self.peek()) {
            if binds < least {
                break;
            }
            if binds > most || binds == most && on_left > binds {
                return self.unexpected("");
            }
            let operator = self.next();
            let right = self.expression(on_right)?;
            let (left_tree, right) = (Box::new(left), Box::new(right));
            left = match operator {
                Token::Word("or") => Ast::Or(left_tree, right),
                Token::Word("and") => Ast::And(left_tree, right),
                Token::Mark("|") => Ast::Pipe(left_tree, right),
                Token::Mark(",") => Ast::Comma(left_tree, right),
                Token::Mark("//") => Ast::Alternative(left_tree, right),
                Token::Mark("=") => Ast::Update(Change::Set, left_tree, right),
                Token::Mark("|=") => Ast::Update(Change::Through, left_tree, right),
                Token::Mark("//=") => Ast::Update(Change::Default, left_tree, right),
                Token::Mark("==") => Ast::Binary(Operator::Equal, left_tree, right),
                Token::Mark("!=") => Ast::Binary(Operator::Unequal, left_tree, right),
                Token::Mark("<") => Ast::Binary(Operator::Less, left_tree, right),
                Token::Mark("<=") => Ast::Binary(Operator::LessOrEqual, left_tree, right),
                Token::Mark(">") => Ast::Binary(Operator::Greater, left_tree, right),
                Token::Mark(">=") => Ast::Binary(Operator::GreaterOrEqual, left_tree, right),
                Token::Mark(mark) => {
                    let operator = match mark.as_bytes()[0] {
                        b'+' => Operator::Add,
                        b'-' => Operator::Subtract,
                        b'*' => Operator::Multiply,
                        b'/' => Operator::Divide,
                        _ => Operator::Remainder,
                    };
                    match mark.len() {
                        1 => Ast::Binary(operator, left_tree, right),
                        _ => Ast::Update(Change::Calculate(operator), left_tree, right),
                    }
                }
                _ => Ast::Identity,
            };
            most = binds;
        }
        self.depth -= 1;
        Ok(left)
    }

    /// An expression without an operator between two others, with the question marks after it.
    fn prefix(&mut self) -> Result<Ast> {
        let start = self.here();
        let mut tree = match self.peek() {
            Token::Mark("-") => {
                self.next();
                Ast::Negate(self.expression(9)?.into())
            }
            Token::Word("def") => {
                let definition = self.definition()?;
                Ast::Define(definition.into(), self.expression(1)?.into())
            }
            Token::Word("if") => {
                self.next();
                self.condition(start)?
            }
            Token::Word("try") => {
                self.next();
                let body = self.operand()?;
                let mut handler = None;
                if self.eat_word("catch") {
                    let result = self.operand();
                    let message = "Possibly unterminated 'try' statement";
                    handler = Some(self.also(result, message, start)?.into());
                }
                Ast::Try(body.into(), handler)
            }
            Token::Word("label") => {
                self.next();
                let name = self.variable("BINDING")?;
                self.expect("|", "'|'")?;
                Ast::Label(name, self.expression(1)?.into())
            }
            Token::Word("reduce") => {
                self.next();
                let (source, patterns) = self.source()?;
                let first = self.expression(1)?;
                self.expect(";", "")?;
                let update = self.expression(1)?;
                self.expect(")", "")?;
                Ast::Reduce(source.into(), patterns, Box::new([first, update]))
            }
            Token::Word("foreach") => {
                self.next();
                let (source, patterns) = self.source()?;
                let first = self.expression(1)?;
                self.expect(";", "")?;
                let update = self.expression(1)?;
                let extract = match self.eat(";") {
                    true => Some(self.expression(1)?.into()),
                    false => None,
                };
                self.expect(")", "")?;
                Ast::Foreach(source.into(), patterns, Box::new([first, update]), extract)
            }
            _ => {
                let term = self.term()?;
                if matches!(self.peek(), Token::Word("as")) {
                    self.next();
                    let patterns = self.patterns()?;
                    self.expect("|", "'|'")?;
                    let body = self.expression(1)?;
                    return Ok(Ast::As(term.into(), patterns, body.into()));
                }
                term
            }
        };
        while self.eat("?") {
            tree = Ast::Try(tree.into(), None);
        }
        Ok(tree)
    }
    /// What `try` and `catch` take.
    fn operand(&mut self) -> Result<Ast> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return self.mistake("the program is nested too deeply", self.here());
        }
        let tree = self.prefix();
        self.depth -= 1;
        tree
    }
    fn source(&mut self) -> Result<(Ast, Vec<Pattern>)> {
        let source = self.term()?;
        if !self.eat_word("as") {
            return self.unexpected("FIELD or as or '.' or '['");
        }
        let patterns = self.patterns()?;
        self.expect("(", "'('")?;
        Ok((source, patterns))
    }

    /// After `if` or `elif`.
    fn condition(&mut self, start: usize) -> Result<Ast> {
        let condition = self.expression(1)?;
        if !self.eat_word("then") {
            return self.unexpected("");
        }
        let rest = self.branches(start);
        let message = "Possibly unterminated 'if' statement";
        let (then, other) = self.also(rest, message, start)?;
        Ok(Ast::If(condition.into(), then.into(), other.map(Box::new)))
    }
    fn branches(&mut self, start: usize) -> Result<(Ast, Option<Ast>)> {
        let then = self.expression(1)?;
        if self.eat_word("elif") {
            return Ok((then, Some(self.condition(start)?)));
        }
        let mut other = None;
        if self.eat_word("else") {
            other = Some(self.expression(1)?);
        }
        if !self.eat_word("end") {
            return self.unexpected("");
        }
        Ok((then, other))
    }

    fn variable(&mut self, expected: &str) -> Result<String> {
        match self.peek() {
            Token::Variable(name) => {
                let name = name.clone();
                self.next();
                Ok(name)
            }
            _ => self.unexpected(expected),
        }
    }

    fn patterns(&mut self) -> Result<Vec<Pattern>> {
        let mut patterns = vec![self.pattern()?];
        while self.eat("?//") {
            patterns.push(self.pattern()?);
        }
        Ok(patterns)
    }
    fn pattern(&mut self) -> Result<Pattern> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return self.mistake("the program is nested too deeply", self.here());
        }
        let pattern = if self.eat("[") {
            let mut items = vec![self.pattern()?];
            while self.eat(",") {
                items.push(self.pattern()?);
            }
            self.expect("]", "',' or ']'")?;
            Pattern::Array(items)
        } else if self.eat("{") {
            let mut members = Vec::new();
            loop {
                members.push(self.member_pattern()?);
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("}", "',' or '}'")?;
            Pattern::Object(members)
        } else {
            Pattern::Variable(self.variable("BINDING or '[' or '{'")?)
        };
        self.depth -= 1;
        Ok(pattern)
    }
    fn member_pattern(&mut self) -> Result<(Ast, Option<String>, Option<Pattern>)> {
        let mut variable = None;
        let name = match self.peek() {
            Token::Variable(name) => {
                let name = name.clone();
                self.next();
                let key = Ast::Literal(name.as_str().into());
                if !self.eat(":") {
                    return Ok((key, Some(name), None));
                }
                variable = Some(name);
                return Ok((key, variable, Some(self.pattern()?)));
            }
            Token::Name(name) => Ast::Literal(name.as_str().into()),
            Token::Word(word) => Ast::Literal((*word).into()),
            Token::Quote | Token::Format(_) => {
                let name = self.string()?;
                self.expect(":", "':'")?;
                return Ok((name, variable, Some(self.pattern()?)));
            }
            Token::Mark("(") => {
                self.next();
                let name = self.expression(1)?;
                self.expect(")", "")?;
                self.expect(":", "':'")?;
                return Ok((name, variable, Some(self.pattern()?)));
            }
            _ => return self.unexpected(""),
        };
        self.next();
        self.expect(":", "':'")?;
        Ok((name, variable, Some(self.pattern()?)))
    }

    fn term(&mut self) -> Result<Ast> {
        let start = self.here();
        let mut tree = match self.peek() {
            Token::Mark(".") => {
                self.next();
                match self.peek() {
                    Token::Quote | Token::Format(_) => {
                        let name = self.string()?;
                        self.optional(Ast::Index(Ast::Identity.into(), name.into()))
                    }
                    Token::Name(_) | Token::Number(_) | Token::Variable(_) => {
                        let message =
                            "try .[\"field\"] instead of .field for unusually named fields";
                        // It is the token after the one that does not fit where this ends.
                        if matches!(self.after(), Token::End) && !self.is_number() {
                            self.next();
                        }
                        return self.also(self.unexpected(""), message, start);
                    }
                    _ => Ast::Identity,
                }
            }
            Token::Mark("..") => {
                self.next();
                Ast::Descend
            }
            Token::Field(name) => {
                let name = Ast::Literal(name.as_str().into());
                self.next();
                self.optional(Ast::Index(Ast::Identity.into(), name.into()))
            }
            Token::Number(value) => {
                let value = value.clone();
                self.next();
                Ast::Literal(value)
            }
            Token::Quote => self.string()?,
            Token::Format(_) => self.string()?,
            Token::Variable(name) => {
                let name = name.clone();
                self.next();
                if name == "__loc__" {
                    let mut object = crate::object::Object::default();
                    object.insert("file".into(), self.file.into());
                    object.insert("line".into(), self.place(start).0.into());
                    Ast::Literal(object.into())
                } else {
                    Ast::Variable(name, start)
                }
            }
            Token::Mark("$") => {
                self.next();
                return self.unexpected("'$'");
            }
            Token::Mark("(") => {
                self.next();
                let tree = self.expression(1)?;
                self.expect(")", "")?;
                tree
            }
            Token::Mark("[") => {
                self.next();
                let items = match self.is("]") {
                    true => None,
                    false => Some(self.expression(1)?.into()),
                };
                self.expect("]", "")?;
                Ast::Array(items)
            }
            Token::Mark("{") => {
                self.next();
                self.object()?
            }
            Token::Word("break") => {
                self.next();
                match self.variable("BINDING") {
                    Ok(name) => Ast::Break(name, start),
                    result => {
                        let message = "break requires a label to break to";
                        self.also(result, message, start)?;
                        Ast::Identity
                    }
                }
            }
            Token::Name(_) | Token::Word("__loc__") => {
                let name = match self.next() {
                    Token::Name(name) => name,
                    _ => "__loc__".into(),
                };
                let mut arguments = Vec::new();
                if self.eat("(") {
                    loop {
                        arguments.push(self.expression(1)?);
                        if !self.eat(";") {
                            break;
                        }
                    }
                    self.expect(")", "';' or ')'")?;
                }
                Ast::Call(name, arguments, start)
            }
            _ => return self.unexpected(""),
        };
        loop {
            match self.peek() {
                Token::Field(name) => {
                    let name = Ast::Literal(name.as_str().into());
                    self.next();
                    tree = self.optional(Ast::Index(tree.into(), name.into()));
                }
                Token::Mark(".") => {
                    self.next();
                    match self.peek() {
                        Token::Quote | Token::Format(_) => {
                            let name = self.string()?;
                            tree = self.optional(Ast::Index(tree.into(), name.into()));
                        }
                        Token::Mark("[") => {}
                        _ => return self.unexpected("FORMAT or QQSTRING_START or '['"),
                    }
                }
                Token::Mark("[") => {
                    self.next();
                    tree = self.index(tree)?;
                    tree = self.optional(tree);
                }
                _ => return Ok(tree),
            }
        }
    }
    fn is_number(&self) -> bool {
        matches!(self.peek(), Token::Number(_))
    }
    /// With a question mark after an index, an error of that step alone says nothing: those of
    /// what is before it, and of the key, are told. So the step is one of its own.
    fn optional(&mut self, tree: Ast) -> Ast {
        if !self.eat("?") {
            return tree;
        }
        let at = self.here();
        let mut keys = Vec::new();
        let mut held = |key: Ast| match key {
            Ast::Literal(_) | Ast::Variable(..) => key,
            key => {
                // No program can write this name.
                let name = format!("?{}", keys.len());
                keys.push((key, name.clone()));
                Ast::Variable(name, at)
            }
        };
        let own = || Ast::Identity.into();
        let (of, step) = match tree {
            Ast::Iterate(of) => (of, Ast::Iterate(own())),
            Ast::Index(of, key) => (of, Ast::Index(own(), held(*key).into())),
            Ast::Slice(of, from, to) => {
                let from = from.map(|key| held(*key).into());
                let to = to.map(|key| held(*key).into());
                (of, Ast::Slice(own(), from, to))
            }
            other => return Ast::Try(other.into(), None),
        };
        let mut tree = Ast::Try(step.into(), None);
        if !matches!(*of, Ast::Identity) {
            tree = Ast::Pipe(of, tree.into());
        }
        for (key, name) in keys.into_iter().rev() {
            tree = Ast::As(key.into(), vec![Pattern::Variable(name)], tree.into());
        }
        tree
    }
    /// After the bracket of an index.
    fn index(&mut self, of: Ast) -> Result<Ast> {
        if self.eat("]") {
            return Ok(Ast::Iterate(of.into()));
        }
        if self.eat(":") {
            let end = self.expression(1)?;
            self.expect("]", "")?;
            return Ok(Ast::Slice(of.into(), None, Some(end.into())));
        }
        let start = self.expression(1)?;
        if self.eat(":") {
            let end = match self.is("]") {
                true => None,
                false => Some(self.expression(1)?.into()),
            };
            self.expect("]", "")?;
            return Ok(Ast::Slice(of.into(), Some(start.into()), end));
        }
        self.expect("]", "")?;
        Ok(Ast::Index(of.into(), start.into()))
    }

    fn object(&mut self) -> Result<Ast> {
        let mut members = Vec::new();
        while !self.is("}") {
            let from = self.at;
            let member = self.member();
            let member = member.and_then(|member| {
                if self.is("}") || self.is(",") {
                    return Ok(member);
                }
                self.unexpected("'}'")
            });
            match member {
                Ok(member) => members.push(member),
                Err(mistakes) => {
                    // A name that is none has its colon later on.
                    let colon = self.tokens[self.at..].iter();
                    let colon = colon.take_while(|next| {
                        next.token != Token::Mark("}") && next.token != Token::Mark(",")
                    });
                    let is_name = colon.into_iter().any(|next| next.token == Token::Mark(":"));
                    let start = self.place(self.tokens[from].at);
                    let mut mistakes = mistakes;
                    if is_name && mistakes.len() == 1 && mistakes[0].message.starts_with("syntax") {
                        let message = "May need parentheses around object key expression".into();
                        mistakes.push(Mistake { message, at: Some(start) });
                    }
                    return Err(mistakes);
                }
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect("}", "")?;
        Ok(Ast::Object(members))
    }
    fn member(&mut self) -> Result<(Ast, Member)> {
        let start = self.here();
        let name = match self.peek() {
            Token::Variable(name) => {
                let name = name.clone();
                self.next();
                if name == "__loc__" {
                    let mut object = crate::object::Object::default();
                    object.insert("file".into(), self.file.into());
                    object.insert("line".into(), self.place(start).0.into());
                    let value = Ast::Literal(object.into());
                    return Ok((Ast::Literal("__loc__".into()), Member::Value(value)));
                }
                let variable = Ast::Variable(name.clone(), start);
                if self.eat(":") {
                    return Ok((variable, Member::Value(self.member_value()?)));
                }
                return Ok((Ast::Literal(name.as_str().into()), Member::Value(variable)));
            }
            Token::Name(name) => Ast::Literal(name.as_str().into()),
            Token::Word(word) => Ast::Literal((*word).into()),
            Token::Quote => {
                let name = self.string()?;
                return match self.eat(":") {
                    true => Ok((name, Member::Value(self.member_value()?))),
                    false => Ok((name, Member::Same)),
                };
            }
            Token::Format(_) => {
                if !matches!(self.after(), Token::Quote) {
                    self.next();
                    return self.unexpected("QQSTRING_START");
                }
                let name = self.string()?;
                return match self.eat(":") {
                    true => Ok((name, Member::Value(self.member_value()?))),
                    false => Ok((name, Member::Same)),
                };
            }
            Token::Mark("(") => {
                self.next();
                let name = self.expression(1)?;
                self.expect(")", "")?;
                self.expect(":", "':'")?;
                if let Ast::Literal(value) = &name {
                    if value.text().is_none() {
                        let message = format!("Cannot use {} as object key", told(value));
                        return self.mistake(message, start);
                    }
                }
                return Ok((name, Member::Value(self.member_value()?)));
            }
            _ => return self.unexpected(""),
        };
        self.next();
        match self.eat(":") {
            true => Ok((name, Member::Value(self.member_value()?))),
            false => Ok((name, Member::Same)),
        }
    }
    /// The value of a member has only pipes and minus signs outside of brackets.
    fn member_value(&mut self) -> Result<Ast> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return self.mistake("the program is nested too deeply", self.here());
        }
        let left = match self.eat("-") {
            true => Ast::Negate(self.member_value()?.into()),
            false => self.term()?,
        };
        let tree = match self.eat("|") {
            true => Ast::Pipe(left.into(), self.member_value()?.into()),
            false => left,
        };
        self.depth -= 1;
        Ok(tree)
    }

    /// A string, with the format before it if there is one. A format alone is a filter.
    fn string(&mut self) -> Result<Ast> {
        let mut format = None;
        if let Token::Format(name) = self.peek() {
            format = Some(name.clone());
            self.next();
        }
        if !matches!(self.peek(), Token::Quote) {
            return Ok(Ast::Format(format.unwrap_or_default()));
        }
        self.next();
        let mut pieces = Vec::new();
        let mut text = String::new();
        loop {
            match self.peek() {
                Token::Text(piece) if piece.starts_with('\\') => {
                    let quoted = format!("\"{piece}\"");
                    match read::parse(&quoted) {
                        Ok(value) => text.push_str(value.text().unwrap_or_default()),
                        Err(reason) => return self.mistake(reason, self.here()),
                    }
                    self.next();
                }
                Token::Text(piece) => {
                    text.push_str(piece);
                    self.next();
                }
                Token::Open => {
                    self.next();
                    pieces.push(Piece::Text(std::mem::take(&mut text)));
                    pieces.push(Piece::Value(self.expression(1)?));
                    if !matches!(self.peek(), Token::Close) {
                        return self.unexpected("");
                    }
                    self.next();
                }
                Token::Unquote => {
                    self.next();
                    break;
                }
                _ => {
                    let expected = "QQSTRING_TEXT or QQSTRING_INTERP_START or QQSTRING_END";
                    return self.unexpected(expected);
                }
            }
        }
        if pieces.is_empty() {
            return Ok(Ast::Literal(text.into()));
        }
        pieces.push(Piece::Text(text));
        Ok(Ast::Text(format, pieces))
    }
}

/// The value of a tree that is the same for every input.
pub fn constant(tree: &Ast) -> Option<Value> {
    match tree {
        Ast::Literal(value) => Some(value.clone()),
        Ast::Call(name, arguments, _) if arguments.is_empty() => match name.as_str() {
            "null" => Some(Value::Null),
            "true" => Some(true.into()),
            "false" => Some(false.into()),
            _ => None,
        },
        Ast::Array(None) => Some(Vec::new().into()),
        Ast::Array(Some(items)) => {
            let mut values = Vec::new();
            let mut rest = &**items;
            // The items hang on the left.
            while let Ast::Comma(before, last) = rest {
                values.push(constant(last)?);
                rest = before;
            }
            values.push(constant(rest)?);
            values.reverse();
            Some(values.into())
        }
        Ast::Object(members) => {
            let mut object = crate::object::Object::default();
            for (name, value) in members {
                let (Ast::Literal(name), Member::Value(value)) = (name, value) else {
                    return None;
                };
                object.insert(name.clone().into_text().ok()?, constant(value)?);
            }
            Some(object.into())
        }
        _ => None,
    }
}
