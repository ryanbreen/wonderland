//! The grammar of dash. It is read token by token, because its messages name
//! the token that has no place, and the one that was expected.
use crate::{
    ast::*,
    input::{Host, Input},
    parser::{is_name, mark_tildes, name_byte, SyntaxError},
};
use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

type Parsed<T> = Result<T, Box<SyntaxError>>;

const KEYWORDS: [&str; 16] = [
    "!", "{", "}", "case", "do", "done", "elif", "else", "esac", "fi", "for", "if", "in", "then",
    "until", "while",
];

pub fn is_keyword(name: &[u8]) -> bool {
    KEYWORDS.iter().any(|word| word.as_bytes() == name)
}

enum Token {
    End,
    Newline,
    Operator(&'static str),
    Keyword(&'static str),
    Word(Word),
    /// The operator of a redirection, and the number before it.
    Redirect(Option<i32>, &'static str),
}

/// What a token can be besides a word: nothing, a newline to skip, a reserved
/// word, or an alias.
#[derive(Clone, Copy, Default)]
struct Looks {
    newlines: bool,
    keywords: bool,
    aliases: bool,
}

const PLAIN: Looks = Looks {
    newlines: false,
    keywords: false,
    aliases: false,
};
const ALIASES: Looks = Looks {
    aliases: true,
    ..PLAIN
};
/// Where a command can start.
const COMMAND: Looks = Looks {
    keywords: true,
    ..ALIASES
};
/// The same, after blank lines.
const LINES: Looks = Looks {
    newlines: true,
    ..COMMAND
};
const PATTERNS: Looks = Looks {
    aliases: false,
    ..LINES
};

/// How text is read up to its end.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// A word, up to a blank or an operator.
    Word,
    /// The word of `${x-word}`, up to the brace.
    Brace,
    /// The same inside double quotes, a here-document, or an expression.
    QuotedBrace,
    Double,
    Here,
    /// One line of it, with its newline.
    Line,
    /// An arithmetic expression, up to its two parentheses.
    Arith,
}

struct Pending {
    delimiter: Bytes,
    quoted: bool,
    strip: bool,
    body: Rc<OnceCell<Word>>,
}

pub struct Parser<'a> {
    input: &'a mut Input,
    host: &'a mut dyn Host,
    pending: Vec<Pending>,
    /// The token that is read next, if it is known already, and its line.
    token: Option<Token>,
    line: usize,
    /// Whether commands get the texts that name their jobs.
    texts: bool,
    /// Whether the text is that of a here-document.
    here: bool,
    /// The one whose lines are read now, unless a substitution reads them.
    document: Option<Rc<Pending>>,
}

fn push(parts: &mut Vec<Part>, text: &[u8]) {
    match parts.last_mut() {
        Some(Part::Lit(last)) => last.extend_from_slice(text),
        _ => parts.push(Part::Lit(text.to_vec())),
    }
}

fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t')
}

fn ends_word(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')'
    )
}

/// Whether a byte stands for itself in every mode.
fn is_plain(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b',' | b'/' | b'%' | b'+' | 128..)
}

/// The text of a word without quotes and expansions.
fn text_of(word: &Word) -> Option<&[u8]> {
    match &word.0[..] {
        [Part::Lit(text)] => Some(text),
        _ => None,
    }
}

/// Whether these words so far have the operands after them read as
/// assignments.
pub fn declares(words: &[Bytes]) -> bool {
    let mut words = words.iter().map(Vec::as_slice);
    let mut name = words.next();
    while name == Some(b"command") {
        name = words.find(|word| !word.starts_with(b"-"));
    }
    matches!(name, Some(b"export" | b"readonly" | b"local"))
}

/// The assignment that a word is.
pub fn assignment_of(word: &Word) -> Option<Assignment> {
    match word.0.first() {
        Some(Part::Lit(text)) if text.contains(&b'=') => assigned(word.clone()).ok(),
        _ => None,
    }
}

/// Split a word that is an assignment into the name and the parts of the value.
fn assigned(word: Word) -> Result<Assignment, Word> {
    let equals = match word.0.first() {
        Some(Part::Lit(text)) => text.iter().position(|&b| b == b'='),
        _ => None,
    };
    let mut parts = word.0;
    let (Some(equals), Some(Part::Lit(text))) = (equals, parts.first_mut()) else {
        return Err(Word(parts));
    };
    if !is_name(&text[..equals]) {
        return Err(Word(parts));
    }
    mark_tildes(&mut parts, true);
    let Some(Part::Lit(text)) = parts.first_mut() else {
        return Err(Word(parts));
    };
    let name = text[..equals].to_vec();
    text.drain(..=equals);
    if text.is_empty() {
        parts.remove(0);
    }
    Ok(Assignment {
        name,
        subscript: None,
        append: false,
        value: Assigned::Word(Word(parts)),
    })
}

