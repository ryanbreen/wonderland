//! A recursive-descent parser for the shell grammar. Words are read in
//! context, so a command substitution is parsed where it stands.
use crate::{
    ast::*,
    braces,
    condition::MATCHES,
    input::{Host, Input},
};
use bu_bytes::Charset;
use std::{
    cell::{OnceCell, RefCell},
    ops::Range,
    rc::Rc,
};

#[derive(Debug)]
pub struct SyntaxError {
    pub line: usize,
    pub message: Bytes,
    /// The messages before that one, with their lines.
    pub reasons: Vec<(usize, Bytes)>,
    /// Whether a script goes on with the next line.
    pub light: bool,
    /// Whether the input ended before a quote did, or an expansion that is no
    /// command substitution.
    pub in_quotes: bool,
    /// The text of the offending line.
    pub source: Option<Bytes>,
}

const AT_END: &[u8] = b"syntax error: unexpected end of file";
const UNCLOSED: &[u8] = b"unexpected EOF while looking for";
pub const UNEXPECTED: &[u8] = b"syntax error near unexpected token `";

type Parsed<T> = Result<T, SyntaxError>;

/// The reserved words, last those that only bash has. `time` is one only at
/// the start of a pipeline.
static KEYWORDS: [&str; 22] = [
    "!", "[[", "{", "}", "case", "do", "done", "elif", "else", "esac", "fi", "for", "if", "in",
    "then", "until", "while", "]]", "coproc", "function", "select", "time",
];
/// How many of them bash does not have alone.
const COMMON: usize = 17;

/// The reserved words of bash.
pub fn keywords() -> impl Iterator<Item = &'static str> {
    KEYWORDS.into_iter()
}

pub fn is_keyword(name: &[u8], bash: bool) -> bool {
    let words = &KEYWORDS[..if bash { KEYWORDS.len() } else { COMMON }];
    name == b"]]" || words.iter().any(|word| word.as_bytes() == name)
}

/// What the text can have besides the language of POSIX.
#[derive(Clone, Copy, Debug, Default)]
pub struct Dialect {
    /// The language of bash.
    pub bash: bool,
    /// Groups such as `@(a|b)` in ordinary words.
    pub groups: bool,
    /// `{a,b}` and `{1..5}`.
    pub braces: bool,
    /// Tilde prefixes after the equals sign of a word like `a=~`.
    pub tildes: bool,
    /// `$'...'` in the word of `"${x:-word}"`.
    pub inner_quotes: bool,
    /// `$"..."` is the text as it stands, and nothing in it is expanded.
    pub literal: bool,
    /// Whether the host wants to hear of each `$"..."`.
    pub lists: bool,
    /// Whether `#` is an ordinary character, which bash can have at a prompt.
    pub no_comments: bool,
    /// `time` with an option is a command, as in POSIX mode.
    pub time_command: bool,
    /// Single quotes in the word of `"${x-word}"` hide a brace from it. In
    /// POSIX mode they do so only in bash up to 4.2, and up to 4.1 also where
    /// the end of the string is looked for.
    pub hiding: bool,
    /// The quotes in the text of `"${x/pattern/text}"` stay, as up to 4.2.
    pub kept_quotes: bool,
    pub charset: Charset,
}

pub fn is_name(name: &[u8]) -> bool {
    name.first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && name.iter().all(|&b| name_byte(b))
}

pub fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// A byte that ends a word when it is not quoted.
fn ends_word(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')'
    )
}

fn is_special(b: u8) -> bool {
    b"@*#?-$!".contains(&b)
}

/// How text is read up to its end.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// An ordinary word, up to a blank or operator.
    Word,
    /// A word in `${x-...}`, up to the brace.
    Brace,
    /// The same inside double quotes or a here-document.
    QuotedBrace,
    /// The same in a here-document.
    HereBrace,
    Double,
    Here,
    /// The operand of `==` in `[[ ]]`, where a group can have any text.
    Pattern,
    /// The operand of `=~`, where parentheses can too.
    Regex,
    /// The pattern of `${x/pattern/text}`, up to the slash or brace, which
    /// stays.
    Match,
    /// The text of `"${x/pattern/text}"` where its quotes stay, up to the brace.
    Kept,
    /// A part of `${x:offset:length}`, up to the colon or brace, which stays.
    Slice,
    /// A part of `for ((;;))`, up to the semicolon or parenthesis, which
    /// stays.
    Count,
    /// A subscript, up to its bracket.
    Index,
    /// The same in `${name[...]}`, whose brace ends it too.
    Key,
    /// Up to the two closing parentheses.
    Arith,
}

impl Mode {
    /// Whether the text is as in double quotes.
    fn is_quoted(self) -> bool {
        !matches!(
            self,
            Self::Word
                | Self::Brace
                | Self::Pattern
                | Self::Regex
                | Self::Match
                | Self::Index
                | Self::Key
        )
    }

    /// Whether the text is an arithmetic expression.
    fn is_arithmetic(self) -> bool {
        matches!(self, Self::Arith | Self::Slice | Self::Count)
    }
}

/// Whether a byte stands for itself wherever a word can have it.
fn is_plain(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b',' | b'%') || !b.is_ascii()
}

fn lighter(error: SyntaxError) -> SyntaxError {
    SyntaxError {
        light: true,
        ..error
    }
}

/// What `[[` needs where it finds something else.
enum Needs {
    Expression,
    Operator,
    /// The operand of a unary or binary operator.
    Operand(&'static str),
    Parenthesis,
    End,
}

struct Pending {
    delimiter: Bytes,
    quoted: bool,
    strip: bool,
    line: usize,
    body: Rc<OnceCell<Word>>,
    /// The functions that have the here-document but end before its body.
    owners: Vec<Rc<RefCell<Bytes>>>,
}

/// A word that is the source itself, for a parser that prints commands.
fn raw(text: &[u8]) -> Vec<Part> {
    vec![Part::Raw(text.to_vec())]
}

pub struct Parser<'a> {
    input: &'a mut Input,
    host: &'a mut dyn Host,
    pending: Vec<Pending>,
    dialect: Dialect,
    /// The last place where a reserved word was looked for, with what is there.
    word_at: Option<((usize, usize), Option<&'static str>)>,
    /// The last place where no alias was found.
    alias_at: Option<(usize, usize)>,
    /// Whether words are only their source.
    keeps: bool,
    /// The line of the last `((` that no parentheses end.
    endless: Option<usize>,
    /// Where the first line of the last loop or `case` ends.
    header: usize,
    /// Parts of the source, and how the shell shows them.
    respelled: Vec<(Range<usize>, Bytes)>,
    /// Whether this is the subscript of an expansion in double quotes.
    inside: bool,
    /// Whether a brace ended the last subscript.
    unended: bool,
    /// The last of the words around this one that is no part of an expansion.
    context: Mode,
    /// Whether this only looks for the end of a word.
    scanning: bool,
    /// Whether all of the text is known, so that the expansion fails where a
    /// quote has no other one, and not the syntax.
    bounded: bool,
    /// Set where that is so, or where the end of the word cuts an expansion
    /// off, with the message if it is not the usual one.
    broken: Option<Option<Bytes>>,
    /// What `Varying` says about the string that is being read.
    hides: bool,
    replaces: bool,
}

pub fn push(parts: &mut Vec<Part>, byte: u8) {
    push_all(parts, &[byte]);
}

/// Make room for one more where few have many, so a list of two has no room for
/// four.
fn make_room<T>(list: &mut Vec<T>) {
    if list.len() == list.capacity() {
        list.reserve_exact(list.len().max(1));
    }
}

fn push_all(parts: &mut Vec<Part>, bytes: &[u8]) {
    if let Some(Part::Lit(text)) = parts.last_mut() {
        text.extend_from_slice(bytes);
    } else {
        make_room(parts);
        parts.push(Part::Lit(bytes.to_vec()));
    }
}

impl<'a> Parser<'a> {
    pub fn new(input: &'a mut Input, host: &'a mut dyn Host) -> Self {
        let dialect = host.dialect();
        Self::speaking(input, host, dialect)
    }

    /// A parser of a dialect that is not the one of the host.
    pub fn speaking(input: &'a mut Input, host: &'a mut dyn Host, dialect: Dialect) -> Self {
        Self {
            input,
            host,
            pending: Vec::new(),
            dialect,
            word_at: None,
            alias_at: None,
            keeps: false,
            endless: None,
            header: 0,
            respelled: Vec::new(),
            inside: false,
            unended: false,
            context: Mode::Word,
            scanning: false,
            bounded: false,
            broken: None,
            hides: false,
            replaces: false,
        }
    }

    /// A parser whose words are only their source, to print commands.
    pub fn keeping(input: &'a mut Input, host: &'a mut dyn Host) -> Self {
        Self {
            keeps: true,
            endless: None,
            ..Self::new(input, host)
        }
    }

    /// A word that began at `start` and ends here, or its source.
    fn finish(&self, start: usize, parts: Vec<Part>) -> Word {
        self.finish_at(start, self.input.pos, parts)
    }

    fn finish_at(&self, start: usize, end: usize, parts: Vec<Part>) -> Word {
        Word(if self.keeps {
            raw(&self.spelled(start, end))
        } else {
            parts
        })
    }

    /// The source between two places as the shell shows it, where `$'...'` is
    /// the text that it stands for, in single quotes.
    fn spelled(&self, start: usize, end: usize) -> Bytes {
        let mut text = Vec::new();
        let mut at = start;
        for (part, new) in &self.respelled {
            if part.start >= at && part.end <= end {
                text.extend(self.input.between(at, part.start));
                text.extend(new);
                at = part.end;
            }
        }
        text.extend(self.input.between(at, end));
        text
    }

    /// Remember what the source since `start` shows as. Text can be read
    /// twice, and the last time counts.
    fn respell(&mut self, start: usize, end: usize, new: Bytes) {
        while self
            .respelled
            .pop_if(|(part, _)| part.end > start)
            .is_some()
        {}
        self.respelled.push((start..end, new));
    }

    fn at(&mut self, n: usize) -> Option<u8> {
        self.input.at(self.host, n)
    }
    fn raw(&mut self, n: usize) -> Option<u8> {
        self.input.raw(self.host, n)
    }
    fn skip(&mut self, n: usize) {
        self.input.advance(n);
    }

    fn fail<T>(&self, message: impl Into<Bytes>) -> Parsed<T> {
        Err(SyntaxError {
            line: self.input.line,
            message: message.into(),
            reasons: Vec::new(),
            light: false,
            in_quotes: false,
            source: None,
        })
    }

    fn unclosed<T>(&self, line: usize, close: char) -> Parsed<T> {
        Err(SyntaxError {
            line,
            message: [UNCLOSED, format!(" matching `{close}'").as_bytes()].concat(),
            reasons: Vec::new(),
            light: false,
            in_quotes: true,
            source: None,
        })
    }

    /// Report the token at the current position.
    fn unexpected<T>(&mut self) -> Parsed<T> {
        self.skip_blank();
        let line = self.input.line;
        let start = self.input.pos;
        let Some(first) = self.at(0) else {
            return Err(SyntaxError {
                line,
                message: AT_END.to_vec(),
                reasons: Vec::new(),
                light: false,
                in_quotes: false,
                source: None,
            });
        };
        let mut message = UNEXPECTED.to_vec();
        if first == b'\n' {
            message.extend(b"newline");
        } else if ends_word(first) {
            let len = self.operator().map_or(1, str::len);
            self.skip(len);
            message.extend(self.input.slice(start));
        } else {
            self.word(Mode::Word)?;
            message.extend(self.input.slice(start));
        }
        message.push(b'\'');
        Err(SyntaxError {
            line,
            message,
            reasons: Vec::new(),
            light: false,
            in_quotes: false,
            source: Some(self.input.line_around(start).to_vec()),
        })
    }

    fn nest(&self) -> Parsed<()> {
        if self.host.deep() {
            return self.fail("syntax error: commands are nested too deeply");
        }
        Ok(())
    }

    /// Skip blanks and a comment.
    fn skip_blank(&mut self) {
        let blanks = self.input.run(0, |b| matches!(b, b' ' | b'\t'));
        if blanks > 0 {
            self.skip(blanks);
        }
        if self.input.peek().is_some_and(|b| b != b'\\' && b != b'#') {
            return;
        }
        while let Some(b' ' | b'\t') = self.at(0) {
            self.skip(1);
        }
        if self.at(0) == Some(b'#') && !self.dialect.no_comments {
            while self.raw(0).is_some_and(|b| b != b'\n') {
                self.skip(1);
            }
        }
    }