fn param(name: Name, bare: bool, op: Op) -> Part {
    Part::Param(Box::new(Param {
        name,
        indirect: false,
        bare,
        op,
    }))
}

impl<'a> Parser<'a> {
    pub fn new(input: &'a mut Input, host: &'a mut dyn Host) -> Self {
        let texts = host.dialect().texts;
        let line = input.line;
        Self {
            input,
            host,
            pending: Vec::new(),
            token: None,
            here: false,
            document: None,
            line,
            texts,
        }
    }

    fn at(&mut self, n: usize) -> Option<u8> {
        self.input.at(self.host, n)
    }

    fn fail<T>(&self, message: impl Into<Bytes>) -> Parsed<T> {
        Err(Box::new(SyntaxError {
            line: self.input.line,
            message: message.into(),
            reasons: Vec::new(),
            light: false,
            in_quotes: false,
            source: None,
        }))
    }

    /// Report the next token, and what should stand there.
    fn unexpected<T>(&mut self, wanted: Option<&str>) -> Parsed<T> {
        let mut message = match &self.token {
            None | Some(Token::End) => "end of file".to_owned(),
            Some(Token::Newline) => "newline".to_owned(),
            Some(Token::Word(_)) => "word".to_owned(),
            Some(Token::Redirect(..)) => "redirection".to_owned(),
            Some(Token::Operator(text) | Token::Keyword(text)) => format!("\"{text}\""),
        };
        message += " unexpected";
        if let Some(wanted) = wanted {
            message += &format!(" (expecting {wanted})");
        }
        let line = self.line;
        self.fail(message).map_err(|mut error: Box<SyntaxError>| {
            error.line = line;
            error
        })
    }

    fn nest(&self) -> Parsed<()> {
        if self.host.deep() {
            return self.fail("commands are nested too deeply");
        }
        Ok(())
    }

    // Tokens.

    fn peek(&mut self, looks: Looks) -> Parsed<&Token> {
        loop {
            if self.token.is_none() {
                self.token = Some(self.read_token(looks)?);
            }
            if !looks.newlines || !matches!(self.token, Some(Token::Newline)) {
                break;
            }
            // The texts come after a newline that has a place there.
            self.token = None;
            self.here_documents()?;
        }
        // The loop above has set it.
        Ok(self.token.as_ref().unwrap_or(&Token::End))
    }

    fn take(&mut self) {
        self.token = None;
    }

    fn is_operator(&mut self, looks: Looks, wanted: &str) -> Parsed<bool> {
        Ok(matches!(self.peek(looks)?, Token::Operator(text) if *text == wanted))
    }