    /// The operator at the current position, the longest one first.
    fn operator(&mut self) -> Option<&'static str> {
        static OPERATORS: [&str; 23] = [
            "<<<", ";;&", "&>>", "&>", "|&", // Only bash has these five.
            "<<-", "&&", "||", ";;", ";&", "<<", ">>", "<&", ">&", "<>", ">|", "&", "|", ";", "<",
            ">", "(", ")",
        ];
        let first = self.at(0)?;
        if !ends_word(first) {
            return None;
        }
        let skipped = if self.dialect.bash { 0 } else { 5 };
        let operators = OPERATORS[skipped..].iter().copied();
        operators
            .filter(|op| op.as_bytes()[0] == first)
            // A byte is examined only after the one before it matched.
            .find(|op| (1..op.len()).all(|i| self.at(i) == Some(op.as_bytes()[i])))
    }

    fn take(&mut self, operator: &str) -> bool {
        self.skip_blank();
        let found = self.at(0) == operator.bytes().next() && self.operator() == Some(operator);
        if found {
            self.skip(operator.len());
        }
        found
    }

    /// The reserved word at the current position.
    fn keyword(&mut self) -> Option<&'static str> {
        self.skip_blank();
        self.at(0)?;
        let spot = self.input.spot();
        match self.word_at {
            Some((at, word)) if at == spot => return word,
            _ => {}
        }
        let word = self.find_keyword();
        // The search can join lines.
        self.word_at = Some((self.input.spot(), word));
        word
    }

    fn find_keyword(&mut self) -> Option<&'static str> {
        // The last of these is `time`, which `pipeline` looks for.
        let own = if self.dialect.bash { 4 } else { 0 };
        let mut words = KEYWORDS[..COMMON + own].iter().copied();
        let len = self.input.run(0, |b| b != b'\\' && !ends_word(b));
        if self.raw(len) == Some(b'\\') {
            // The word can go on with the next line.
            return words.find(|word| self.is_word(word));
        }
        let text = self.input.text_at(0, len);
        let first = text.first();
        words.find(|word| word.as_bytes().first() == first && word.as_bytes() == text)
    }

    /// Whether this word is at the current position.
    fn is_word(&mut self, word: &str) -> bool {
        self.is_at(0, word.as_bytes()) && self.at(word.len()).is_none_or(ends_word)
    }

    fn expect(&mut self, word: &str) -> Parsed<()> {
        self.skip_blank();
        if !self.is_word(word) {
            return self.unexpected();
        }
        self.skip(word.len());
        Ok(())
    }

    fn newline(&mut self) -> Parsed<bool> {
        self.skip_blank();
        if self.at(0) != Some(b'\n') {
            return Ok(false);
        }
        self.skip(1);
        self.here_documents()?;
        Ok(true)
    }

    fn newlines(&mut self) -> Parsed<()> {
        while self.newline()? {}
        Ok(())
    }

    /// Skip the blank lines before a command. A line can be blank because its
    /// alias has no text, or only a comment.
    fn linebreak(&mut self) -> Parsed<()> {
        while self.newline()? || self.aliases() && self.at(0) == Some(b'\n') {}
        Ok(())
    }

    /// The commands up to a newline, if the input has not ended.
    pub fn complete_command(&mut self) -> Parsed<Option<List>> {
        self.input.start_command();
        let found = self.commands_of_line();
        self.tell_strings();
        found
    }

    fn tell_strings(&mut self) {
        for (line, text) in self.input.strings.drain(..) {
            self.host.found_string(line, &text);
        }
    }

    fn commands_of_line(&mut self) -> Parsed<Option<List>> {
        self.skip_blank();
        if self.at(0).is_none() {
            return Ok(None);
        }
        let mut list = List::new();
        while !self.newline()? {
            if self.at(0).is_none() {
                self.here_documents()?;
                break;
            }
            if self.aliases() && matches!(self.at(0), None | Some(b'\n')) {
                continue;
            }
            let separated = self.item(&mut list)?;
            if !separated && !matches!(self.at(0), None | Some(b'\n')) {
                return self.unexpected();
            }
        }
        if self.input.is_split() {
            return self.fail("syntax error: a command of the history ends before its text does");
        }
        Ok(Some(list))
    }

    /// Parse an and-or list and its separator, which need not be there.
    fn item(&mut self, list: &mut List) -> Parsed<bool> {
        self.skip_blank();
        let start = self.input.pos;
        let and_or = self.and_or()?;
        let first = &and_or.first;
        let plain = !self.dialect.bash || !first.bang && first.timed.is_none();
        let text = if and_or.rest.is_empty() && plain {
            first.text.clone()
        } else {
            self.job_text(start)
        };
        self.skip_blank();
        let operator = self.operator();
        let separated = matches!(operator, Some(";" | "&"));
        if separated {
            self.skip(1);
        }
        make_room(&mut list.0);
        list.0.push(Item {
            and_or,
            background: operator == Some("&"),
            text,
        });
        Ok(separated)
    }

    /// Commands up to a closing token, which stays.
    fn commands(&mut self) -> Parsed<List> {
        self.nest()?;
        let mut list = List::new();
        loop {
            self.linebreak()?;
            let closes = matches!(self.operator(), Some(")" | ";;" | ";&" | ";;&"))
                || matches!(
                    self.keyword(),
                    Some("}" | "do" | "done" | "elif" | "else" | "esac" | "fi" | "then")
                );
            if closes || self.at(0).is_none() {
                return Ok(list);
            }
            if !self.item(&mut list)? && !self.newline()? {
                return Ok(list);
            }
        }
    }

    /// Commands where the grammar requires at least one.
    fn some_commands(&mut self) -> Parsed<List> {
        let list = self.commands()?;
        if list.0.is_empty() {
            return self.unexpected();
        }
        Ok(list)
    }

    fn and_or(&mut self) -> Parsed<AndOr> {
        let first = self.pipeline()?;
        let mut rest = Vec::new();
        loop {
            self.skip_blank();
            let and = match self.operator() {
                Some("&&") => true,
                Some("||") => false,
                _ => return Ok(AndOr { first, rest }),
            };
            self.skip(2);
            self.linebreak()?;
            make_room(&mut rest);
            rest.push((and, self.pipeline()?));
        }
    }

    /// The source since `start`, for messages about the job. That of bash is
    /// the whole command in a layout of its own, which only a message makes.
    fn job_text(&self, start: usize) -> Rc<[u8]> {
        let source = self.input.slice(start);
        if self.dialect.bash {
            source.trim_ascii().into()
        } else {
            first_line(source)
        }
    }

    fn pipeline(&mut self) -> Parsed<Pipeline> {
        self.skip_blank();
        let mut start = self.input.pos;
        self.aliases();
        let (mut bang, mut banged) = (false, false);
        let mut timed = None;
        loop {
            if self.keyword() == Some("!") {
                self.skip(1);
                bang = !bang;
                banged = true;
            } else if self.dialect.bash && self.is_word("time") {
                let next = 4 + self.input.run(4, |b| b == b' ' || b == b'\t');
                if self.dialect.time_command && self.at(next) == Some(b'-') {
                    break;
                }
                self.skip(4);
                self.skip_blank();
                let mut standard = self.is_word("-p");
                if standard {
                    self.skip(2);
                    self.skip_blank();
                }
                if self.is_word("--") {
                    // The end of the options asks for the format of POSIX too.
                    self.skip(2);
                    standard = true;
                }
                timed = Some(standard);
            } else {
                break;
            }
        }
        self.skip_blank();
        if self.dialect.bash {
            start = self.input.pos;
        }
        // bash allows both words alone.
        let alone = self.dialect.bash
            && (banged || timed.is_some())
            && matches!(self.at(0), None | Some(b'\n' | b';'));
        let mut commands = vec![if alone {
            Command {
                line: self.input.line,
                end: self.input.line,
                kind: Kind::Simple(Simple::default()),
                redirects: Vec::new(),
                text: None,
            }
        } else {
            self.command()?
        }];
        loop {
            if self.take("|&") {
                if let Some(command) = commands.last_mut() {
                    let word = Word(if self.keeps {
                        raw(b"1")
                    } else {
                        vec![Part::Lit(b"1".to_vec())]
                    });
                    make_room(&mut command.redirects);
                    command.redirects.push(Redirect {
                        fd: Some(2),
                        variable: None,
                        target: Target::Duplicate { word, output: true },
                    });
                }
            } else if !self.take("|") {
                break;
            }
            self.linebreak()?;
            make_room(&mut commands);
            commands.push(self.command()?);
        }
        // Nearly always the text is that of the only command.
        let source = self.input.slice(start).trim_ascii();
        let own = commands[0].text.as_ref().filter(|text| text[..] == *source);
        let text = own.cloned().unwrap_or_else(|| self.job_text(start));
        Ok(Pipeline {
            bang,
            timed,
            commands,
            text,
        })
    }

    /// Replace aliases at a command name, and report whether there were any.
    fn aliases(&mut self) -> bool {
        let mut any = false;
        loop {
            self.skip_blank();
            if self.alias_at == Some(self.input.spot()) || self.keyword().is_some() {
                return any;
            }
            let mut len = 0;
            while let Some(b) = self.at(len) {
                if ends_word(b) {
                    break;
                }
                if b"'\"\\$`=/".contains(&b) {
                    self.alias_at = Some(self.input.spot());
                    return any;
                }
                len += self.input.run(len, is_plain).max(1);
            }
            if len == 0 || !self.input.expand_alias(self.host, len) {
                self.alias_at = Some(self.input.spot());
                return any;
            }
            any = true;
        }
    }

    fn command(&mut self) -> Parsed<Command> {
        self.nest()?;
        let aliased = self.aliases();
        let line = self.input.line;
        let whole = self.input.pos;
        let kind = if let Some(word) = self.keyword() {
            match word {
                "{" => {
                    self.skip(1);
                    let body = self.some_commands()?;
                    self.expect("}")?;
                    Kind::Brace(body)
                }
                "for" | "select" => self.for_loop(word)?,
                "function" => {
                    self.skip(word.len());
                    self.skip_blank();
                    let start = self.input.pos;
                    if self.word(Mode::Word)?.is_empty() {
                        return self.unexpected();
                    }
                    let name = self.input.slice(start).to_vec();
                    let end = self.input.pos;
                    if self.take("(") && !self.take(")") {
                        // They can belong to a subshell, which is the body.
                        self.input.pos = end;
                    }
                    return self.function(line, name);
                }
                "coproc" => self.coprocess()?,
                "case" => self.case()?,
                "[[" => Kind::Test(self.test()?),
                "if" => self.conditional()?,
                "while" | "until" => {
                    self.skip(word.len());
                    let condition = self.some_commands()?;
                    let body = self.do_group()?;
                    Kind::Loop {
                        until: word == "until",
                        condition,
                        body,
                    }
                }
                _ => return self.unexpected(),
            }
        } else if let Some(kind) = self.arithmetic_command()? {
            kind
        } else if self.take("(") {
            let endless = self.endless.take();
            let body = self.subshell();
            Kind::Subshell(body.map_err(|error| self.or_endless(error, endless))?)
        } else {
            return self.simple(line, aliased);
        };
        let text = match &kind {
            Kind::Arith(_) if self.keeps => Some(self.spelled(whole, self.input.pos)),
            Kind::Arith(_) | Kind::Test(_) | Kind::Subshell(_) => {
                Some(self.input.slice(whole).to_vec())
            }
            Kind::For { .. } | Kind::Case { .. } => Some(self.spelled(whole, self.header)),
            Kind::Count { .. } => Some(Vec::new()),
            _ => None,
        };
        let text = text.filter(|_| self.dialect.bash).map(|text| match kind {
            Kind::Case { .. } => [&text[..], b" "].concat().into(),
            _ => text.into(),
        });
        // `LINENO` in these is where they end.
        let line = match kind {
            Kind::Arith(_) | Kind::Test(_) | Kind::Subshell(_) => self.input.line,
            _ => line,
        };
        let end = self.input.line;
        let mut redirects = Vec::new();
        while let Some(redirect) = self.redirect()? {
            make_room(&mut redirects);
            redirects.push(redirect);
        }
        Ok(Command {
            line,
            end,
            kind,
            redirects,
            text,
        })
    }

    /// The rest of `(commands)`.
    fn subshell(&mut self) -> Parsed<List> {
        let body = self.some_commands()?;
        if !self.take(")") {
            return self.unexpected();
        }
        Ok(body)
    }

    /// `((expression))`, or nothing if this is not one.
    fn arithmetic_command(&mut self) -> Parsed<Option<Kind>> {
        if !self.dialect.bash || self.at(0) != Some(b'(') || self.at(1) != Some(b'(') {
            return Ok(None);
        }
        Ok(self.arithmetic(2)?.map(Kind::Arith))
    }

    /// Whether a compound command starts here.
    fn is_compound(&mut self) -> bool {
        let keyword = matches!(
            self.keyword(),
            Some("{" | "[[" | "case" | "for" | "if" | "until" | "while" | "select")
        );
        keyword || self.operator() == Some("(")
    }

    fn coprocess(&mut self) -> Parsed<Kind> {
        self.skip(6);
        self.skip_blank();
        let mut name = b"COPROC".to_vec();
        if !self.is_compound() {
            // The first word is a name if a compound command follows it.
            let mark = self.input.mark();
            let start = self.input.pos;
            let word = self.word(Mode::Word);
            let first = self.input.slice(start).to_vec();
            if word.is_ok() && is_name(&first) && self.is_compound() {
                name = first;
                self.input.keep(mark);
            } else {
                self.input.rewind(mark);
            }
        }
        let body = Rc::new(self.command()?);
        Ok(Kind::Coprocess { name, body })
    }

    fn do_group(&mut self) -> Parsed<List> {
        if self.dialect.bash && self.keyword() == Some("{") {
            self.skip(1);
            let body = self.some_commands()?;
            self.expect("}")?;
            return Ok(body);
        }
        self.expect("do")?;
        let body = self.some_commands()?;
        self.expect("done")?;
        Ok(body)
    }

    fn conditional(&mut self) -> Parsed<Kind> {
        let mut arms = Vec::new();
        let mut otherwise = None;
        self.skip(2);
        loop {
            let condition = self.some_commands()?;
            self.expect("then")?;
            make_room(&mut arms);
            arms.push((condition, self.some_commands()?));
            if self.keyword() != Some("elif") {
                break;
            }
            self.skip(4);
        }
        if self.keyword() == Some("else") {
            self.skip(4);
            otherwise = Some(self.some_commands()?);
        }
        self.expect("fi")?;
        Ok(Kind::If { arms, otherwise })
    }

    fn for_loop(&mut self, word: &str) -> Parsed<Kind> {
        self.skip(word.len());
        self.skip_blank();
        let menu = word == "select";
        if self.dialect.bash && !menu && self.is_at(0, b"((") {
            return self.count();
        }
        let start = self.input.pos;
        if self.word(Mode::Word)?.is_empty() {
            return self.unexpected();
        }
        let name = self.input.slice(start).to_vec();
        let mut header = self.input.pos;
        let mut words = None;
        if !self.take(";") {
            self.newlines()?;
            if self.keyword() == Some("in") {
                self.skip(2);
                header = self.input.pos;
                let mut list = Vec::new();
                while let Some(word) = self.operand()? {
                    make_room(&mut list);
                    list.push(word);
                    header = self.input.pos;
                }
                words = Some(list);
                if !self.take(";") && !self.newline()? {
                    return self.unexpected();
                }
            }
        }
        self.linebreak()?;
        let body = self.do_group()?;
        self.header = header;
        Ok(Kind::For {
            name,
            words,
            body,
            menu,
        })
    }

    /// The rest of `for ((first; condition; step))`.
    fn count(&mut self) -> Parsed<Kind> {
        let whole = self.input.pos;
        self.skip(2);
        let mut parts: [Vec<Part>; 3] = Default::default();
        for (i, part) in parts.iter_mut().enumerate() {
            while matches!(self.at(0), Some(b' ' | b'\t')) {
                self.skip(1);
            }
            let start = self.input.pos;
            *part = self.word(Mode::Count)?;
            if self.keeps {
                *part = raw(&self.spelled(start, self.input.pos));
            }
            let end: &[u8] = if i < 2 { b";" } else { b"))" };
            if !self.is_at(0, end) {
                return self.count_error(whole);
            }
            self.skip(end.len());
        }
        self.take(";");
        self.linebreak()?;
        let body = self.do_group()?;
        Ok(Kind::Count { parts, body })
    }

    /// Report what is wrong in `((...))` that is not three expressions.
    fn count_error<T>(&mut self, whole: usize) -> Parsed<T> {
        let line = self.input.line;
        let more = self.at(0) == Some(b';');
        while self.at(0) == Some(b';') {
            self.skip(1);
            self.word(Mode::Count)?;
        }
        if !self.is_at(0, b"))") {
            self.skip(1);
            self.skip_blank();
            let next = self.at(0).map_or(b'\n', |b| b);
            let near = if next == b'\n' { b')' } else { next };
            let source = Some(self.input.line_around(whole).to_vec());
            let failed = self.fail([&b"syntax error near `"[..], &[near], b"'"].concat());
            return failed.map_err(|error| SyntaxError { source, ..error });
        }
        self.skip(2);
        let reason: &[u8] = if more {
            b"syntax error: `;' unexpected"
        } else {
            b"syntax error: arithmetic expression required"
        };
        let text = [b"syntax error: `", self.input.slice(whole), b"'"].concat();
        self.fail(text).map_err(|mut error| {
            error.line = line;
            error.reasons.push((line, reason.to_vec()));
            error
        })
    }

    fn case(&mut self) -> Parsed<Kind> {
        self.skip(4);
        let Some(word) = self.operand()? else {
            return self.unexpected();
        };
        self.newlines()?;
        self.expect("in")?;
        let header = self.input.pos;
        let mut arms = Vec::new();
        loop {
            self.newlines()?;
            if self.keyword() == Some("esac") {
                break;
            }
            self.take("(");
            let mut patterns = Vec::new();
            loop {
                let Some(pattern) = self.operand()? else {
                    return self.unexpected();
                };
                make_room(&mut patterns);
                patterns.push(pattern);
                if !self.take("|") {
                    break;
                }
            }
            if !self.take(")") {
                return self.unexpected();
            }
            let body = self.commands()?;
            let end = if self.take(";&") {
                Some(ArmEnd::Continue)
            } else if self.take(";;&") {
                Some(ArmEnd::Test)
            } else {
                self.take(";;").then_some(ArmEnd::Leave)
            };
            let ended = end.is_some();
            make_room(&mut arms);
            arms.push(Arm {
                patterns,
                body,
                end: end.unwrap_or(ArmEnd::Leave),
            });
            if !ended {
                break;
            }
        }
        self.expect("esac")?;
        self.header = header;
        Ok(Kind::Case { word, arms })
    }

    /// The expression of `[[ ... ]]`.
    fn test(&mut self) -> Parsed<Condition> {
        let line = self.input.line;
        self.skip(2);
        let condition = self.any_of()?;
        if !self.ends_test() {
            return self.test_error(Needs::End, line);
        }
        self.skip(2);
        Ok(condition)
    }

    fn ends_test(&mut self) -> bool {
        self.skip_blank();
        self.is_at(0, b"]]") && self.at(2).is_none_or(ends_word)
    }

    fn any_of(&mut self) -> Parsed<Condition> {
        let first = self.all_of()?;
        let mut list = vec![first];
        while self.take("||") {
            make_room(&mut list);
            list.push(self.all_of()?);
        }
        Ok(single(list).unwrap_or_else(Condition::Any))
    }

    fn all_of(&mut self) -> Parsed<Condition> {
        let first = self.term()?;
        let mut list = vec![first];
        while self.take("&&") {
            make_room(&mut list);
            list.push(self.term()?);
        }
        Ok(single(list).unwrap_or_else(Condition::All))
    }

    fn term(&mut self) -> Parsed<Condition> {
        let mut negated = false;
        self.newlines()?;
        while self.at(0) == Some(b'!') && self.at(1).is_none_or(ends_word) {
            self.skip(1);
            negated = !negated;
            self.newlines()?;
        }
        let condition = if self.take("(") {
            self.nest()?;
            let line = self.input.line;
            let condition = self.any_of().map_err(|mut error| {
                error.reasons.push((line, b"expected `)'".to_vec()));
                error
            })?;
            if !self.take(")") {
                return self.test_error(Needs::Parenthesis, line);
            }
            self.newlines()?;
            if self.keeps {
                Condition::Group(Box::new(condition))
            } else {
                condition
            }
        } else {
            self.primary()?
        };
        Ok(if negated {
            Condition::Not(Box::new(condition))
        } else {
            condition
        })
    }

    fn primary(&mut self) -> Parsed<Condition> {
        const UNARY: &[u8] = b"abcdefghknoprstuvwxzGLNORS";
        const BINARY: [&str; 15] = [
            "=", "==", "!=", "=~", "<", ">", "-eq", "-ne", "-lt", "-le", "-gt", "-ge", "-nt",
            "-ot", "-ef",
        ];
        let line = self.input.line;
        if self.ends_test() {
            return self.test_error(Needs::Expression, line);
        }
        let start = self.input.pos;
        let mut left = self.word(Mode::Word)?;
        if left.is_empty() {
            return self.test_error(Needs::Expression, line);
        }
        mark_tildes(&mut left, false);
        let source = self.input.slice(start);
        let left = self.finish(start, left);
        {
            if let [b'-', operator] = source[..] {
                if UNARY.contains(&operator) {
                    let word = self.test_operand("unary", Mode::Word)?;
                    self.newlines()?;
                    return Ok(Condition::Unary { operator, word });
                }
            }
        }
        self.skip_blank();
        let operator = BINARY.into_iter().find(|operator| {
            // `<` needs no blanks around it.
            let alone = operator.bytes().all(ends_word);
            self.is_at(0, operator.as_bytes())
                && (alone || self.at(operator.len()).is_none_or(ends_word))
        });
        let Some(operator) = operator else {
            let ends = matches!(self.operator(), Some("&&" | "||" | ")")) || self.ends_test();
            if !ends {
                return self.test_error(Needs::Operator, line);
            }
            return Ok(Condition::Unary {
                operator: b'n',
                word: left,
            });
        };
        self.skip(operator.len());
        let mode = match operator {
            "=" | "==" | "!=" => Mode::Pattern,
            "=~" => Mode::Regex,
            _ => Mode::Word,
        };
        let right = self.test_operand("binary", mode)?;
        self.newlines()?;
        Ok(Condition::Binary {
            operator,
            left,
            right,
        })
    }

    fn test_operand(&mut self, operator: &'static str, mode: Mode) -> Parsed<Word> {
        let line = self.input.line;
        if self.ends_test() {
            return self.test_error(Needs::Operand(operator), line);
        }
        let start = self.input.pos;
        let mut parts = self.word(mode).map_err(|mut error| {
            if error.message.starts_with(UNCLOSED) {
                let reason = format!("unexpected argument to conditional {operator} operator");
                let message = std::mem::replace(&mut error.message, reason.into());
                error.reasons.push((error.line, message));
                error.line = self.input.line;
            }
            error
        })?;
        if parts.is_empty() {
            return self.test_error(Needs::Operand(operator), line);
        }
        mark_tildes(&mut parts, false);
        Ok(self.finish(start, parts))
    }

    /// Report the token here, which `[[` cannot have. The first message names
    /// a line.
    fn test_error<T>(&mut self, needs: Needs, line: usize) -> Parsed<T> {
        self.skip_blank();
        let ends = matches!(needs, Needs::Parenthesis) && self.ends_test();
        let word = !ends && self.at(0).is_some_and(|b| !ends_word(b));
        let unexpected = self.unexpected::<T>();
        let Err(mut error) = unexpected else {
            return unexpected;
        };
        let Some(token) = error.message.strip_prefix(UNEXPECTED) else {
            let reason = match needs {
                Needs::Expression => "unexpected token `EOF' in conditional command",
                Needs::Parenthesis => "unexpected token `EOF', expected `)'",
                _ => "unexpected EOF while looking for `]]'",
            };
            error.reasons.push((line, reason.into()));
            return Err(error);
        };
        let token = token.to_vec();
        let quoted = |before: &str, after: &str| {
            Some([before.as_bytes(), b" `", &token, after.as_bytes()].concat())
        };
        let reason = match (needs, word) {
            (Needs::Expression, true) => None,
            (Needs::Expression, _) => quoted("unexpected token", " in conditional command"),
            (Needs::Operator, true) => Some(b"conditional binary operator expected".to_vec()),
            (Needs::Operator, _) => {
                quoted("unexpected token", ", conditional binary operator expected")
            }
            (Needs::Operand(kind), _) => quoted(
                "unexpected argument",
                &format!(" to conditional {kind} operator"),
            ),
            (Needs::Parenthesis, true) => Some(b"expected `)'".to_vec()),
            (Needs::Parenthesis, _) => quoted("unexpected token", ", expected `)'"),
            (Needs::End, true) => Some(b"syntax error in conditional expression".to_vec()),
            (Needs::End, _) => quoted(
                "syntax error in conditional expression: unexpected token",
                "",
            ),
        };
        error.reasons.extend(reason.map(|reason| (line, reason)));
        // The word has been read, and another token with it.
        let near = self.input.text_before(self.input.pos);
        error.message = [b"syntax error near `", near, b"'"].concat();
        Err(error)
    }

    /// Parse a simple command. The line that it has, as for `LINENO`, is where
    /// its first token ends, or the one after that if the first is a word.
    fn simple(&mut self, start_line: usize, aliased: bool) -> Parsed<Command> {
        let (mut line, mut tokens) = (start_line, 0);
        let mut simple = Simple::default();
        let mut redirects = Vec::new();
        let whole = self.input.pos;
        // Whether the command is still `export`, `readonly`, `local`, or `command`.
        let mut declares = false;
        let mut end = whole;
        loop {
            self.skip_blank();
            if tokens < 2 && self.at(0).is_some() {
                line = self.input.line;
            }
            if let Some(redirect) = self.redirect()? {
                make_room(&mut redirects);
                redirects.push(redirect);
                end = self.input.pos;
                if tokens == 0 {
                    line = self.input.line;
                }
                // The operator is one, and the word is another.
                tokens += 2;
                continue;
            }
            tokens += 1;
            if self.input.after_alias()
                || simple.words.is_empty()
                    && !(simple.assignments.is_empty() && redirects.is_empty())
            {
                self.aliases();
            }
            if simple.words.is_empty() || declares {
                if let Some(assignment) = self.assignment(declares)? {
                    if simple.words.is_empty() {
                        make_room(&mut simple.assignments);
                        simple.assignments.push(assignment);
                    } else {
                        simple.words.push(Argument::Assignment(assignment.into()));
                    }
                    end = self.input.pos;
                    if tokens < 3 {
                        line = self.input.line;
                        tokens = 3;
                    }
                    continue;
                }
            }
            let start = self.input.pos;
            let mut parts = self.word(Mode::Word)?;
            if parts.is_empty() {
                break;
            }
            end = self.input.pos;
            if tokens == 2 {
                line = self.input.line;
            }
            if simple.words.is_empty()
                && simple.assignments.is_empty()
                && redirects.is_empty()
                && self.take("(")
            {
                let name = self.input.between(start, end).to_vec();
                if !self.take(")") {
                    return self.unexpected();
                }
                return self.function(start_line, name);
            }
            if declares || simple.words.len() < 2 {
                let plain = match &parts[..] {
                    [Part::Lit(text)] => &text[..],
                    _ => b"",
                };
                let first = simple.words.is_empty();
                declares = match plain {
                    b"export" | b"readonly" | b"local" => declares || first,
                    b"declare" | b"typeset" if self.dialect.bash => declares || first,
                    b"command" => first,
                    b"builtin" if self.dialect.bash => first,
                    _ => declares && is_declaration(&simple.words),
                };
            }
            if self.dialect.braces {
                parts = braces::parse(parts);
            }
            mark_tildes(&mut parts, false);
            if self.dialect.tildes {
                mark_value_tilde(&mut parts);
            }
            let word = self.finish_at(start, end, parts);
            simple.words.push(Argument::Word(word));
        }
        if simple.words.is_empty()
            && simple.assignments.is_empty()
            && redirects.is_empty()
            && !aliased
        {
            return self.unexpected();
        }
        let text = self
            .dialect
            .bash
            .then(|| self.input.between(whole, end).into());
        Ok(Command {
            line,
            end: line,
            kind: Kind::Simple(simple),
            redirects,
            text,
        })
    }

    /// `NAME=value`, where nothing up to the equals sign is quoted. In an
    /// operand, a value with alternatives in braces makes ordinary words.
    fn assignment(&mut self, operand: bool) -> Parsed<Option<Assignment>> {
        let mut len = 0;
        while self.at(len).is_some_and(name_byte) {
            len += self.input.run(len, name_byte).max(1);
        }
        if len == 0 || self.at(0).is_some_and(|b| b.is_ascii_digit()) {
            return Ok(None);
        }
        let bash = self.dialect.bash;
        let start = self.input.pos;
        let mark = match self.at(len) {
            Some(b'=') => None,
            Some(b'+') if bash && self.at(len + 1) == Some(b'=') => None,
            Some(b'[') if bash => Some(self.input.mark()),
            _ => return Ok(None),
        };
        let mark = match mark {
            None if operand && self.dialect.braces => Some(self.input.mark()),
            mark => mark,
        };
        self.skip(len);
        let name = self.input.slice(start).to_vec();
        let subscript = if self.at(0) == Some(b'[') {
            self.subscript()
        } else {
            Some(None)
        };
        let end = self.input.pos;
        let append = self.at(0) == Some(b'+') && self.at(1) == Some(b'=');
        let found = subscript.filter(|_| append || self.at(0) == Some(b'='));
        let Some(subscript) = found else {
            mark.into_iter().for_each(|mark| self.input.rewind(mark));
            return Ok(None);
        };
        self.skip(1 + usize::from(append));
        let value = if bash && self.at(0) == Some(b'(') {
            let member = subscript.as_ref();
            let member = member.map(|_| self.input.between(start, end).into());
            self.array(member)?
        } else {
            let start = self.input.pos;
            let mut parts = self.word(Mode::Word)?;
            if operand && self.dialect.braces && braces::has_any(&parts) {
                mark.into_iter().for_each(|mark| self.input.rewind(mark));
                return Ok(None);
            }
            // The value has tilde prefixes at its start and after each colon.
            mark_tildes_at(&mut parts, true, true);
            Assigned::Word(self.finish(start, parts))
        };
        mark.into_iter().for_each(|mark| self.input.keep(mark));
        Ok(Some(Assignment {
            name,
            subscript,
            append,
            value,
        }))
    }

    /// The subscript at a bracket, if it is one.
    fn subscript(&mut self) -> Option<Option<Vec<Part>>> {
        self.skip(1);
        let start = self.input.pos;
        let parts = self.word(Mode::Index).ok()?;
        if !self.keeps {
            return Some(Some(parts));
        }
        Some(Some(raw(&self.spelled(start, self.input.pos - 1))))
    }

    /// The elements between the parentheses of `a=(...)`.
    fn array(&mut self, member: Option<Rc<[u8]>>) -> Parsed<Assigned> {
        let line = self.input.line;
        self.skip(1);
        let mut elements = Vec::new();
        // The elements as they are written, with one blank between them.
        let mut source = b"(".to_vec();
        let mut start = self.input.pos;
        loop {
            if !elements.is_empty() {
                source.extend(self.spelled(start, self.input.pos));
            }
            self.newlines()?;
            start = self.input.pos;
            let Some(b) = self.at(0) else {
                return self.unclosed(line, ')').map_err(lighter);
            };
            if b == b')' {
                self.skip(1);
                source.push(b')');
                return Ok(Assigned::Array {
                    elements,
                    source: source.into(),
                    member,
                });
            }
            if !elements.is_empty() {
                source.push(b' ');
            }
            if b == b'[' {
                let mark = self.input.mark();
                let subscript = self.subscript().flatten();
                let append = self.at(0) == Some(b'+') && self.at(1) == Some(b'=');
                let assigned = append || self.at(0) == Some(b'=');
                if let Some(subscript) = subscript.filter(|_| assigned) {
                    self.input.keep(mark);
                    self.skip(1 + usize::from(append));
                    let start = self.input.pos;
                    let mut parts = self.word(Mode::Word)?;
                    mark_tildes_at(&mut parts, true, true);
                    elements.push(Element::Keyed {
                        subscript,
                        append,
                        value: self.finish(start, parts),
                    });
                    continue;
                }
                self.input.rewind(mark);
            }
            match self.operand()? {
                Some(word) => elements.push(Element::Word(word)),
                None => return self.unexpected().map_err(lighter),
            }
        }
    }

    fn function(&mut self, line: usize, name: Bytes) -> Parsed<Command> {
        self.linebreak()?;
        if !self.is_compound() {
            return self.unexpected();
        }
        let start = self.input.pos;
        let waiting = self.pending.len();
        let mut body = self.command()?;
        // Its redirections are part of the call.
        body.end = body.line;
        // In bash only the command that defines it fails.
        if !self.dialect.bash && name.iter().any(|b| b"'\"\\$`".contains(b)) {
            let message = [&b"`"[..], &name, b"': not a valid identifier"].concat();
            let failed = self.fail(message).map_err(lighter);
            return failed.map_err(|error| SyntaxError { line, ..error });
        }
        let source = Rc::new(RefCell::new(Bytes::new()));
        if self.dialect.bash {
            source.borrow_mut().extend(self.input.slice(start));
            for pending in self.pending.iter_mut().skip(waiting) {
                pending.owners.push(source.clone());
            }
        }
        Ok(Command {
            line,
            end: line,
            kind: Kind::Function {
                name,
                body: Rc::new(body),
                source,
            },
            redirects: Vec::new(),
            text: None,
        })
    }

    /// A word that is not a command name or assignment.
    fn operand(&mut self) -> Parsed<Option<Word>> {
        self.skip_blank();
        let start = self.input.pos;
        let mut parts = self.word(Mode::Word)?;
        if self.dialect.braces {
            parts = braces::parse(parts);
        }
        mark_tildes(&mut parts, false);
        Ok((!parts.is_empty()).then(|| self.finish(start, parts)))
    }

    /// Whether `<(` or `>(` is here.
    fn is_process(&mut self) -> bool {
        self.dialect.bash && matches!(self.at(0), Some(b'<' | b'>')) && self.at(1) == Some(b'(')
    }

    /// The length of `{name}` before a redirection, if it is here.
    fn redirect_name(&mut self) -> usize {
        if !self.dialect.bash || self.at(0) != Some(b'{') {
            return 0;
        }
        let mut len = 1;
        while self.at(len).is_some_and(name_byte) {
            len += 1;
        }
        if len > 1 && self.at(len) == Some(b'[') {
            // An element. Its subscript has no blank.
            let mut end = len + 1;
            while self.at(end).is_some_and(|b| !ends_word(b)) && !self.ends_element(end) {
                end += 1;
            }
            if end > len + 1 && self.ends_element(end) {
                len = end + 1;
            }
        }
        let named = len > 1
            && !self.at(1).is_some_and(|b| b.is_ascii_digit())
            && self.at(len) == Some(b'}')
            && matches!(self.at(len + 1), Some(b'<' | b'>'));
        if named {
            len + 1
        } else {
            0
        }
    }

    /// Whether the name in `{name[1]}>file` ends here.
    fn ends_element(&mut self, at: usize) -> bool {
        self.at(at) == Some(b']')
            && self.at(at + 1) == Some(b'}')
            && matches!(self.at(at + 2), Some(b'<' | b'>'))
    }

    /// The word after `&>`, `&>>`, or `<<<`.
    fn bash_redirect(&mut self) -> Parsed<Option<Target>> {
        if !self.dialect.bash {
            return Ok(None);
        }
        let Some(operator @ ("&>" | "&>>" | "<<<")) = self.operator() else {
            return Ok(None);
        };
        self.skip(operator.len());
        let Some(word) = self.operand()? else {
            return self.unexpected();
        };
        Ok(Some(match operator {
            "<<<" => Target::Text(word),
            _ => Target::Both {
                word,
                append: operator == "&>>",
            },
        }))
    }

    fn redirect(&mut self) -> Parsed<Option<Redirect>> {
        self.skip_blank();
        if self.at(0) == Some(b'&') {
            return Ok(self.bash_redirect()?.map(|target| Redirect {
                fd: None,
                variable: None,
                target,
            }));
        }
        let mut variable = None;
        let named = self.redirect_name();
        if named > 0 {
            let start = self.input.pos;
            self.skip(named);
            variable = Some(self.input.slice(start)[1..named - 1].to_vec());
        }
        let mut digits = 0;
        while self.at(digits).is_some_and(|b| b.is_ascii_digit()) {
            digits += 1;
        }
        if !matches!(self.at(digits), Some(b'<' | b'>')) || digits == 0 && self.is_process() {
            return Ok(None);
        }
        let start = self.input.pos;
        self.skip(digits);
        // Too large a number is a closed descriptor.
        let fd = (digits > 0).then(|| {
            std::str::from_utf8(self.input.slice(start))
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(i32::MAX)
        });
        if let Some(target) = self.bash_redirect()? {
            return Ok(Some(Redirect {
                fd,
                variable,
                target,
            }));
        }
        let Some(operator) = self.operator() else {
            return Ok(None);
        };
        self.skip(operator.len());
        self.skip_blank();
        if operator.starts_with("<<") {
            let line = self.input.line;
            let Some((delimiter, quoted)) = self.delimiter()? else {
                return self.unexpected();
            };
            let (written, end) = match self.keeps {
                true if quoted => (crate::quote::single(&delimiter), delimiter.clone()),
                true => (delimiter.clone(), delimiter.clone()),
                false => Default::default(),
            };
            let body = Rc::new(OnceCell::new());
            self.pending.push(Pending {
                delimiter,
                quoted,
                strip: operator == "<<-",
                line,
                body: body.clone(),
                owners: Vec::new(),
            });
            return Ok(Some(Redirect {
                fd,
                variable,
                target: Target::Here {
                    body,
                    delimiter: written,
                    end,
                    strip: operator == "<<-",
                },
            }));
        }
        let Some(word) = self.operand()? else {
            return self.unexpected();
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
        Ok(Some(Redirect {
            fd,
            variable,
            target,
        }))
    }

    /// A here-document's delimiter, where only quotes are special.
    fn delimiter(&mut self) -> Parsed<Option<(Bytes, bool)>> {
        let mut text = Vec::new();
        let mut quoted = false;
        let start = self.input.pos;
        while let Some(b) = self.at(0).filter(|&b| !ends_word(b)) {
            self.skip(1);
            match b {
                b'\'' | b'"' => {
                    quoted = true;
                    let line = self.input.line;
                    loop {
                        let Some(c) = self.raw(0) else {
                            return self.unclosed(line, b.into());
                        };
                        self.skip(1);
                        if c == b {
                            break;
                        }
                        // Inside double quotes a backslash still escapes these.
                        match self.raw(0).filter(|_| c == b'\\' && b == b'"') {
                            Some(b'\n') => self.skip(1),
                            Some(next) if b"$`\"\\".contains(&next) => {
                                self.skip(1);
                                text.push(next);
                            }
                            _ => text.push(c),
                        }
                    }
                }
                b'$' if self.at(0) == Some(b'\'') => {
                    quoted = true;
                    self.skip(1);
                    text.extend(self.ansi_quoted()?);
                }
                b'$' if self.dialect.bash && self.at(0) == Some(b'"') => {}
                b'\\' => {
                    quoted = true;
                    if let Some(c) = self.raw(0) {
                        self.skip(1);
                        text.push(c);
                    }
                }
                _ => text.push(b),
            }
        }
        Ok((self.input.pos > start).then_some((text, quoted)))
    }

    /// Read the bodies that start after this newline.
    fn here_documents(&mut self) -> Parsed<()> {
        for pending in std::mem::take(&mut self.pending) {
            let first = self.input.line;
            // The newline before the body ends this line.
            let above = first.saturating_sub(1).max(pending.line);
            let mut text = Vec::new();
            let mut continued = false;
            // A line that continues with a backslash, joined, and its start.
            let (mut joined, mut start) = (Vec::new(), 0);
            loop {
                let line = self.input.take_line(self.host);
                let mut last = self.input.line;
                // The end can come in the middle of a line, after a backslash.
                let whole = line.as_ref().filter(|line| line.ends_with(b"\n"));
                let Some(line) = whole else {
                    if self.input.again {
                        // Part of a command must not replace a file.
                        let mut message = b"here-document without its end `".to_vec();
                        message.extend(&pending.delimiter);
                        message.push(b'\'');
                        return Err(SyntaxError {
                            line: pending.line,
                            message,
                            reasons: Vec::new(),
                            light: false,
                            in_quotes: false,
                            source: None,
                        });
                    }
                    if line.is_some() || std::mem::take(&mut self.input.cut) {
                        let line = line.unwrap_or_default();
                        text.extend(line.strip_suffix(b"\\").unwrap_or(&line));
                        if pending.quoted {
                            text.extend(b"\\\n");
                        }
                    } else {
                        last = last.saturating_sub(1);
                    }
                    let mut message = format!(
                        "warning: here-document at line {above} delimited by end-of-file (wanted `"
                    )
                    .into_bytes();
                    message.extend(&pending.delimiter);
                    message.extend(b"')");
                    // A key that interrupts gives the command up.
                    if self.input.failed.is_none() {
                        if !self.scanning {
                            self.host.warn(last.max(pending.line), &message);
                        }
                        self.input.reopen();
                    } else if self.input.is_stdin() {
                        // Of the lines that such a key ends, only one in a
                        // here-document does not count.
                        self.input.line -= 1;
                    }
                    break;
                };
                let mut line = &line[..];
                if pending.strip && !continued {
                    let tabs = line.iter().take_while(|&&b| b == b'\t').count();
                    line = &line[tabs..];
                }
                let body = line.strip_suffix(b"\n").unwrap_or(line);
                if !continued {
                    joined.clear();
                    start = text.len();
                }
                let slashes = body.iter().rev().take_while(|&&b| b == b'\\').count();
                continued = !pending.quoted && slashes % 2 == 1;
                joined.extend_from_slice(&body[..body.len() - usize::from(continued)]);
                if !continued && joined == pending.delimiter {
                    text.truncate(start);
                    break;
                }
                text.extend_from_slice(line);
            }
            for owner in &pending.owners {
                let mut source = owner.borrow_mut();
                source.extend([b"\n", &text[..], &pending.delimiter].concat());
            }
            let part = if self.keeps {
                Part::Raw(text)
            } else if pending.quoted {
                Part::Quoted(text)
            } else {
                let mut input = Input::inner(text, first);
                input.exact = true;
                let word = Parser::new(&mut input, self.host).here_text()?;
                let _ = pending.body.set(word);
                continue;
            };
            // Each body is read once, at the newline after its redirection.
            let _ = pending.body.set(Word(vec![part]));
        }
        Ok(())
    }

    /// The remaining text, as in a here-document.
    pub fn here_text(&mut self) -> Parsed<Word> {
        self.bounded = true;
        let (start, line) = (self.input.pos, self.input.line);
        let parts = match self.word(Mode::Here) {
            // Text with single quotes can be right at another level.
            Err(_) if self.broken.is_some() || self.hides => self.no_end(start, true),
            parts => parts?,
        };
        self.tell_strings();
        Ok(Word(vec![self.string(start, line, true, parts)]))
    }

    /// Text in double quotes with the quote that ends it, or that of a
    /// here-document, which is read again for another compatibility level.
    pub fn again(&mut self, here: bool) -> Vec<Part> {
        self.bounded = true;
        let start = self.input.pos;
        if here {
            let parts = self.word(Mode::Here);
            return parts.unwrap_or_else(|_| self.no_end(start, here));
        }
        let mut parts = Vec::new();
        // A quote that was hidden before can be plain now.
        while self.at(0).is_some() {
            let Ok(more) = self.word(Mode::Double) else {
                return self.no_end(start, here);
            };
            parts.extend(more);
        }
        parts
    }

    /// The error of text that began at `start` with an expansion that has no
    /// end.
    fn no_end(&mut self, start: usize, here: bool) -> Vec<Part> {
        while self.raw(0).is_some() {
            self.skip(1);
        }
        let text = self.input.slice(start);
        let quote: &[u8] = if here { b"" } else { b"\"" };
        vec![no_brace(&[quote, text].concat())]
    }

    /// The rest of a string in double quotes.
    fn double(&mut self) -> Parsed<Part> {
        let outer = (self.hides, self.replaces);
        (self.hides, self.replaces) = (false, false);
        let (start, line) = (self.input.pos, self.input.line);
        let parts = self.word(Mode::Double);
        let part = parts.map(|parts| self.string(start, line, false, parts));
        (self.hides, self.replaces) = outer;
        part
    }

    /// A string that began at `start`, with its source if that can be read in
    /// two ways.
    fn string(&self, start: usize, line: usize, here: bool, parts: Vec<Part>) -> Part {
        let varies = self.dialect.bash && (self.hides || self.replaces);
        if !varies || self.keeps || self.scanning {
            return Part::Double(parts);
        }
        Part::Varying(Rc::new(Varying {
            source: self.input.slice(start).to_vec(),
            line,
            here,
            hiding: self.dialect.hiding,
            hides: self.hides,
            replaces: self.replaces,
            parts,
        }))
    }

    /// The text of `$'...'` up to the quote that ends the input.
    pub fn escapes(&mut self) -> Option<Bytes> {
        self.ansi_quoted().ok()
    }

    /// Read a subscript up to the bracket that ends the input.
    pub fn whole_subscript(&mut self) -> Option<Vec<Part>> {
        let parts = self.word(Mode::Index).ok()?;
        self.at(0).is_none().then_some(parts)
    }

    /// Read input that is a single word.
    pub fn whole_word(&mut self) -> Option<Word> {
        self.only_word(false)
    }

    /// The same for a word whose braces can make several.
    pub fn whole_words(&mut self) -> Option<Word> {
        self.only_word(self.dialect.braces)
    }

    fn only_word(&mut self, braces: bool) -> Option<Word> {
        let mut parts = self.word(Mode::Word).ok()?;
        if braces {
            parts = braces::parse(parts);
        }
        mark_tildes(&mut parts, false);
        self.at(0).is_none().then_some(Word(parts))
    }

    /// Read text to the end its mode gives, which stays for `Word` and is
    /// consumed for the others.
    fn word(&mut self, mode: Mode) -> Parsed<Vec<Part>> {
        let outer = self.context;
        if matches!(
            mode,
            Mode::Word
                | Mode::Double
                | Mode::Here
                | Mode::Pattern
                | Mode::Regex
                | Mode::Arith
                | Mode::Count
        ) {
            self.context = mode;
        }
        let parts = self.word_with(mode, None);
        self.context = outer;
        parts
    }

    /// The same. With `quotes` the text is the rest of a word that has them,
    /// each with what comes after its two ends, and nothing else ends it.
    fn word_with(&mut self, mode: Mode, quotes: Option<&[Range<usize>]>) -> Parsed<Vec<Part>> {
        let opened = self.input.line;
        let begins = self.input.pos;
        let quoted = mode.is_quoted();
        let mut parts = Vec::new();
        let mut depth = 0;
        let mut hidden = false;
        // The `?` of `a ? b : c` whose colon is still to come.
        let mut choices = 0;
        // Whether a brace was text of the subscript.
        let mut braced = false;
        loop {
            let Some(b) = self.at(0) else {
                return match mode {
                    _ if quotes.is_some() => Ok(parts),
                    Mode::Word if depth > 0 => self.unclosed(opened, ')'),
                    Mode::Count => self.unclosed(opened, ')'),
                    Mode::Word | Mode::Here => Ok(parts),
                    Mode::Double => self.unclosed(opened, '"'),
                    Mode::Pattern | Mode::Regex if depth == 0 => Ok(parts),
                    Mode::Arith | Mode::Pattern | Mode::Regex => self.unclosed(opened, ')'),
                    Mode::Index => self.unclosed(opened, '}'),
                    _ => self.unclosed(opened, '}'),
                };
            };
            let within = quotes.map(|quotes| {
                let rest = self.input.rest().1;
                quotes.iter().any(|q| q.start < rest && rest < q.end)
            });
            match (b, mode) {
                (b'\'', _) if within.is_some() => {
                    self.skip(1);
                    push(&mut parts, b);
                }
                (b'\'', Mode::Kept) => return self.paired(mode, begins, parts),
                (b'\'', Mode::QuotedBrace | Mode::HereBrace) => {
                    self.hides = true;
                    if self.dialect.hiding {
                        return self.paired(mode, begins, parts);
                    }
                    self.skip(1);
                    push(&mut parts, b);
                }
                (b'\\', Mode::QuotedBrace | Mode::HereBrace)
                    if self.dialect.hiding && self.raw(1) == Some(b'\'') =>
                {
                    self.skip(2);
                    push_all(&mut parts, b"\\'");
                }
                // Such a dollar sign is not the start of a string.
                (b'$', _) if within == Some(true) && self.at(1) == Some(b'\'') => {
                    self.skip(1);
                    push(&mut parts, b);
                }
                (b'$', _) if within == Some(true) && self.at(1) == Some(b'"') => self.skip(1),
                // The word can end before such an expansion does.
                (b'$', _) if within.is_some() => {
                    let commands = self.at(1) == Some(b'(');
                    self.dollar(mode, &mut parts).map_err(|error| {
                        let start: &[u8] = b"command substitution: ";
                        self.broken = Some(commands.then(|| [start, &error.message].concat()));
                        error
                    })?;
                }
                (b'"', Mode::QuotedBrace | Mode::HereBrace) if within == Some(true) => self.skip(1),
                (b'}', _) | (b'"', Mode::Kept) if within == Some(true) => {
                    self.skip(1);
                    push(&mut parts, b);
                }
                (b'"', Mode::Kept) => {
                    self.skip(1);
                    push(&mut parts, b);
                    parts.extend(self.word(Mode::Double)?);
                    push(&mut parts, b);
                }
                (b'\\', Mode::Kept) if matches!(self.raw(1), Some(b'}' | b'\'')) => {
                    let next = self.raw(1).unwrap_or(b);
                    self.skip(2);
                    push_all(&mut parts, &[b, next]);
                }
                (b'\\', Mode::Kept) if self.raw(1) == Some(b) => {
                    self.skip(2);
                    push(&mut parts, b);
                }
                (b'<' | b'>', Mode::Word) if depth == 0 && self.is_process() => {
                    self.nest()?;
                    let list = Rc::new(self.substitution()?);
                    let read = b == b'<';
                    make_room(&mut parts);
                    parts.push(Part::Process { list, read });
                }
                (b'(', Mode::Word) if self.dialect.groups && (depth > 0 || opens_group(&parts)) => {
                    depth += 1;
                    self.skip(1);
                    push(&mut parts, b);
                }
                (b')', Mode::Word) if depth > 0 => {
                    depth -= 1;
                    self.skip(1);
                    push(&mut parts, b);
                }
                (_, Mode::Word) if depth == 0 && ends_word(b) => return Ok(parts),
                (b'}' | b'/', Mode::Match) => return Ok(parts),
                (b'}', Mode::Slice) if !hidden => return Ok(parts),
                (b':', Mode::Slice) if !hidden && depth == 0 => {
                    if choices == 0 {
                        return Ok(parts);
                    }
                    choices -= 1;
                    self.skip(1);
                    push(&mut parts, b);
                }
                (b'?', Mode::Slice) => {
                    choices += 1;
                    self.skip(1);
                    push(&mut parts, b);
                }
                (b';', Mode::Count) if !hidden && depth == 0 => return Ok(parts),
                (b')', Mode::Count) if !hidden && depth == 0 => return Ok(parts),
                (b'[', Mode::Index | Mode::Key) => {
                    depth += 1;
                    self.skip(1);
                    push(&mut parts, b);
                }
                (b']', Mode::Index | Mode::Key) if depth > 0 => {
                    depth -= 1;
                    self.skip(1);
                    push(&mut parts, b);
                }
                (b'(', Mode::Pattern | Mode::Regex)
                    if depth > 0 || mode == Mode::Regex || opens_group(&parts) =>
                {
                    depth += 1;
                    self.skip(1);
                    push(&mut parts, b);
                }
                (b')', Mode::Pattern | Mode::Regex) if depth > 0 => {
                    depth -= 1;
                    self.skip(1);
                    push(&mut parts, b);
                }
                (_, Mode::Pattern | Mode::Regex)
                    if depth == 0 && ends_word(b) && (b, mode) != (b'|', Mode::Regex) =>
                {
                    return Ok(parts);
                }
                (b'}', Mode::Brace | Mode::QuotedBrace | Mode::HereBrace | Mode::Kept)
                | (b'"', Mode::Double) => {
                    self.skip(1);
                    return Ok(parts);
                }
                (b'}', Mode::Key) if braced || self.is_text(depth) => {
                    braced = true;
                    self.skip(1);
                    push(&mut parts, b);
                }
                (b'}', Mode::Key) => {
                    self.unended = true;
                    return Ok(parts);
                }
                (b']', Mode::Index | Mode::Key) => {
                    self.skip(1);
                    return Ok(parts);
                }
                (b'(', _) if !hidden && mode.is_arithmetic() => {
                    depth += 1;
                    self.skip(1);
                    push(&mut parts, b);
                }
                (b')', _) if !hidden && mode.is_arithmetic() => {
                    if depth == 0 {
                        if self.at(1) != Some(b')') {
                            return self.unexpected();
                        }
                        self.skip(2);
                        return Ok(parts);
                    }
                    self.skip(1);
                    depth -= 1;
                    push(&mut parts, b);
                }
                (b'\\', _)
                    if mode.is_arithmetic() && matches!(self.raw(1), Some(b'(' | b')' | b'\'')) =>
                {
                    let next = self.raw(1).unwrap_or(b);
                    self.skip(2);
                    push(&mut parts, b);
                    push(&mut parts, next);
                }
                // Quotes around a number in an expression have no effect,
                // but a parenthesis or bracket inside them does not end it.
                (b'"', _) if mode.is_arithmetic() => {
                    self.skip(1);
                    hidden = !hidden;
                }
                (b'\'', _) if !hidden && mode.is_arithmetic() => {
                    let line = self.input.line;
                    self.skip(1);
                    push(&mut parts, b);
                    loop {
                        let Some(b) = self.raw(0) else {
                            return self.unclosed(line, '\'');
                        };
                        self.skip(1);
                        push(&mut parts, b);
                        if b == b'\'' {
                            break;
                        }
                    }
                }
                (b'"', _) if !quoted || matches!(mode, Mode::QuotedBrace | Mode::HereBrace) => {
                    self.skip(1);
                    let inner = self.double()?;
                    make_room(&mut parts);
                    parts.push(inner);
                }
                (b'\'', _) if !quoted => {
                    self.skip(1);
                    let line = self.input.line;
                    let start = self.input.pos;
                    while self.raw(0) != Some(b'\'') {
                        if self.raw(0).is_none() {
                            return self.unclosed(line, '\'');
                        }
                        self.skip(1);
                    }
                    make_room(&mut parts);
                    parts.push(Part::Quoted(self.input.slice(start).to_vec()));
                    self.skip(1);
                }
                (b'\\', _) => {
                    let next = self.raw(1);
                    let escapes = match next {
                        None => false,
                        Some(b'$' | b'`' | b'\\') => true,
                        Some(b'"') => !matches!(mode, Mode::Here) && !mode.is_arithmetic(),
                        Some(b'}') => {
                            matches!(mode, Mode::QuotedBrace | Mode::HereBrace) || !quoted
                        }
                        Some(_) => !quoted,
                    };
                    self.skip(1);
                    match next {
                        Some(c) if escapes => {
                            self.skip(1);
                            make_room(&mut parts);
                            parts.push(Part::Quoted(vec![c]));
                        }
                        _ => push(&mut parts, b),
                    }
                }
                (b'$', _) => self.dollar(mode, &mut parts)?,
                (b'`', _) => {
                    let part = self.backquote(quoted && mode != Mode::Here)?;
                    make_room(&mut parts);
                    parts.push(part);
                }
                _ => {
                    // In double quotes a space is plain as well.
                    let spaces = matches!(mode, Mode::Double | Mode::Here);
                    let plain = |b| is_plain(b) || spaces && b == b' ';
                    let start = self.input.pos;
                    self.skip(self.input.run(0, plain).max(1));
                    push_all(&mut parts, self.input.slice(start));
                }
            }
        }
    }

    fn dollar(&mut self, mode: Mode, parts: &mut Vec<Part>) -> Parsed<()> {
        let quoted = mode.is_quoted();
        let simple = |name| {
            Part::Param(Box::new(Param {
                name,
                indirect: false,
                bare: true,
                op: Op::Value,
            }))
        };
        let part = match self.at(1) {
            Some(b'{') => {
                self.skip(2);
                self.braced(mode)?
            }
            Some(b'(') => {
                let begins = self.at(2) == Some(b'(');
                let parts = if begins {
                    self.nest()?;
                    self.arithmetic(3)?
                } else {
                    None
                };
                let endless = self.endless.take();
                match parts {
                    Some(parts) => Part::Arith(parts),
                    None => {
                        let line = self.input.line;
                        let list = self.substitution();
                        let ends = endless.is_none() && self.at(0).is_none();
                        let endless = if ends && begins { Some(line) } else { endless };
                        let list = list.map_err(|error| self.or_endless(error, endless))?;
                        Part::Command(Rc::new(list))
                    }
                }
            }
            Some(b'\'')
                if !quoted
                    || mode == Mode::QuotedBrace && self.dialect.inner_quotes
                    || mode == Mode::Kept =>
            {
                self.skip(2);
                let text = self.shown_quoted(mode)?;
                Part::Quoted(match mode {
                    Mode::Kept => [b"'", &text[..], b"'"].concat(),
                    _ => text,
                })
            }
            // There are no translations, so this is a string like any other.
            Some(b'"')
                if self.dialect.bash
                    && (!quoted || matches!(mode, Mode::QuotedBrace | Mode::HereBrace)) =>
            {
                self.skip(2);
                let (start, line) = (self.input.pos, self.input.line);
                self.respell(start - 2, start - 1, Vec::new());
                let inner = self.double()?;
                let text = self.input.slice(start);
                let text = text[..text.len() - 1].to_vec();
                // Text that was read twice has its strings only once.
                let place = self.input.place();
                if self.dialect.lists && place.is_none_or(|place| place > self.input.listed) {
                    self.input.strings.push((line, text.clone()));
                    self.input.listed = place.unwrap_or(self.input.listed);
                }
                if self.dialect.literal {
                    Part::Quoted(text)
                } else {
                    inner
                }
            }
            // Such a string in an expression is one in quotes.
            Some(b'"') if self.dialect.bash && mode.is_arithmetic() => {
                self.skip(1);
                return Ok(());
            }
            // An older form of `$((...))`.
            Some(b'[') if self.dialect.bash => {
                self.nest()?;
                self.skip(2);
                Part::Arith(self.word(Mode::Index)?)
            }
            Some(b) if b.is_ascii_digit() => {
                self.skip(2);
                simple(Name::Positional((b - b'0').into()))
            }
            Some(b) if is_special(b) => {
                self.skip(2);
                simple(Name::Special(b))
            }
            Some(b) if name_byte(b) => {
                self.skip(1);
                simple(Name::Var(self.name()))
            }
            _ => {
                self.skip(1);
                push(parts, b'$');
                return Ok(());
            }
        };
        make_room(parts);
        parts.push(part);
        Ok(())
    }

    fn name(&mut self) -> Bytes {
        let start = self.input.pos;
        while self.at(0).is_some_and(name_byte) {
            self.skip(1);
        }
        self.input.slice(start).to_vec()
    }

    /// The commands of `$(...)`.
    fn substitution(&mut self) -> Parsed<List> {
        let outer = (self.bounded, self.hides, self.replaces);
        self.bounded = false;
        let list = self.substituted();
        (self.bounded, self.hides, self.replaces) = outer;
        list
    }

    fn substituted(&mut self) -> Parsed<List> {
        self.skip(2);
        // A here-document inside belongs to the inner commands.
        let outer = std::mem::take(&mut self.pending);
        let list = self.commands();
        // The end of the text is the end of this first.
        let ends = |error: &SyntaxError| error.message == AT_END;
        if self.at(0).is_none() && list.as_ref().err().is_none_or(ends) {
            let reasons = list.err().map_or(Vec::new(), |error| error.reasons);
            let failed = self.unclosed(self.input.line, ')');
            return failed.map_err(|error| SyntaxError {
                reasons,
                in_quotes: false,
                ..error
            });
        }
        let list = list?;
        if !self.take(")") {
            return self.unexpected();
        }
        self.pending = outer;
        Ok(list)
    }

    /// The expression of `$((...))` or `((...))`, whose start has a length. As
    /// XCU 2.6.3 says, that comes first, and text that does not have this form
    /// is a command substitution that starts with a subshell.
    fn arithmetic(&mut self, len: usize) -> Parsed<Option<Vec<Part>>> {
        let place = self.input.place();
        let known = place.and_then(|place| self.input.arithmetic.get(&place).copied());
        if let Some(found) = known {
            if !found {
                return Ok(None);
            }
            self.skip(len);
            let start = self.input.pos;
            let parts = self.word(Mode::Arith)?;
            return Ok(Some(self.expression(start, parts)));
        }
        let mark = self.input.mark();
        let outer = std::mem::take(&mut self.pending);
        self.skip(len);
        let start = self.input.pos;
        let parts = self.word(Mode::Arith).ok();
        let endless = parts.is_none() && self.at(0).is_none();
        let parts = parts.map(|parts| self.expression(start, parts));
        self.pending = outer;
        // Text inside is read again with its outer command, and must not
        // be tried again each time.
        if let Some(place) = place {
            self.input.arithmetic.insert(place, parts.is_some());
        }
        match parts {
            Some(_) => self.input.keep(mark),
            None => self.input.rewind(mark),
        }
        if endless && self.dialect.bash {
            self.endless = Some(self.input.line);
        }
        Ok(parts)
    }

    /// The error of commands that begin with two parentheses, or that their
    /// text ends in an expression.
    fn or_endless(&self, error: SyntaxError, endless: Option<usize>) -> SyntaxError {
        let unclosed = |line| self.unclosed::<()>(line, ')').err();
        endless.and_then(unclosed).unwrap_or(error)
    }

    /// An expression that began at `start` and ended with two parentheses, or
    /// its source.
    fn expression(&self, start: usize, parts: Vec<Part>) -> Vec<Part> {
        if !self.keeps {
            return parts;
        }
        let text = self.input.slice(start);
        raw(&text[..text.len() - 2])
    }

    /// The parameter of an expansion that can be in double quotes.
    fn parameter_in(&mut self, quoted: bool) -> Parsed<Option<Name>> {
        let outer = std::mem::replace(&mut self.inside, quoted);
        let name = self.parameter();
        self.inside = outer;
        name
    }

    fn braced(&mut self, mode: Mode) -> Parsed<Part> {
        self.nest()?;
        let opened = self.input.line;
        let start = self.input.pos;
        let quoted = mode.is_quoted();
        let bash = self.dialect.bash;
        // `${!x}` is about the parameter that x names, but `${!}` and
        // `${!-x}` are about `$!`.
        let indirect = bash
            && self.at(0) == Some(b'!')
            && match self.at(1) {
                Some(b'#' | b'@' | b'*') => self.at(2) == Some(b'}'),
                next => next.is_some_and(name_byte),
            };
        let param = |name, op| {
            Ok(Part::Param(Box::new(Param {
                name,
                indirect,
                bare: false,
                op,
            })))
        };
        if indirect {
            self.skip(1);
        }
        // `${#x}` is a length, but `${#}` and `${#-x}` are about `$#`.
        if self.at(0) == Some(b'#') && self.at(1).is_some_and(|b| b != b'}') {
            let mut len = 1;
            match self.at(1) {
                Some(b) if name_byte(b) => {
                    while self.at(len).is_some_and(name_byte) {
                        len += 1;
                    }
                }
                Some(b) if is_special(b) => len = 2,
                _ => {}
            }
            let subscript = self.at(len) == Some(b'[') && (bash || self.is_at(1, MATCHES));
            if len > 1 && (subscript || self.at(len) == Some(b'}')) {
                self.skip(1);
                let name = self.parameter_in(quoted)?;
                if std::mem::take(&mut self.unended) {
                    self.skip(1);
                    return Ok(wrong(Op::Bad(self.input.slice(start).to_vec())));
                }
                if let Some(name) = name {
                    if self.at(0) == Some(b'}') {
                        self.skip(1);
                        return param(name, Op::Length);
                    }
                }
                return self.bad(start, opened);
            }
        }
        let Some(name) = self.parameter_in(quoted)? else {
            if !std::mem::take(&mut self.unended) {
                return self.bad(start, opened);
            }
            // The brace that ended the subscript is that of the expansion.
            self.skip(1);
            return Ok(if quoted {
                no_brace(&self.opened(start, mode))
            } else {
                wrong(Op::Bad(self.input.slice(start).to_vec()))
            });
        };
        if indirect {
            let names = self.at(0).filter(|b| b"@*".contains(b));
            if let (Name::Var(_), Some(every)) = (&name, names) {
                if self.at(1) == Some(b'}') {
                    self.skip(2);
                    return param(name, Op::Names(every));
                }
            }
            if matches!(name, Name::Elements(..)) {
                if self.at(0) != Some(b'}') {
                    return self.bad(start, opened);
                }
                self.skip(1);
                return param(name, Op::Keys);
            }
        }
        let colon = self.at(0) == Some(b':');
        let Some(action) = self.at(colon.into()) else {
            return self.unclosed(opened, '}');
        };
        match action {
            b'}' if !colon => {
                self.skip(1);
                param(name, Op::Value)
            }
            b'-' | b'=' | b'?' | b'+' => {
                self.skip(1 + usize::from(colon));
                let begins = self.input.pos;
                let mut word = self.word(match mode {
                    // The word is the message, whose quotes go.
                    _ if action == b'?' && self.dialect.hiding => Mode::Brace,
                    Mode::Here | Mode::HereBrace => Mode::HereBrace,
                    _ if quoted => Mode::QuotedBrace,
                    _ => Mode::Brace,
                })?;
                let message = quoted && action == b'?';
                self.hides |= message && self.input.slice(begins).contains(&b'\'');
                if !quoted {
                    mark_tildes(&mut word, false);
                }
                let word = Word(word);
                param(
                    name,
                    Op::Test {
                        colon,
                        action,
                        word,
                    },
                )
            }
            b'#' | b'%' if !colon => {
                let longest = self.at(1) == Some(action);
                self.skip(1 + usize::from(longest));
                // Quotes in a pattern count even inside double quotes.
                let mut pattern = self.word(Mode::Brace)?;
                mark_tildes(&mut pattern, false);
                param(
                    name,
                    Op::Trim {
                        suffix: action == b'%',
                        longest,
                        pattern: Word(pattern),
                    },
                )
            }
            _ if bash => match self.bash_operation(action, colon, quoted)? {
                Some(op) => param(name, op),
                None => self.bad(start, opened),
            },
            _ => self.bad(start, opened),
        }
    }

    /// The operations of `${...}` that only bash has.
    fn bash_operation(&mut self, action: u8, colon: bool, quoted: bool) -> Parsed<Option<Op>> {
        let opened = self.input.line;
        if colon {
            self.skip(1);
            if self.at(0) == Some(b'}') {
                return Ok(None);
            }
            let offset = self.word(Mode::Slice)?;
            let mut length = None;
            if self.at(0) == Some(b':') {
                self.skip(1);
                length = Some(self.word(Mode::Slice)?);
            }
            if self.at(0) != Some(b'}') {
                return Ok(None);
            }
            self.skip(1);
            return Ok(Some(Op::Slice { offset, length }));
        }
        self.skip(1);
        let next = self.at(0);
        Ok(Some(match action {
            b'/' => {
                let place = match next {
                    Some(b'/') => Place::Every,
                    Some(b'#') => Place::Start,
                    Some(b'%') => Place::End,
                    _ => Place::First,
                };
                self.skip(usize::from(place != Place::First));
                let mut pattern = Vec::new();
                // A slash that comes first belongs to the pattern.
                if self.at(0) == Some(b'/') && place == Place::Every {
                    self.skip(1);
                    push(&mut pattern, b'/');
                }
                pattern.extend(self.word(Mode::Match)?);
                mark_tildes(&mut pattern, false);
                let mut text = Vec::new();
                match self.at(0) {
                    Some(b'/') => {
                        self.skip(1);
                        let begins = self.input.pos;
                        if quoted && self.dialect.kept_quotes {
                            text = self.word(Mode::Kept)?;
                        } else {
                            text = self.word(Mode::Brace)?;
                            mark_tildes(&mut text, false);
                        }
                        let written = self.input.slice(begins);
                        self.replaces |= quoted && written.iter().any(|b| b"'\"\\~".contains(b));
                    }
                    Some(_) => self.skip(1),
                    None => return self.unclosed(opened, '}'),
                }
                Op::Replace {
                    place,
                    pattern: Word(pattern),
                    text: Word(text),
                }
            }
            b'^' | b',' | b'~' => {
                let all = next == Some(action);
                self.skip(all.into());
                Op::Case {
                    letter: action,
                    all,
                    pattern: Word(self.word(Mode::Brace)?),
                }
            }
            b'@' if self.at(1) == Some(b'}') && next.is_some_and(|b| b.is_ascii_alphabetic()) => {
                self.skip(2);
                Op::Transform(next.unwrap_or(b'Q'))
            }
            _ => return Ok(None),
        }))
    }

    fn is_at(&mut self, start: usize, text: &[u8]) -> bool {
        let mut bytes = text.iter().enumerate();
        bytes.all(|(i, &b)| self.at(start + i) == Some(b))
    }

    fn parameter(&mut self) -> Parsed<Option<Name>> {
        let Some(b) = self.at(0) else {
            return Ok(None);
        };
        if b.is_ascii_digit() {
            let mut number = 0_usize;
            while let Some(b) = self.at(0).filter(u8::is_ascii_digit) {
                number = number.saturating_mul(10).saturating_add((b - b'0').into());
                self.skip(1);
            }
            return Ok(Some(Name::Positional(number)));
        }
        if name_byte(b) {
            let name = self.name();
            let subscripts = self.dialect.bash || name == MATCHES;
            if !subscripts || self.at(0) != Some(b'[') {
                return Ok(Some(Name::Var(name)));
            }
            self.skip(1);
            let every = self.at(0).filter(|b| b"@*".contains(b));
            if let Some(every) = every.filter(|_| self.at(1) == Some(b']')) {
                self.skip(2);
                return Ok(Some(Name::Elements(name, every)));
            }
            let mode = if self.dialect.bash {
                Mode::Key
            } else {
                Mode::Index
            };
            let subscript = self.word(mode)?;
            if self.unended {
                return Ok(None);
            }
            return Ok(Some(Name::Element(name, subscript)));
        }
        if is_special(b) {
            self.skip(1);
            return Ok(Some(Name::Special(b)));
        }
        Ok(None)
    }

    /// The text from an expansion on that begins at `start` and has no end.
    fn opened(&mut self, start: usize, mode: Mode) -> Bytes {
        let mut text = [b"${", self.input.slice(start)].concat();
        if matches!(mode, Mode::Here | Mode::HereBrace) {
            let mut n = 0;
            while let Some(b) = self.raw(n) {
                text.push(b);
                n += 1;
            }
        } else {
            text.insert(0, b'"');
            text.push(b'"');
        }
        text
    }

    /// The rest of a word that began at `begins` and has `parts` so far, from
    /// a single quote on. As in bash, the quotes are paired first, whatever is
    /// between them, and that gives the end of the word. An expansion that
    /// starts between two quotes can then go on after the second one, but not
    /// after the word.
    fn paired(&mut self, mode: Mode, begins: usize, mut parts: Vec<Part>) -> Parsed<Vec<Part>> {
        let mark = self.input.mark();
        let outer = std::mem::replace(&mut self.scanning, true);
        let known = self.input.strings.len();
        let result = self.pair(mode);
        self.scanning = outer;
        if outer || self.keeps || result.is_err() {
            self.input.keep(mark);
            result?;
            self.skip(1);
            return Ok(parts);
        }
        // What follows a place does not change when the text before it is as
        // it was again.
        let (taken, after) = self.input.rest();
        let place = |(then, rest): (usize, usize)| rest + taken - then - after;
        let quotes = result?.into_iter();
        let quotes: Vec<_> = quotes.map(|q| place(q.end)..place(q.start)).collect();
        let (strings, listed) = (self.input.strings.split_off(known), self.input.listed);
        self.input.rewind(mark);
        self.input.strings.extend(strings);
        self.input.listed = listed;
        let (first, line) = (self.input.pos, self.input.line);
        self.skip(self.input.rest().1 - after);
        let mut input = Input::fragment(self.input.slice(first).to_vec(), line);
        let dialect = Dialect {
            lists: false,
            ..self.dialect
        };
        let mut inner = Parser::speaking(&mut input, self.host, dialect);
        inner.context = Mode::Here;
        inner.inside = self.inside;
        let more = inner.word_with(mode, Some(&quotes));
        let broken = inner.broken.take();
        self.replaces |= inner.replaces;
        match (more, broken) {
            (Ok(more), _) => parts.extend(more),
            (_, Some(Some(message))) => parts = vec![wrong(Op::Failed(message))],
            (_, Some(None)) => parts = vec![no_brace(self.input.slice(begins))],
            (Err(error), None) => {
                self.broken = self.bounded.then_some(None);
                return Err(error);
            }
        }
        self.skip(1);
        Ok(parts)
    }

    /// Go to the brace that ends a word, and give its pairs of single quotes,
    /// each as `Input::rest` has its ends.
    fn pair(&mut self, mode: Mode) -> Parsed<Vec<Range<(usize, usize)>>> {
        let opened = self.input.line;
        let mut quotes = Vec::new();
        loop {
            let Some(b) = self.at(0) else {
                return self.unclosed(opened, '}');
            };
            match b {
                b'}' => return Ok(quotes),
                b'\'' => {
                    let (start, line) = (self.input.rest(), self.input.line);
                    let mut n = 1;
                    while self.raw(n) != Some(b) {
                        if self.raw(n).is_none() {
                            self.broken = self.bounded.then_some(None);
                            return self.unclosed(line, '\'');
                        }
                        n += 1;
                    }
                    self.skip(n);
                    quotes.push(start..self.input.rest());
                    self.skip(1);
                }
                b'"' => {
                    self.skip(1);
                    self.word(Mode::Double)?;
                }
                b'\\' => {
                    let next = self.raw(1).is_some();
                    self.skip(1 + usize::from(next));
                }
                b'$' => self.dollar(mode, &mut Vec::new())?,
                b'`' => drop(self.backquote(true)?),
                _ => self.skip(1),
            }
        }
    }

    /// Whether the brace here is text of a subscript with so many open
    /// brackets. It is if the bracket and the brace that end the expansion
    /// still come in the same word. Else the brace ends the expansion.
    fn is_text(&mut self, depth: usize) -> bool {
        let place = self.input.place();
        let known = place.and_then(|place| self.input.subscripts.get(&place).copied());
        if let Some(known) = known {
            return known;
        }
        let mark = self.input.mark();
        let pending = std::mem::take(&mut self.pending);
        let flags = (self.scanning, self.hides, self.replaces);
        self.scanning = true;
        let found = self.closes(depth).unwrap_or(false);
        (self.scanning, self.hides, self.replaces) = flags;
        self.broken = None;
        self.endless = None;
        self.unended = false;
        self.pending = pending;
        self.input.rewind(mark);
        // Text inside is read again with its outer expansion.
        if let Some(place) = place {
            self.input.subscripts.insert(place, found);
        }
        found
    }

    /// Look for that end from the brace on.
    fn closes(&mut self, mut depth: usize) -> Parsed<bool> {
        let string = self.context == Mode::Double;
        let expression = matches!(self.context, Mode::Arith | Mode::Count);
        let word = !string && !expression && self.context != Mode::Here;
        // Whether this is in the double quotes around the expansion, and in
        // the subscript.
        let (mut inside, mut subscript) = (string, true);
        let mut parentheses = 0;
        self.skip(1);
        loop {
            let Some(b) = self.at(0) else {
                return Ok(false);
            };
            match b {
                b'}' if !subscript => return Ok(inside == string),
                b'"' if word => {
                    self.skip(1);
                    self.word(Mode::Double)?;
                }
                b'"' => {
                    inside = string && !inside;
                    self.skip(1);
                }
                b'\'' => {
                    let mut n = 1;
                    while self.raw(n) != Some(b) {
                        // The string around it ends first.
                        if self.raw(n).is_none_or(|b| b == b'"' && inside) {
                            return Ok(false);
                        }
                        n += 1;
                    }
                    self.skip(n + 1);
                }
                b'\\' => {
                    let next = self.raw(1).is_some();
                    self.skip(1 + usize::from(next));
                }
                b'$' => {
                    let mode = if word { Mode::Brace } else { Mode::Double };
                    self.dollar(mode, &mut Vec::new())?;
                }
                b'`' => drop(self.backquote(!word)?),
                b'[' if subscript => {
                    depth += 1;
                    self.skip(1);
                }
                b']' if subscript && depth > 0 => {
                    depth -= 1;
                    self.skip(1);
                }
                b']' if subscript => {
                    self.skip(1);
                    subscript = false;
                    if !self.at(0).is_some_and(|b| b"}:-=?+#%/^,~@".contains(&b)) {
                        return Ok(false);
                    }
                }
                b'(' if expression => {
                    parentheses += 1;
                    self.skip(1);
                }
                b')' if expression => {
                    if parentheses == 0 {
                        return Ok(false);
                    }
                    parentheses -= 1;
                    self.skip(1);
                }
                _ if ends_word(b) && (word || string && !inside) => return Ok(false),
                _ => self.skip(1),
            }
        }
    }

    /// Skip an expansion with no meaning, which fails only if it is reached.
    fn bad(&mut self, start: usize, opened: usize) -> Parsed<Part> {
        self.input.pos = start;
        if let Err(error) = self.word(Mode::Brace) {
            // A quote that opens in it is what bash misses.
            let quote = error.message.starts_with(UNCLOSED) && !error.message.ends_with(b"}'");
            if self.dialect.bash && quote {
                return Err(error);
            }
            return self.unclosed(opened, '}');
        }
        Ok(wrong(Op::Bad(self.input.slice(start).to_vec())))
    }

    fn backquote(&mut self, in_double: bool) -> Parsed<Part> {
        self.nest()?;
        self.skip(1);
        let line = self.input.line;
        let mut text = Vec::new();
        loop {
            let Some(b) = self.raw(0) else {
                return self.unclosed(line, '`');
            };
            self.skip(1);
            match b {
                b'`' => break,
                b'\\' => match self.raw(0) {
                    Some(c @ (b'$' | b'`' | b'\\')) => {
                        self.skip(1);
                        text.push(c);
                    }
                    Some(b'"') if in_double => {
                        self.skip(1);
                        text.push(b'"');
                    }
                    _ => text.push(b),
                },
                _ => text.push(b),
            }
        }
        if self.scanning {
            return Ok(Part::Lit(text));
        }
        // Bash finds an error in it only when it runs.
        let source = self.dialect.bash.then(|| text.clone());
        let mut input = Input::inner(text, line);
        let mut parser = Parser::new(&mut input, self.host);
        parser.dialect.lists = false;
        match (parser.whole(), source) {
            (Err(_), Some(text)) => Ok(Part::Unparsed { text, line }),
            (list, _) => Ok(Part::Command(Rc::new(list?))),
        }
    }

    /// The commands of all of the text.
    fn whole(&mut self) -> Parsed<List> {
        let list = self.commands()?;
        self.here_documents()?;
        if self.at(0).is_some() {
            return self.unexpected();
        }
        Ok(list)
    }

    /// The rest of `$'...'` in a word, and how the shell shows it.
    fn shown_quoted(&mut self, mode: Mode) -> Parsed<Bytes> {
        let start = self.input.pos - 2;
        let text = self.ansi_quoted()?;
        let bare = mode == Mode::QuotedBrace;
        let plain = |b: &u8| !b"\"'`\\${}[]:".contains(b);
        if bare && text.iter().all(plain) {
            self.respell(start, self.input.pos, text.clone());
        } else if !bare && !self.inside {
            let quoted = crate::quote::single(&text);
            self.respell(start, self.input.pos, quoted);
        }
        Ok(text)
    }

    /// The rest of `$'...'`.
    fn ansi_quoted(&mut self) -> Parsed<Bytes> {
        let line = self.input.line;
        let mut text = Vec::new();
        let mut ended = false;
        // Store a byte unless a NUL has already ended the string.
        let mut put = |bytes: &[u8]| {
            if bytes == [0] {
                ended = true;
            }
            if !ended {
                text.extend_from_slice(bytes);
            }
        };
        loop {
            let Some(b) = self.raw(0) else {
                return self.unclosed(line, '\'');
            };
            self.skip(1);
            if b == b'\'' {
                return Ok(text);
            }
            if b != b'\\' {
                put(&[b]);
                continue;
            }
            let Some(c) = self.raw(0) else { continue };
            self.skip(1);
            match c {
                b'\\' | b'\'' | b'"' | b'?' => put(&[c]),
                b'a' => put(&[7]),
                b'b' => put(&[8]),
                b'e' | b'E' => put(&[0x1b]),
                b'f' => put(&[0x0c]),
                b'n' => put(b"\n"),
                b'r' => put(b"\r"),
                b't' => put(b"\t"),
                b'v' => put(&[0x0b]),
                b'c' => {
                    let Some(x) = self.raw(0) else { continue };
                    self.skip(1);
                    if x == b'\\' && self.raw(0) == Some(b'\\') {
                        self.skip(1);
                    }
                    put(&[if x == b'?' { 0x7f } else { x & 0x1f }]);
                }
                b'0'..=b'7' => {
                    let value = self.number(8, 2, (c - b'0').into());
                    put(&[value as u8]);
                }
                b'x' if self.dialect.bash && self.raw(0) == Some(b'{') => {
                    // As many digits as there are, of which the last two count.
                    self.skip(1);
                    let value = self.number(16, usize::MAX, 0);
                    let closed = self.raw(0) == Some(b'}');
                    self.skip(closed.into());
                    put(&[value as u8]);
                }
                b'x' | b'u' | b'U' if self.raw(0).is_some_and(|b| b.is_ascii_hexdigit()) => {
                    let digits = match c {
                        b'x' => 2,
                        b'u' => 4,
                        _ => 8,
                    };
                    let value = self.number(16, digits, 0);
                    match char::from_u32(value) {
                        _ if c != b'x' && self.dialect.bash => {
                            let mut text = Vec::new();
                            printf::unicode(&mut text, value, self.dialect.charset);
                            put(&text);
                        }
                        _ if c == b'x' => put(&[value as u8]),
                        Some(c) => put(c.encode_utf8(&mut [0; 4]).as_bytes()),
                        // Not a character, so it has no bytes.
                        None => {}
                    }
                }
                _ => put(&[b'\\', c]),
            }
        }
    }

    fn number(&mut self, radix: u32, digits: usize, mut value: u32) -> u32 {
        for _ in 0..digits {
            let digit = self.raw(0).and_then(|b| char::from(b).to_digit(radix));
            let Some(digit) = digit else { break };
            self.skip(1);
            value = value.wrapping_mul(radix).wrapping_add(digit);
        }
        value
    }
}

/// An expansion that is an error.
fn wrong(op: Op) -> Part {
    Part::Param(Box::new(Param {
        name: Name::Special(b'?'),
        indirect: false,
        bare: false,
        op,
    }))
}

/// The same for text where the brace that ends an expansion is missing.
fn no_brace(text: &[u8]) -> Part {
    let start = b"bad substitution: no closing `}' in ";
    wrong(Op::Failed([start, text].concat()))
}

/// Whether a word so far ends in the first character of `@(` or another group.
fn opens_group(parts: &[Part]) -> bool {
    match parts.last() {
        Some(Part::Lit(text)) => text.last().is_some_and(|b| b"?*+@!".contains(b)),
        _ => false,
    }
}

/// The only element of a list, or else the list.
fn single<T>(mut list: Vec<T>) -> Result<T, Vec<T>> {
    match list.pop() {
        Some(only) if list.is_empty() => Ok(only),
        last => {
            list.extend(last);
            Err(list)
        }
    }
}

/// Whether the words so far are a declaration utility such as `export`, or
/// those after `command`.
fn is_declaration(words: &[Argument]) -> bool {
    words.iter().take(2).any(|argument| {
        let Argument::Word(word) = argument else {
            return false;
        };
        let (Some(Part::Lit(text) | Part::Raw(text)), 1) = (word.0.first(), word.0.len()) else {
            return false;
        };
        matches!(
            &text[..],
            b"export" | b"readonly" | b"local" | b"declare" | b"typeset"
        )
    })
}