    fn keyword(&mut self, looks: Looks) -> Parsed<Option<&'static str>> {
        Ok(match self.peek(looks)? {
            Token::Keyword(text) => Some(*text),
            _ => None,
        })
    }

    fn expect_keyword(&mut self, wanted: &str) -> Parsed<()> {
        if self.keyword(LINES)? != Some(wanted) {
            return self.unexpected(Some(&format!("\"{wanted}\"")));
        }
        self.take();
        Ok(())
    }

    fn expect_operator(&mut self, looks: Looks, wanted: &str) -> Parsed<()> {
        if !self.is_operator(looks, wanted)? {
            return self.unexpected(Some(&format!("\"{wanted}\"")));
        }
        self.take();
        Ok(())
    }

    fn read_token(&mut self, looks: Looks) -> Parsed<Token> {
        loop {
            while self.at(0).is_some_and(is_blank) {
                let blanks = self.input.run(0, is_blank);
                self.input.pass(blanks);
            }
            if self.at(0) == Some(b'#') {
                self.input.pass_line(self.host);
            }
            self.line = self.input.line;
            let Some(first) = self.at(0) else {
                self.here_documents()?;
                return Ok(Token::End);
            };
            if ends_word(first) || first.is_ascii_digit() {
                if let Some(token) = self.operator(first)? {
                    return Ok(token);
                }
            }
            let start = self.input.pos;
            let mut parts = Vec::new();
            self.text(Mode::Word, &mut parts)?;
            let word = Word(parts);
            let follows = self.input.after_alias_at(start);
            let Some(text) = text_of(&word) else {
                self.line = self.input.line;
                return Ok(Token::Word(word));
            };
            if looks.keywords {
                let same = |word: &&&str| word.as_bytes() == text;
                if let Some(keyword) = KEYWORDS.iter().find(same) {
                    return Ok(Token::Keyword(keyword));
                }
            }
            let len = text.len();
            // The text of a word that is all plain has no newline.
            let checks = follows || looks.aliases;
            if checks && self.host.has_aliases() && len == self.input.pos - start {
                self.input.pos = start;
                if self.input.expand_alias(self.host, len) {
                    continue;
                }
                self.input.pos = start + len;
            }
            return Ok(Token::Word(word));
        }
    }

    /// The operator at the current position. A digit can be a word instead.
    fn operator(&mut self, first: u8) -> Parsed<Option<Token>> {
        let mut number = None;
        let mut first = first;
        if first.is_ascii_digit() {
            let Some(b @ (b'<' | b'>')) = self.at(1) else {
                return Ok(None);
            };
            number = Some(i32::from(first - b'0'));
            self.input.pass(1);
            first = b;
        }
        if first == b'\n' {
            // What comes after it is not read before the command runs.
            self.input.advance(1);
            self.line = self.input.line;
            return Ok(Some(Token::Newline));
        }
        let next = self.at(1);
        let (text, redirects) = match (first, next) {
            (b';', Some(b';')) => (";;", false),
            (b';', _) => (";", false),
            (b'&', Some(b'&')) => ("&&", false),
            (b'&', _) => ("&", false),
            (b'|', Some(b'|')) => ("||", false),
            (b'|', _) => ("|", false),
            (b'(', _) => ("(", false),
            (b')', _) => (")", false),
            (b'<', Some(b'<')) if self.at(2) == Some(b'-') => ("<<-", true),
            (b'<', Some(b'<')) => ("<<", true),
            (b'<', Some(b'&')) => ("<&", true),
            (b'<', Some(b'>')) => ("<>", true),
            (b'<', _) => ("<", true),
            (b'>', Some(b'>')) => (">>", true),
            (b'>', Some(b'&')) => (">&", true),
            (b'>', Some(b'|')) => (">|", true),
            (b'>', _) => (">", true),
            _ => return Ok(None),
        };
        self.input.pass(text.len());
        Ok(Some(if redirects {
            Token::Redirect(number, text)
        } else {
            Token::Operator(text)
        }))
    }

    // Commands.

    /// The commands up to a newline, if the input has not ended.
    pub fn complete_command(&mut self) -> Parsed<Option<List>> {
        self.input.start_command();
        let mut list = List::new();
        match self.peek(COMMAND)? {
            Token::End => return Ok(None),
            Token::Newline => return Ok(Some(list)),
            _ => {}
        }
        loop {
            let separated = self.item(&mut list)?;
            match self.peek(COMMAND)? {
                Token::End => break,
                Token::Newline => {
                    self.here_documents()?;
                    break;
                }
                _ if separated => {}
                _ => return self.unexpected(None),
            }
        }
        // The end of a text is read again, so that it ends the shell.
        Ok(Some(list))
    }

    fn ends_list(&self) -> bool {
        match &self.token {
            None | Some(Token::End) => true,
            Some(Token::Operator(text)) => matches!(*text, ")" | ";;"),
            Some(Token::Keyword(text)) => matches!(
                *text,
                "}" | "do" | "done" | "elif" | "else" | "esac" | "fi" | "then"
            ),
            _ => false,
        }
    }

    /// Commands up to a closing token, which stays. There is at least one,
    /// except at the end of the input, where the closing token is what misses.
    fn commands(&mut self) -> Parsed<List> {
        self.nest()?;
        let mut list = List::new();
        if let Token::End = self.peek(LINES)? {
            return Ok(list);
        }
        loop {
            let separated = self.item(&mut list)?;
            let newline = matches!(self.peek(COMMAND)?, Token::Newline);
            if !separated && !newline {
                return Ok(list);
            }
            self.peek(LINES)?;
            if self.ends_list() {
                return Ok(list);
            }
        }
    }

    /// Commands that need not be there.
    fn some_commands(&mut self) -> Parsed<List> {
        self.peek(LINES)?;
        if self.ends_list() {
            return Ok(List::default());
        }
        self.commands()
    }

    /// An and-or list and its separator, if it has one.
    fn item(&mut self, list: &mut List) -> Parsed<bool> {
        let first = self.pipeline()?;
        let mut rest = Vec::new();
        loop {
            let and = match self.peek(PLAIN)? {
                Token::Operator("&&") => true,
                Token::Operator("||") => false,
                _ => break,
            };
            self.take();
            self.peek(LINES)?;
            rest.push((and, self.pipeline()?));
        }
        let background = self.is_operator(PLAIN, "&")?;
        let separated = background || self.is_operator(PLAIN, ";")?;
        if separated {
            self.take();
        }
        let and_or = AndOr { first, rest };
        let text = if background && self.texts {
            super::text::and_or(&and_or)
        } else {
            Rc::default()
        };
        list.0.push(Item {
            and_or,
            background,
            lined: false,
            text,
        });
        Ok(separated)
    }

    fn pipeline(&mut self) -> Parsed<Pipeline> {
        let bang = self.keyword(COMMAND)? == Some("!");
        if bang {
            self.take();
        }
        let mut commands = Vec::with_capacity(1);
        self.peek(COMMAND)?;
        commands.push(self.command()?);
        while self.is_operator(PLAIN, "|")? {
            self.take();
            self.peek(LINES)?;
            commands.push(self.command()?);
        }
        let text = if self.texts {
            super::text::pipeline(&commands)
        } else {
            Rc::default()
        };
        Ok(Pipeline {
            bang,
            timed: None,
            commands,
            text,
        })
    }

    /// The command that starts with the token that is known.
    fn command(&mut self) -> Parsed<Command> {
        let line = self.line;
        let kind = match &self.token {
            // The line of a command is where its first word ends.
            Some(Token::Word(_) | Token::Redirect(..)) => return self.simple(self.input.line),
            Some(Token::Operator("(")) => {
                self.take();
                let list = self.commands()?;
                self.expect_operator(LINES, ")")?;
                Kind::Subshell(list)
            }
            Some(Token::Keyword("{")) => {
                self.take();
                let list = self.commands()?;
                self.expect_keyword("}")?;
                Kind::Brace(list)
            }
            Some(Token::Keyword("if")) => self.conditional()?,
            Some(Token::Keyword(word @ ("while" | "until"))) => {
                let until = *word == "until";
                self.take();
                let condition = self.commands()?;
                let body = self.do_group()?;
                Kind::Loop {
                    until,
                    condition,
                    body,
                }
            }
            Some(Token::Keyword("for")) => self.for_loop()?,
            Some(Token::Keyword("case")) => self.case()?,
            _ => return self.unexpected(None),
        };
        let end = self.input.line;
        let mut redirects = Vec::new();
        let mut mode = COMMAND;
        while let Token::Redirect(..) = self.peek(mode)? {
            redirects.push(self.redirect()?);
            // No keyword comes right after one.
            mode = PLAIN;
        }
        Ok(Command {
            line,
            end,
            kind,
            redirects,
            text: None,
        })
    }

    fn do_group(&mut self) -> Parsed<List> {
        self.expect_keyword("do")?;
        let body = self.commands()?;
        self.expect_keyword("done")?;
        Ok(body)
    }

    fn conditional(&mut self) -> Parsed<Kind> {
        let mut arms = Vec::with_capacity(1);
        let mut otherwise = None;
        loop {
            self.take();
            let condition = self.commands()?;
            self.expect_keyword("then")?;
            arms.push((condition, self.commands()?));
            match self.keyword(LINES)? {
                Some("elif") => continue,
                Some("else") => {
                    self.take();
                    otherwise = Some(self.commands()?);
                }
                _ => {}
            }
            self.expect_keyword("fi")?;
            return Ok(Kind::If { arms, otherwise });
        }
    }

    fn for_loop(&mut self) -> Parsed<Kind> {
        self.take();
        let name = match self.peek(PLAIN)? {
            Token::Word(word) => text_of(word).filter(|text| is_name(text)),
            _ => None,
        };
        let Some(name) = name.map(<[u8]>::to_vec) else {
            return self.fail("Bad for loop variable");
        };
        self.take();
        let mut words = None;
        if self.keyword(LINES)? == Some("in") {
            self.take();
            let mut list = Vec::new();
            while let Some(word) = self.word(PLAIN)? {
                list.push(word);
            }
            words = Some(list);
            if !matches!(self.peek(PLAIN)?, Token::Newline | Token::Operator(";")) {
                return self.unexpected(None);
            }
            self.take();
        } else if self.is_operator(LINES, ";")? {
            self.take();
        }
        Ok(Kind::For(Box::new(For {
            name,
            words,
            body: self.do_group()?,
            menu: false,
        })))
    }

    fn case(&mut self) -> Parsed<Kind> {
        self.take();
        let Some(word) = self.word(PLAIN)? else {
            return self.unexpected(Some("word"));
        };
        if self.keyword(PATTERNS)? != Some("in") {
            return self.unexpected(Some("\"in\""));
        }
        self.take();
        let mut arms = Vec::new();
        while self.keyword(PATTERNS)? != Some("esac") {
            if self.is_operator(PATTERNS, "(")? {
                self.take();
            }
            let mut patterns = Vec::with_capacity(1);
            loop {
                match self.word(PLAIN)? {
                    Some(pattern) => patterns.push(pattern),
                    None if matches!(self.token, Some(Token::End)) => break,
                    // Any other token has the place of a pattern, and matches
                    // only an empty word.
                    None => {
                        self.take();
                        patterns.push(Word(Vec::new()));
                    }
                }
                if !self.is_operator(PLAIN, "|")? {
                    break;
                }
                self.take();
            }
            self.expect_operator(PLAIN, ")")?;
            let body = self.some_commands()?;
            arms.push(Arm {
                patterns,
                body,
                end: ArmEnd::Leave,
            });
            if self.is_operator(LINES, ";;")? {
                self.take();
            } else if self.keyword(LINES)? != Some("esac") {
                return self.unexpected(Some("\";;\""));
            }
        }
        self.take();
        Ok(Kind::Case { word, arms })
    }

    /// The next token, if it is a word.
    fn word(&mut self, looks: Looks) -> Parsed<Option<Word>> {
        self.peek(looks)?;
        Ok(match self.token.take() {
            Some(Token::Word(mut word)) => {
                mark_tildes(&mut word.0, false);
                Some(word)
            }
            Some(Token::Keyword(text)) => Some(Word(vec![Part::Lit(text.into())])),
            other => {
                self.token = other;
                None
            }
        })
    }

    fn simple(&mut self, line: usize) -> Parsed<Command> {
        let mut simple = Simple::default();
        let mut redirects = Vec::new();
        loop {
            let looks = if simple.words.is_empty() {
                ALIASES
            } else {
                PLAIN
            };
            match self.peek(looks)? {
                Token::Word(_) => {}
                Token::Redirect(..) => {
                    redirects.push(self.redirect()?);
                    continue;
                }
                Token::Operator("(") => {
                    let alone = simple.assignments.is_empty() && redirects.is_empty();
                    let [Argument::Word(name)] = &simple.words[..] else {
                        break;
                    };
                    if alone {
                        let name = text_of(name).map(<[u8]>::to_vec);
                        return self.function(line, name);
                    }
                    break;
                }
                _ => break,
            }
            let Some(Token::Word(word)) = self.token.take() else {
                break;
            };
            let word = if simple.words.is_empty() {
                match assigned(word) {
                    Ok(assignment) => {
                        simple.assignments.push(assignment);
                        continue;
                    }
                    Err(word) => word,
                }
            } else {
                word
            };
            let mut word = word;
            mark_tildes(&mut word.0, false);
            simple.words.push(Argument::Word(word));
        }
        let end = self.input.line;
        Ok(Command {
            line,
            end,
            kind: Kind::Simple(simple),
            redirects,
            text: None,
        })
    }

    /// A function definition, from its first parenthesis on.
    fn function(&mut self, line: usize, name: Option<Bytes>) -> Parsed<Command> {
        self.take();
        self.expect_operator(PLAIN, ")")?;
        let good = |name: &Bytes| is_name(name) && !super::builtins::is_special(name);
        let Some(name) = name.filter(good) else {
            return self.fail("Bad function name");
        };
        self.peek(LINES)?;
        let body = self.command()?;
        Ok(Command {
            line,
            end: line,
            kind: Kind::Function {
                name,
                body: Rc::new(body),
                source: Rc::new(RefCell::new(Bytes::new())),
            },
            redirects: Vec::new(),
            text: None,
        })
    }

    fn redirect(&mut self) -> Parsed<Redirect> {
        let Some(Token::Redirect(fd, operator)) = self.token.take() else {
            return self.unexpected(None);
        };
        if operator.starts_with("<<") {
            let target = self.here_document(operator == "<<-")?;
            return Ok(Redirect {
                fd,
                variable: None,
                target,
            });
        }
        let Some(word) = self.word(PLAIN)? else {
            return self.unexpected(None);
        };
        let target = match operator {
            "<" => Target::Read(word),
            ">" | ">|" => Target::Write {
                word,
                clobber: operator == ">|",
            },
            ">>" => Target::Append(word),
            "<>" => Target::ReadWrite(word),
            _ => Target::Duplicate {
                word,
                output: operator == ">&",
            },
        };
        Ok(Redirect {
            fd,
            variable: None,
            target,
        })
    }

    // Here-documents.

    /// The delimiter of a here-document, whose text comes after the line.
    fn here_document(&mut self, strip: bool) -> Parsed<Target> {
        while self.at(0).is_some_and(is_blank) {
            self.input.pass(1);
        }
        self.line = self.input.line;
        if self.at(0).is_none_or(|b| ends_word(b) || b == b'#') {
            self.peek(PLAIN)?;
            return self.unexpected(None);
        }
        let mut delimiter = Vec::new();
        let mut quoted = false;
        while let Some(b) = self.at(0).filter(|&b| !ends_word(b)) {
            self.input.advance(1);
            match b {
                b'\'' | b'"' => {
                    quoted = true;
                    loop {
                        let Some(c) = self.input.raw(self.host, 0) else {
                            return self.fail("Unterminated quoted string");
                        };
                        self.input.advance(1);
                        if c == b {
                            break;
                        }
                        let next = self.input.raw(self.host, 0);
                        match next.filter(|_| c == b'\\' && b == b'"') {
                            Some(b'\n') => self.input.advance(1),
                            Some(next @ (b'$' | b'`' | b'"' | b'\\')) => {
                                self.input.advance(1);
                                delimiter.push(next);
                            }
                            _ => delimiter.push(c),
                        }
                    }
                }
                b'\\' => {
                    quoted = true;
                    if let Some(c) = self.input.raw(self.host, 0) {
                        self.input.advance(1);
                        delimiter.push(c);
                    }
                }
                _ => delimiter.push(b),
            }
        }
        let body = Rc::new(OnceCell::new());
        self.pending.push(Pending {
            delimiter,
            quoted,
            strip,
            body: body.clone(),
        });
        Ok(Target::Here {
            body,
            delimiter: Vec::new(),
            end: Vec::new(),
            strip,
        })
    }

    /// Read the texts that start after this newline. The end of the input ends
    /// one too.
    fn here_documents(&mut self) -> Parsed<()> {
        for pending in std::mem::take(&mut self.pending) {
            let here = std::mem::replace(&mut self.here, true);
            let pending = Rc::new(pending);
            let outer = self.document.replace(pending.clone());
            let mut parts = Vec::new();
            while !self.ends_document(&pending, &mut parts) {
                if pending.quoted {
                    let begins = self.input.pos;
                    self.input.pass_line(self.host);
                    let newline = usize::from(self.input.peek() == Some(b'\n'));
                    self.input.advance(newline);
                    push(&mut parts, self.input.slice(begins));
                } else {
                    self.text(Mode::Line, &mut parts)?;
                }
            }
            (self.here, self.document) = (here, outer);
            let word = match parts.pop() {
                Some(Part::Lit(text)) if pending.quoted => Word(vec![Part::Quoted(text)]),
                last => {
                    parts.extend(last);
                    Word(vec![Part::Double(parts)])
                }
            };
            let _ = pending.body.set(word);
        }
        Ok(())
    }

    /// Whether the delimiter comes at the start of this line, which it then
    /// takes, or the end of the input. Tabs that do not count are taken too.
    fn ends_document(&mut self, document: &Pending, parts: &mut Vec<Part>) -> bool {
        loop {
            let mut tabs = 0;
            while document.strip && self.input.raw(self.host, 0) == Some(b'\t') {
                let more = self.input.run(0, |b| b == b'\t');
                self.input.pass(more);
                tabs += more;
            }
            if self.input.raw(self.host, 0).is_none() {
                return true;
            }
            let delimiter = &document.delimiter;
            let mut bytes = delimiter.iter().enumerate();
            if bytes.all(|(at, &b)| self.input.raw(self.host, at) == Some(b)) {
                match self.input.raw(self.host, delimiter.len()) {
                    Some(b'\n') => {
                        self.input.advance(delimiter.len() + 1);
                        return true;
                    }
                    None => {
                        // The line counts without its newline too.
                        self.input.pass(delimiter.len());
                        self.input.line += 1;
                        return true;
                    }
                    Some(_) => {}
                }
            }
            if document.quoted
                || self.input.raw(self.host, 0) != Some(b'\\')
                || self.input.raw(self.host, 1) != Some(b'\n')
            {
                return false;
            }
            if tabs > 0 {
                // After tabs these two stand for themselves, and what follows
                // is the same line.
                self.input.pass(2);
                push(parts, b"\\\n");
                return false;
            }
            self.input.advance(2);
        }
    }

    /// The remaining text, as in a here-document.
    pub fn here_text(&mut self) -> Parsed<Word> {
        let mut parts = Vec::new();
        self.here = true;
        self.text(Mode::Here, &mut parts)?;
        Ok(Word(vec![Part::Double(parts)]))
    }

    // Words.

    /// Read text to the end that its mode has. A brace, a double quote, and two
    /// parentheses are taken, and what ends a word stays.
    fn text(&mut self, mode: Mode, parts: &mut Vec<Part>) -> Parsed<()> {
        let quoted = !matches!(mode, Mode::Word | Mode::Brace);
        let mut depth = 0_usize;
        loop {
            // Here-documents are long, and most of their text is plain.
            let plain = match mode {
                Mode::Here | Mode::Line => self
                    .input
                    .run(0, |b| !matches!(b, b'$' | b'`' | b'\\' | b'\n')),
                _ => self.input.run(0, is_plain),
            };
            if plain > 0 {
                push(parts, self.input.text_at(0, plain));
                self.input.advance(plain);
            }
            if mode == Mode::Line {
                match (self.input.peek(), self.input.byte_at(1)) {
                    (Some(b'\n'), _) => {
                        self.input.advance(1);
                        push(parts, b"\n");
                        return Ok(());
                    }
                    (Some(b'\\'), Some(b'\n')) => {
                        self.input.advance(2);
                        continue;
                    }
                    _ => {}
                }
            }
            let Some(b) = self.at(0) else {
                return self.end_text(mode);
            };
            match b {
                b'\\' => {
                    let next = self.input.raw(self.host, 1);
                    let Some(next) = next else {
                        self.input.pass(1);
                        push(parts, b"\\");
                        continue;
                    };
                    let escapes = match next {
                        b'$' | b'`' | b'\\' => true,
                        b'"' => matches!(mode, Mode::Double | Mode::QuotedBrace | Mode::Arith),
                        b'}' => mode == Mode::QuotedBrace,
                        _ => false,
                    };
                    if !quoted {
                        self.input.advance(2);
                        parts.push(Part::Quoted(vec![next]));
                    } else if escapes {
                        self.input.pass(2);
                        push(parts, &[next]);
                    } else if mode == Mode::Arith && next != b'\n' {
                        // A parenthesis after it does not end the text.
                        self.input.advance(2);
                        push(parts, &[b'\\', next]);
                    } else {
                        self.input.pass(1);
                        push(parts, b"\\");
                    }
                }
                b'$' => self.dollar(quoted, parts)?,
                b'`' => {
                    let list = self.backquote(matches!(mode, Mode::Double | Mode::QuotedBrace))?;
                    parts.push(list);
                }
                b'\'' if !quoted => {
                    self.input.pass(1);
                    let text = Part::Quoted(self.single_quoted()?);
                    parts.push(Part::Double(vec![text]));
                }
                b'"' if !quoted || mode == Mode::QuotedBrace => {
                    self.input.pass(1);
                    let mut inner = Vec::new();
                    self.text(Mode::Double, &mut inner)?;
                    parts.push(Part::Double(inner));
                }
                b'"' if mode == Mode::Double => {
                    self.input.pass(1);
                    return Ok(());
                }
                b'}' if matches!(mode, Mode::Brace | Mode::QuotedBrace) => {
                    self.input.pass(1);
                    return Ok(());
                }
                b'(' if mode == Mode::Arith => {
                    self.input.pass(1);
                    push(parts, b"(");
                    depth += 1;
                }
                b')' if mode == Mode::Arith && depth > 0 => {
                    self.input.pass(1);
                    push(parts, b")");
                    depth -= 1;
                }
                b')' if mode == Mode::Arith => {
                    self.input.pass(1);
                    if self.at(0) == Some(b')') {
                        self.input.pass(1);
                        return Ok(());
                    }
                    push(parts, b")");
                }
                b if mode == Mode::Word && ends_word(b) => return Ok(()),
                b'\n' if mode == Mode::Line => {
                    self.input.advance(1);
                    push(parts, b"\n");
                    return Ok(());
                }
                _ => {
                    self.input.advance(1);
                    push(parts, &[b]);
                    if let Some(document) = self.document.clone().filter(|_| b == b'\n') {
                        if self.ends_document(&document, parts) {
                            return self.end_text(mode);
                        }
                    }
                }
            }
        }
    }

    /// The end of the input or of a here-document, which not all text can have.
    fn end_text(&mut self, mode: Mode) -> Parsed<()> {
        self.fail(match mode {
            Mode::Word | Mode::Here | Mode::Line => return Ok(()),
            Mode::QuotedBrace | Mode::Double if !self.here => "Unterminated quoted string",
            Mode::Brace | Mode::QuotedBrace | Mode::Double => "Missing '}'",
            Mode::Arith => "Missing '))'",
        })
    }

    /// The rest of a string in single quotes.
    fn single_quoted(&mut self) -> Parsed<Bytes> {
        let mut text = Vec::new();
        loop {
            if self.input.raw(self.host, 0).is_none() {
                return self.fail("Unterminated quoted string");
            }
            let len = self.input.run(0, |b| b != b'\'');
            text.extend_from_slice(self.input.text_at(0, len));
            self.input.advance(len);
            if self.input.peek() == Some(b'\'') {
                self.input.pass(1);
                return Ok(text);
            }
        }
    }

    fn dollar(&mut self, quoted: bool, parts: &mut Vec<Part>) -> Parsed<()> {
        let part = match self.at(1) {
            Some(b'(') if self.at(2) == Some(b'(') => {
                self.input.pass(3);
                let mut inner = Vec::new();
                self.text(Mode::Arith, &mut inner)?;
                Part::Arith(inner)
            }
            Some(b'(') => {
                self.input.pass(2);
                Part::Command(Rc::new(self.substitution()?))
            }
            Some(b'{') => {
                self.input.pass(2);
                self.nest()?;
                self.braced(quoted)?
            }
            Some(b) if b.is_ascii_digit() => {
                self.input.pass(2);
                param(Name::Positional((b - b'0').into()), true, Op::Value)
            }
            Some(b @ (b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!')) => {
                self.input.pass(2);
                param(Name::Special(b), true, Op::Value)
            }
            Some(b) if name_byte(b) => {
                self.input.pass(1);
                param(Name::Var(self.name()), true, Op::Value)
            }
            _ => {
                self.input.pass(1);
                push(parts, b"$");
                return Ok(());
            }
        };
        parts.push(part);
        Ok(())
    }

    fn name(&mut self) -> Bytes {
        let mut name = Vec::new();
        while self.at(0).is_some_and(name_byte) {
            let len = self.input.run(0, name_byte);
            name.extend_from_slice(self.input.text_at(0, len));
            self.input.pass(len);
        }
        name
    }

    /// The commands of `$(...)`.
    fn substitution(&mut self) -> Parsed<List> {
        self.nest()?;
        let outer = (std::mem::take(&mut self.pending), self.token.take());
        let here = (std::mem::take(&mut self.here), self.document.take());
        let line = self.line;
        let list = self.some_commands()?;
        self.expect_operator(LINES, ")")?;
        self.line = line;
        (self.here, self.document) = here;
        // A document whose text did not come before the parenthesis is empty.
        (self.pending, self.token) = outer;
        Ok(list)
    }

    fn backquote(&mut self, quoted: bool) -> Parsed<Part> {
        self.nest()?;
        self.input.pass(1);
        let mut text = Vec::new();
        loop {
            let Some(b) = self.input.raw(self.host, 0) else {
                return self.fail("EOF in backquote substitution");
            };
            self.input.advance(1);
            if b == b'`' {
                break;
            }
            let next = match b {
                b'\\' => self.input.raw(self.host, 0),
                _ => None,
            };
            match next {
                Some(c @ (b'$' | b'`' | b'\\')) => {
                    self.input.pass(1);
                    text.push(c);
                }
                Some(b'\n') => self.input.advance(1),
                Some(b'"') if quoted => {
                    self.input.pass(1);
                    text.push(b'"');
                }
                _ => text.push(b),
            }
        }
        // Its lines have numbers of their own.
        let mut input = Input::inner(text, 1);
        input.exact = true;
        let mut parser = Parser::new(&mut input, self.host);
        parser.texts = self.texts;
        // A word that can only end a list ends this one, and what comes after
        // it is not read.
        Ok(Part::Command(Rc::new(parser.some_commands()?)))
    }

    /// The rest of `${...}`.
    fn braced(&mut self, quoted: bool) -> Parsed<Part> {
        let mut length = false;
        if self.at(0) == Some(b'#') {
            // It can be the parameter itself, with an operation.
            length = match self.at(1) {
                Some(b'-' | b'?' | b'#' | b'%' | b':' | b'=' | b'+') => self.at(2) == Some(b'}'),
                Some(b'}') | None => false,
                Some(_) => true,
            };
            self.input.pass(usize::from(length));
        }
        let name = match self.at(0) {
            Some(b) if b.is_ascii_digit() => {
                let mut number = 0_usize;
                while let Some(b) = self.at(0).filter(u8::is_ascii_digit) {
                    number = number.saturating_mul(10).saturating_add((b - b'0').into());
                    self.input.pass(1);
                }
                Name::Positional(number)
            }
            Some(b @ (b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!')) => {
                self.input.pass(1);
                Name::Special(b)
            }
            Some(b) if name_byte(b) => Name::Var(self.name()),
            other => {
                // Whatever it is, it has the place of a name. A newline here is
                // no line of its own for the messages.
                self.input
                    .pass(usize::from(!matches!(other, Some(b'}') | None)));
                return self.bad(quoted);
            }
        };
        if self.at(0) == Some(b'}') {
            self.input.pass(1);
            let op = if length { Op::Length } else { Op::Value };
            return Ok(param(name, false, op));
        }
        let colon = self.at(0) == Some(b':');
        self.input.pass(colon.into());
        let Some(action) = self.at(0) else {
            return self.bad(quoted);
        };
        // A newline here is no line of its own for the messages.
        self.input.pass(1);
        let op = match action {
            b'-' | b'=' | b'?' | b'+' if !length => {
                let mode = if quoted {
                    Mode::QuotedBrace
                } else {
                    Mode::Brace
                };
                let mut parts = Vec::new();
                self.text(mode, &mut parts)?;
                if !quoted {
                    mark_tildes(&mut parts, false);
                }
                Op::Test {
                    colon,
                    action,
                    word: Word(parts),
                }
            }
            b'%' | b'#' if !length && !colon => {
                let longest = self.at(0) == Some(action);
                self.input.pass(longest.into());
                let mut parts = Vec::new();
                self.text(Mode::Brace, &mut parts)?;
                mark_tildes(&mut parts, false);
                Op::Trim {
                    suffix: action == b'%',
                    longest,
                    pattern: Word(parts),
                }
            }
            _ => return self.bad(quoted),
        };
        Ok(param(name, false, op))
    }

    /// Go over the rest of an expansion that has no meaning, which is an error
    /// only when it is expanded.
    fn bad(&mut self, quoted: bool) -> Parsed<Part> {
        let mode = if quoted {
            Mode::QuotedBrace
        } else {
            Mode::Brace
        };
        self.text(mode, &mut Vec::new())?;
        Ok(param(Name::Var(Vec::new()), false, Op::Bad(Rc::default())))
    }
}