/// Find the tilde prefixes in a word. An assignment operand keeps its name.
pub fn mark_tildes(parts: &mut Vec<Part>, assignment: bool) {
    mark_tildes_at(parts, !assignment, assignment);
}

/// Find the tilde prefixes in an ordinary word that looks like an assignment,
/// which bash expands too.
fn mark_value_tilde(parts: &mut Vec<Part>) {
    let Some(Part::Lit(text)) = parts.first() else {
        return;
    };
    let end = text.iter().position(|&b| b == b'=');
    if end.is_some_and(|end| is_name(&text[..end])) {
        mark_tildes(parts, true);
    }
}

fn mark_tildes_at(parts: &mut Vec<Part>, mut start: bool, colons: bool) {
    if !parts
        .iter()
        .any(|part| matches!(part, Part::Lit(text) if text.contains(&b'~')))
    {
        return;
    }
    let mut seen_equals = start;
    let mut out = Vec::new();
    let count = parts.len();
    for (index, part) in std::mem::take(parts).into_iter().enumerate() {
        let Part::Lit(text) = part else {
            start = false;
            out.push(part);
            continue;
        };
        let mut rest = &text[..];
        while let Some(&b) = rest.first() {
            if start && b == b'~' {
                let end = rest.iter().position(|&b| b == b'/' || colons && b == b':');
                // A quote or expansion before the slash makes it plain text.
                if end.is_some() || index + 1 == count {
                    let end = end.unwrap_or(rest.len());
                    out.push(Part::Tilde(rest[1..end].to_vec()));
                    rest = &rest[end..];
                    start = false;
                    continue;
                }
            }
            push(&mut out, b);
            rest = &rest[1..];
            let equals = b == b'=' && !seen_equals;
            seen_equals |= equals;
            start = colons && (equals || b == b':');
        }
    }
    *parts = out;
}

/// The first line of a command's source, which names a job.
fn first_line(source: &[u8]) -> Rc<[u8]> {
    let source = source.trim_ascii();
    match source.iter().position(|&b| b == b'\n') {
        Some(end) => [source[..end].trim_ascii_end(), b" ..."].concat().into(),
        None => source.into(),
    }
}
