//! A recursive-descent parser for the shell grammar. Words are read in
//! context, so a command substitution is parsed where it stands.
use crate::{
    ast::*,
    braces,
    condition::MATCHES,
    input::{Host, Input, Mark},
};
use bu_bytes::{find_byte, Charset};
use std::{
    cell::{OnceCell, RefCell},
    ops::Range,
    rc::Rc,
};

mod ahead;
mod typed;
use crate::printer::substitution;
use ahead::Cause;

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

/// The error is in a box, because results move all the time and most are none.
type Parsed<T> = Result<T, Box<SyntaxError>>;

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
    /// Without them, a command substitution that has some is an error only
    /// when it runs, as up to bash 5.1.
    pub late_groups: bool,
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
    /// Whether dash keeps the texts of commands, for the lines about jobs.
    pub texts: bool,
    /// That of the locale, which only bash wants to know.
    pub charset: Charset,
}

pub fn is_name(name: &[u8]) -> bool {
    name.first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && name.iter().all(|&b| name_byte(b))
}

pub fn name_byte(b: u8) -> bool {
    is(b, NAME)
}

/// A byte that ends a word when it is not quoted.
fn ends_word(b: u8) -> bool {
    is(b, ENDS)
}

/// What a byte can be, one bit for each.
const ENDS: u8 = 1;
/// What has a meaning also in double quotes.
const QUOTES: u8 = 2;
/// The single quote.
const SINGLE: u8 = 4;
const PLAIN: u8 = 8;
/// What a reserved word can start with, all but `time`.
const RESERVED: u8 = 16;
/// What the operator of a redirection can start with, or the number before it.
const REDIRECTS: u8 = 32;
/// What an operator can start with.
const OPERATORS: u8 = 64;
/// What a name has.
const NAME: u8 = 128;

static KINDS: [u8; 256] = {
    let mut kinds = [0; 256];
    let mut i = 0;
    while i < kinds.len() {
        let b = i as u8;
        let bits = match b {
            b' ' | b'\t' | b'\n' => ENDS,
            b';' | b'|' | b'(' | b')' => ENDS | OPERATORS,
            b'&' | b'<' | b'>' => ENDS | OPERATORS | REDIRECTS,
            b'"' | b'\\' | b'$' | b'`' => QUOTES,
            b'\'' => SINGLE,
            b'0'..=b'9' => PLAIN | REDIRECTS | NAME,
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => PLAIN | NAME,
            b'-' | b'.' | b',' | b'%' | 128.. => PLAIN,
            b'{' => REDIRECTS,
            _ => 0,
        };
        let reserved = matches!(
            b,
            b'!' | b'[' | b']' | b'{' | b'}' | b'c'..=b'f' | b'i' | b's' | b't' | b'u' | b'w'
        );
        kinds[i] = if reserved { bits | RESERVED } else { bits };
        i += 1;
    }
    kinds
};

/// Whether a byte is one of these kinds.
#[inline]
fn is(b: u8, kinds: u8) -> bool {
    KINDS[usize::from(b)] & kinds != 0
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
    /// A string in the word of an expansion that is in double quotes itself.
    Inner,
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
    is(b, PLAIN)
}

fn lighter(mut error: Box<SyntaxError>) -> Box<SyntaxError> {
    error.light = true;
    error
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

/// Where a word is, for how the shell shows the `$'...'` in it.
#[derive(Clone, Copy, PartialEq)]
enum Strung {
    No,
    /// In an expansion that is in double quotes, at any depth.
    Inside,
    /// There, and in the word of `${x-...}`, where the quotes go.
    Word,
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
    /// Whether there can be aliases. At a prompt, they can come with the next line.
    aliased: bool,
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
    strung: Strung,
    /// Whether this is in a word, and not at its start.
    inner: bool,
    /// Whether that word is a here-document, where `$'` has no meaning.
    here: bool,
    /// Whether this only looks for the end of a word.
    scanning: bool,
    /// Set where the text has two readings, so that its word starts again.
    unclear: bool,
    /// Whether each word is read as if it had some.
    careful: bool,
    /// Whether the text ends where the input does, as `Input::hold` says, and
    /// an expansion without its end fails when it runs.
    exact: bool,
    empties: Empties,
    /// Whether the rest of an expansion is all of that text, without its brace.
    closed: bool,
    /// Whether the text is that of a string for another level.
    again: bool,
    /// Whether the text of a prompt has to be right.
    strict: bool,
    /// Whether the text is a prompt, where a backslash before a double quote goes.
    prompts: bool,
    /// The single quotes of the text that was looked through last, each from
    /// its second one to its first as `Input::left` has them.
    quotes: Vec<Range<usize>>,
    /// Why the last expansion failed.
    cause: Option<Cause>,
    /// What `Varying` says about the string that is being read.
    hides: bool,
    replaces: bool,
    /// Whether the word at the end can be the name of a command, if that is the question.
    typed: Option<bool>,
}

/// What an empty `$''` is. It keeps a pattern from being none, but in
/// `"${x^^${y:-$''}}"` the original forgets it.
#[derive(Clone, Copy, PartialEq)]
enum Empties {
    Stay,
    /// The same, in such a pattern outside the inner expansion.
    Outer,
    Vanish,
}

pub fn push(parts: &mut Vec<Part>, byte: u8) {
    push_all(parts, &[byte]);
}

/// Make room for one more where few have many, so a list of two has no room for
/// four.
fn make_room<T>(list: &mut Vec<T>) {
    if list.capacity() == 0 {
        *list = Vec::with_capacity(1);
    } else if list.len() == list.capacity() {
        list.reserve_exact(list.len());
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
        let aliased = input.is_stdin() || host.has_aliases();
        Self {
            input,
            host,
            pending: Vec::new(),
            dialect,
            word_at: None,
            alias_at: None,
            aliased,
            keeps: false,
            endless: None,
            header: 0,
            respelled: Vec::new(),
            inside: false,
            strung: Strung::No,
            inner: false,
            here: false,
            scanning: false,
            unclear: false,
            careful: false,
            exact: false,
            empties: Empties::Stay,
            again: false,
            strict: false,
            prompts: false,
            closed: false,
            quotes: Vec::new(),
            cause: None,
            hides: false,
            replaces: false,
            typed: None,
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
        let first = self
            .respelled
            .partition_point(|(part, _)| part.start < start);
        for (part, new) in &self.respelled[first..] {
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
        Err(Box::new(SyntaxError {
            line: self.input.line,
            message: message.into(),
            reasons: Vec::new(),
            light: false,
            in_quotes: false,
            source: None,
        }))
    }

    fn unclosed<T>(&self, line: usize, close: char) -> Parsed<T> {
        Err(Box::new(SyntaxError {
            line,
            message: [UNCLOSED, format!(" matching `{close}'").as_bytes()].concat(),
            reasons: Vec::new(),
            light: false,
            in_quotes: true,
            source: None,
        }))
    }

    /// Report the token at the current position.
    fn unexpected<T>(&mut self) -> Parsed<T> {
        self.skip_blank();
        let line = self.input.line;
        let start = self.input.pos;
        let Some(first) = self.at(0) else {
            return Err(Box::new(SyntaxError {
                line,
                message: AT_END.to_vec(),
                reasons: Vec::new(),
                light: false,
                in_quotes: false,
                source: None,
            }));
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
        Err(Box::new(SyntaxError {
            line,
            message,
            reasons: Vec::new(),
            light: false,
            in_quotes: false,
            source: Some(self.input.line_around(start).to_vec()),
        }))
    }

    fn nest(&self) -> Parsed<()> {
        if self.host.deep() {
            return self.fail("syntax error: commands are nested too deeply");
        }
        Ok(())
    }

    /// Skip blanks and a comment.
    #[inline(always)]
    fn skip_blank(&mut self) {
        if let None | Some(b' ' | b'\t' | b'\\' | b'#') = self.input.peek() {
            self.skip_blanks();
        }
    }

    #[inline(never)]
    fn skip_blanks(&mut self) {
        let blanks = self.input.run(0, |b| matches!(b, b' ' | b'\t'));
        self.input.pass(blanks);
        if self.input.peek().is_some_and(|b| b != b'\\' && b != b'#') {
            return;
        }
        while let Some(b' ' | b'\t') = self.at(0) {
            self.skip(1);
        }
        if self.at(0) == Some(b'#') && !self.dialect.no_comments {
            self.input.pass_line(self.host);
        }
    }

    /// The operator at the current position.
    #[inline(always)]
    fn operator(&mut self) -> Option<&'static str> {
        match self.at(0) {
            Some(b) if is(b, OPERATORS) => self.longest(b),
            _ => None,
        }
    }

    /// The longest operator that starts with this byte. A byte is examined only after the one
    /// before it matched.
    #[inline(never)]
    fn longest(&mut self, first: u8) -> Option<&'static str> {
        let alone = match first {
            b';' => ";",
            b'&' => "&",
            b'|' => "|",
            b'<' => "<",
            b'>' => ">",
            b'(' => return Some("("),
            _ => return Some(")"),
        };
        let bash = self.dialect.bash;
        Some(match (first, self.at(1)) {
            (b';', Some(b';')) if bash && self.at(2) == Some(b'&') => ";;&",
            (b';', Some(b';')) => ";;",
            (b';', Some(b'&')) => ";&",
            (b'&', Some(b'&')) => "&&",
            (b'&', Some(b'>')) if bash && self.at(2) == Some(b'>') => "&>>",
            (b'&', Some(b'>')) if bash => "&>",
            (b'|', Some(b'|')) => "||",
            (b'|', Some(b'&')) if bash => "|&",
            (b'<', Some(b'<')) => match self.at(2) {
                Some(b'<') if bash => "<<<",
                Some(b'-') => "<<-",
                _ => "<<",
            },
            (b'<', Some(b'&')) => "<&",
            (b'<', Some(b'>')) => "<>",
            (b'>', Some(b'>')) => ">>",
            (b'>', Some(b'&')) => ">&",
            (b'>', Some(b'|')) => ">|",
            _ => alone,
        })
    }

    #[inline(always)]
    fn take(&mut self, operator: &str) -> bool {
        self.skip_blank();
        let found = self.at(0) == operator.bytes().next() && self.operator() == Some(operator);
        if found {
            self.input.pass(operator.len());
        }
        found
    }

    /// The reserved word at the current position.
    #[inline]
    fn keyword(&mut self) -> Option<&'static str> {
        self.skip_blank();
        if !is(self.at(0)?, RESERVED | QUOTES) {
            return None;
        }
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
        let len = self.input.run(0, |b| !is(b, ENDS | QUOTES | SINGLE));
        if self.input.byte_at(len).is_none_or(|b| b == b'\\') {
            // The word can go on with the next line. The last of these is `time`, which
            // `pipeline` looks for.
            let own = if self.dialect.bash { 4 } else { 0 };
            let mut words = KEYWORDS[..COMMON + own].iter().copied();
            return words.find(|word| self.is_word(word));
        }
        if self.input.byte_at(len).is_some_and(|b| is(b, QUOTES | SINGLE)) {
            return None;
        }
        Some(match self.input.text_at(0, len) {
            b"!" => "!",
            b"{" => "{",
            b"}" => "}",
            b"if" => "if",
            b"fi" => "fi",
            b"do" => "do",
            b"in" => "in",
            b"for" => "for",
            b"done" => "done",
            b"then" => "then",
            b"else" => "else",
            b"elif" => "elif",
            b"case" => "case",
            b"esac" => "esac",
            b"until" => "until",
            b"while" => "while",
            b"[[" => "[[",
            b"]]" if self.dialect.bash => "]]",
            b"coproc" if self.dialect.bash => "coproc",
            b"select" if self.dialect.bash => "select",
            b"function" if self.dialect.bash => "function",
            _ => return None,
        })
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
        if !self.pending.is_empty() {
            self.here_documents()?;
        }
        Ok(true)
    }

    /// The newline after the last command of a list. In bash, one that is only a word has the line
    /// behind the here-documents that start there: the reader looks for its next word.
    fn newline_of(&mut self, list: &mut List) -> Parsed<bool> {
        self.skip_blank();
        let waits = self.dialect.bash && !self.pending.is_empty();
        let line = self.input.line;
        let found = self.newline()?;
        if let (true, true, Some(item)) = (found, waits, list.0.last_mut()) {
            let and_or = &mut item.and_or;
            let last = and_or
                .rest
                .last_mut()
                .map_or(&mut and_or.first, |(_, last)| last);
            if let Some(command) = last.commands.last_mut() {
                let word = matches!(&command.kind, Kind::Simple(simple)
                    if simple.words.len() == 1 && simple.assignments.is_empty());
                if word && command.redirects.is_empty() {
                    command.line += self.input.line - line - 1;
                }
            }
        }
        Ok(found)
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
        while !self.newline_of(&mut list)? {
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
            line: !separated && self.at(0) == Some(b'\n'),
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
            if !self.item(&mut list)? && !self.newline_of(&mut list)? {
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
            self.skip_blank();
            if self.at(0) == Some(b'!') && self.keyword() == Some("!") {
                self.input.pass(1);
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
            self.skip_blank();
            if self.at(0) != Some(b'|') {
                break;
            }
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
    #[inline(always)]
    fn aliases(&mut self) -> bool {
        self.skip_blank();
        self.aliased && self.host.has_aliases() && self.replace_aliases()
    }

    fn replace_aliases(&mut self) -> bool {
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
                "[[" => Kind::Test(self.test()?.into()),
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
            Kind::For(_) | Kind::Case { .. } => Some(self.spelled(whole, self.header)),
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
        Ok(Kind::For(Box::new(For {
            name,
            words,
            body,
            menu,
        })))
    }

    /// The rest of `for ((first; condition; step))`.
    fn count(&mut self) -> Parsed<Kind> {
        let whole = self.input.pos;
        self.skip(2);
        let mut parts: Box<[Vec<Part>; 3]> = Default::default();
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
            return failed.map_err(|mut error| {
                error.source = source;
                error
            });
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
            if simple.words.is_empty() {
                self.name_comes();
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
            if simple.words.is_empty() {
                // Most commands have no more than an argument.
                simple.words.reserve_exact(2);
            }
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
    #[inline]
    fn assignment(&mut self, operand: bool) -> Parsed<Option<Assignment>> {
        let len = self.input.run(0, name_byte);
        // Nearly always the next byte shows that this is a word.
        match self.input.byte_at(len) {
            Some(b'=' | b'+' | b'[' | b'\\') | None => self.assigned(operand, len),
            _ => Ok(None),
        }
    }

    /// The rest, after so many bytes of a name.
    fn assigned(&mut self, operand: bool, mut len: usize) -> Parsed<Option<Assignment>> {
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
        self.input.pass(len);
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
            return failed.map_err(|mut error| {
                error.line = line;
                error
            });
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

    /// The word behind a redirection, which is no number in front of another one.
    fn place(&mut self) -> Parsed<Word> {
        self.skip_blank();
        if !self.is_descriptor() {
            if let Some(word) = self.operand()? {
                return Ok(word);
            }
        }
        self.unexpected()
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

    /// Whether the number of a descriptor is here, in front of a redirection of its own.
    fn is_descriptor(&mut self) -> bool {
        let mut digits = 0;
        while self.at(digits).is_some_and(|b| b.is_ascii_digit()) {
            digits += 1;
        }
        digits > 0 && matches!(self.at(digits), Some(b'<' | b'>'))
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
        let word = self.place()?;
        Ok(Some(match operator {
            "<<<" => Target::Text(word),
            _ => Target::Both {
                word,
                append: operator == "&>>",
            },
        }))
    }

    #[inline]
    fn redirect(&mut self) -> Parsed<Option<Redirect>> {
        self.skip_blank();
        match self.at(0) {
            Some(b) if is(b, REDIRECTS) => self.redirection(),
            _ => Ok(None),
        }
    }

    #[inline(never)]
    fn redirection(&mut self) -> Parsed<Option<Redirect>> {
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
        let mut fd = None;
        if digits > 0 {
            let digits = std::str::from_utf8(self.input.slice(start)).ok();
            fd = digits.and_then(|digits| digits.parse().ok());
            if fd.is_none() {
                // Too large a number for a descriptor is a word.
                self.input.pos = start;
                return Ok(None);
            }
        }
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
            if self.is_descriptor() {
                return self.unexpected();
            }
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
        // Measured: in 2>&1>file the 1 is what >& copies.
        let word = match operator {
            ">&" | "<&" => self.operand()?,
            _ => Some(self.place()?),
        };
        let Some(word) = word else {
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
            let mut ended = true;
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
                        return Err(Box::new(SyntaxError {
                            line: pending.line,
                            message,
                            reasons: Vec::new(),
                            light: false,
                            in_quotes: false,
                            source: None,
                        }));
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
                        // Text that is read twice has its warning once.
                        let silent = self.scanning || self.typed.is_some();
                        if !silent && self.input.is_new_warning() {
                            self.host.warn(last.max(pending.line), &message);
                        }
                        self.input.reopen();
                    } else if self.input.is_stdin() {
                        // Of the lines that such a key ends, only one in a
                        // here-document does not count.
                        self.input.line -= 1;
                    }
                    ended = false;
                    break;
                };
                let mut line = &line[..];
                if !continued {
                    joined.clear();
                    start = text.len();
                }
                // The tabs before the joined line go, also those after a lone backslash.
                if pending.strip && joined.is_empty() {
                    let tabs = line.iter().take_while(|&&b| b == b'\t').count();
                    line = &line[tabs..];
                }
                let body = line.strip_suffix(b"\n").unwrap_or(line);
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
            } else if pending.quoted || self.scanning {
                Part::Quoted(text)
            } else {
                let mut input = Input::inner(text, first);
                input.exact = true;
                let mut parser = Parser::new(&mut input, self.host);
                parser.typed = self.typed.filter(|_| !ended);
                let word = parser.here_text();
                self.typed = parser.typed.or(self.typed);
                let word = word?;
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
        let (start, line) = (self.input.pos, self.input.line);
        let parts = self.word(Mode::Here)?;
        self.tell_strings();
        Ok(Word(vec![self.string(start, line, true, parts)]))
    }

    /// The same, where an expansion without its end is an error now.
    pub fn prompt_text(&mut self) -> Parsed<Word> {
        self.strict = true;
        self.prompts = self.dialect.bash;
        self.here_text()
    }

    /// Text in double quotes, with them, or that of a here-document, which is
    /// read again for another compatibility level.
    pub fn again(&mut self, here: bool) -> Vec<Part> {
        (self.inner, self.here) = (true, here);
        (self.careful, self.exact, self.again) = (true, true, true);
        let mode = if here { Mode::Here } else { Mode::Word };
        self.word_with(mode, &[]).unwrap_or_default()
    }

    /// The rest of a string in double quotes. One in the word of an expansion
    /// in such a string is part of that one.
    fn double(&mut self, inner: bool) -> Parsed<Part> {
        if inner {
            return Ok(Part::Double(self.word(Mode::Inner)?));
        }
        let outer = (self.hides, self.replaces);
        (self.hides, self.replaces) = (false, false);
        let (start, line) = (self.input.pos, self.input.line);
        let parts = self.word(Mode::Double);
        let part = parts.map(|parts| self.string(start - 1, line, false, parts));
        (self.hides, self.replaces) = outer;
        part
    }

    /// A string that began at `start`, with its source if that can be read in
    /// two ways.
    fn string(&self, start: usize, line: usize, here: bool, parts: Vec<Part>) -> Part {
        let varies = self.dialect.bash && (self.hides || self.replaces);
        if !varies || self.keeps || self.scanning || self.again {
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

    /// The parts of text up to the end its mode gives, which stays for `Word`
    /// and is consumed for the others. A text that has its end from a search
    /// can have such characters too. `quotes` are the pairs of single quotes
    /// that hide something in it.
    fn word_with(&mut self, mode: Mode, quotes: &[Range<usize>]) -> Parsed<Vec<Part>> {
        let begins = self.input.pos;
        let mut parts = Vec::new();
        match self.walk(mode, quotes, &mut parts) {
            Err(error) if self.exact && !mode.is_arithmetic() => {
                let part = self.failed(&error, begins);
                parts.push(part);
            }
            result => result?,
        }
        self.tell_all(mode, begins, &mut parts);
        Ok(parts)
    }

    /// The message about an expansion with no meaning names all of the text that has it, such
    /// as a word or what is in double quotes. All of those in a text share one copy of it.
    fn tell_all(&self, mode: Mode, begins: usize, parts: &mut [Part]) {
        let mut shared = None;
        for part in parts {
            let Part::Param(param) = part else { continue };
            if let Op::Bad(text) = &mut param.op {
                let all = shared.get_or_insert_with(|| self.whole_text(mode, begins));
                *text = Rc::clone(all);
            }
        }
    }

    /// The text from `begins`, without the end that its mode gives.
    fn whole_text(&self, mode: Mode, begins: usize) -> Rc<[u8]> {
        let all = self.input.slice(begins);
        let end = match mode {
            Mode::Double | Mode::Inner => &b"\""[..],
            Mode::Brace | Mode::QuotedBrace | Mode::HereBrace | Mode::Kept => b"}",
            Mode::Index | Mode::Key => b"]",
            Mode::Arith => b"))",
            _ => b"",
        };
        let mut rest = all.strip_suffix(end).unwrap_or(all);
        let mut text = Vec::new();
        while let [first, after @ ..] = rest {
            let pair = *first == b'\\' && !after.is_empty();
            // The quotes around the text are not there, nor what kept one from them.
            let drops = pair && mode == Mode::Double && after[0] == b'"';
            let (shown, left) = rest.split_at(1 + usize::from(pair));
            text.extend(&shown[usize::from(drops)..]);
            rest = left;
        }
        text.into()
    }

    fn walk(&mut self, mode: Mode, quotes: &[Range<usize>], parts: &mut Vec<Part>) -> Parsed<()> {
        let opened = self.input.line;
        let quoted = mode.is_quoted();
        let exact = self.exact;
        let mut depth = 0;
        let mut hidden = false;
        // The `?` of `a ? b : c` whose colon is still to come.
        let mut choices = 0;
        loop {
            let Some(b) = self.at(0) else {
                return match mode {
                    _ if exact && (!mode.is_arithmetic() || mode == Mode::Slice) => Ok(()),
                    Mode::Word if depth > 0 => self.unclosed(opened, ')'),
                    Mode::Count => self.unclosed(opened, ')'),
                    Mode::Word | Mode::Here => Ok(()),
                    Mode::Double | Mode::Inner => self.unclosed(opened, '"'),
                    Mode::Pattern | Mode::Regex if depth == 0 => Ok(()),
                    Mode::Arith | Mode::Pattern | Mode::Regex => self.unclosed(opened, ')'),
                    Mode::Index => self.unclosed(opened, '}'),
                    _ => self.unclosed(opened, '}'),
                };
            };
            let len = match mode {
                Mode::Double | Mode::Inner | Mode::Here => {
                    self.input.run(0, |b| !is(b, QUOTES))
                }
                Mode::Word => self.input.run(0, |b| !is(b, ENDS | QUOTES | SINGLE)),
                _ => 0,
            };
            if len > 0 {
                let start = self.input.pos;
                self.skip(len);
                push_all(parts, self.input.slice(start));
                continue;
            }
            // These come most, and the text of an expansion is all that has others for them.
            match (b, mode) {
                (b'$', _) if quotes.is_empty() => {
                    self.dollar(mode, parts)?;
                    continue;
                }
                (b'"', Mode::Double | Mode::Inner) if !exact => {
                    self.input.pass(1);
                    return Ok(());
                }
                (b' ' | b'\t' | b'\n' | b';' | b')' | b'|', Mode::Word) if depth == 0 && !exact => {
                    return Ok(());
                }
                _ => {}
            }
            let left = self.input.left();
            let within = quotes.iter().any(|q| q.start < left && left < q.end);
            match (b, mode) {
                (b'\'', Mode::QuotedBrace | Mode::HereBrace | Mode::Kept) => {
                    self.hides = true;
                    // Up to the second one, most have only plain text.
                    let clear = |b| !b"'\"\\`$}<>".contains(&b);
                    let len = 1 + self.input.run(1, clear);
                    if exact || !self.dialect.hiding {
                        self.skip(1);
                        push(parts, b);
                    } else if self.input.byte_at(len) == Some(b) {
                        self.skip(len + 1);
                        let start = self.input.pos - len - 1;
                        push_all(parts, self.input.slice(start));
                    } else {
                        return self.unclear();
                    }
                }
                (b'\\', Mode::QuotedBrace | Mode::HereBrace)
                    if self.dialect.hiding && self.raw(1) == Some(b'\'') =>
                {
                    self.skip(2);
                    push_all(parts, b"\\'");
                }
                // Such a dollar sign is not the start of a string.
                (b'$', _) if within && self.at(1) == Some(b'\'') => {
                    self.skip(1);
                    push(parts, b);
                }
                (b'$', _) if within && self.at(1) == Some(b'"') => self.skip(1),
                (b'"', Mode::QuotedBrace | Mode::HereBrace) if within => self.skip(1),
                (b'"', Mode::Kept) if within => {
                    self.skip(1);
                    push(parts, b);
                }
                (b'"', Mode::Kept) => {
                    self.skip(1);
                    push(parts, b);
                    parts.extend(self.word(Mode::Double)?);
                    push(parts, b);
                }
                (b'\\', Mode::Kept) if matches!(self.raw(1), Some(b'}' | b'\'')) => {
                    let next = self.raw(1).unwrap_or(b);
                    self.skip(2);
                    push_all(parts, &[b, next]);
                }
                (b'\\', Mode::Kept) if self.raw(1) == Some(b) => {
                    self.skip(2);
                    push(parts, b);
                }
                // Its commands can have a brace.
                (
                    b'<' | b'>',
                    Mode::Brace | Mode::Match | Mode::Key | Mode::QuotedBrace | Mode::HereBrace,
                ) if !exact && self.is_process() => {
                    return self.unclear();
                }
                (b'<' | b'>', Mode::Word | Mode::Brace | Mode::Match)
                    if depth == 0 && self.is_process() =>
                {
                    self.nest()?;
                    let start = self.input.pos;
                    let list = Rc::new(self.substitution()?);
                    if self.keeps {
                        self.respell(start, self.input.pos, substitution(&[b, b'('], &list));
                    }
                    let read = b == b'<';
                    make_room(parts);
                    parts.push(Part::Process { list, read });
                }
                (b'(', Mode::Word) if self.dialect.groups && (depth > 0 || opens_group(parts)) => {
                    depth += 1;
                    self.skip(1);
                    push(parts, b);
                }
                (b')', Mode::Word) if depth > 0 => {
                    depth -= 1;
                    self.skip(1);
                    push(parts, b);
                }
                (_, Mode::Word) if depth == 0 && ends_word(b) && !exact => return Ok(()),
                (b'}' | b'/', Mode::Match) if !exact => return Ok(()),
                (b'}', Mode::Slice) if !hidden => return Ok(()),
                (b':', Mode::Slice) if !hidden && depth == 0 => {
                    if choices == 0 {
                        return Ok(());
                    }
                    choices -= 1;
                    self.skip(1);
                    push(parts, b);
                }
                (b'?', Mode::Slice) if !hidden && depth == 0 => {
                    choices += 1;
                    self.skip(1);
                    push(parts, b);
                }
                (b';', Mode::Count) if !hidden && depth == 0 => return Ok(()),
                (b')', Mode::Count) if !hidden && depth == 0 => return Ok(()),
                (b'[', Mode::Index | Mode::Key) => {
                    depth += 1;
                    self.skip(1);
                    push(parts, b);
                }
                (b']', Mode::Index | Mode::Key) if depth > 0 => {
                    depth -= 1;
                    self.skip(1);
                    push(parts, b);
                }
                (b'(', Mode::Pattern | Mode::Regex)
                    if depth > 0 || mode == Mode::Regex || opens_group(parts) =>
                {
                    depth += 1;
                    self.skip(1);
                    push(parts, b);
                }
                (b')', Mode::Pattern | Mode::Regex) if depth > 0 => {
                    depth -= 1;
                    self.skip(1);
                    push(parts, b);
                }
                (_, Mode::Pattern | Mode::Regex)
                    if depth == 0 && ends_word(b) && !exact && (b, mode) != (b'|', Mode::Regex) =>
                {
                    return Ok(());
                }
                (b'}', Mode::Brace | Mode::QuotedBrace | Mode::HereBrace)
                | (b'"', Mode::Double | Mode::Inner)
                    if !exact =>
                {
                    self.skip(1);
                    return Ok(());
                }
                // It is text if the bracket still comes in the same word.
                (b'}', Mode::Key) if !exact => return self.unclear(),
                // Here the quote does not hide the end of the word.
                (b'\'', Mode::Key) if !exact && self.inside && !self.dialect.hiding => {
                    return self.unclear();
                }
                (b'"', Mode::Double | Mode::Inner) => self.skip(1),
                (b']', Mode::Index | Mode::Key) => {
                    self.skip(1);
                    return Ok(());
                }
                (b'(', _) if !hidden && mode.is_arithmetic() => {
                    depth += 1;
                    self.skip(1);
                    push(parts, b);
                }
                (b')', Mode::Slice) if depth == 0 => {
                    self.skip(1);
                    push(parts, b);
                }
                (b')', _) if !hidden && mode.is_arithmetic() => {
                    if depth == 0 {
                        if self.at(1) != Some(b')') {
                            return self.unexpected();
                        }
                        self.skip(2);
                        return Ok(());
                    }
                    self.skip(1);
                    depth -= 1;
                    push(parts, b);
                }
                (b'\\', _)
                    if mode.is_arithmetic() && matches!(self.raw(1), Some(b'(' | b')' | b'\'')) =>
                {
                    let next = self.raw(1).unwrap_or(b);
                    self.skip(2);
                    push(parts, b);
                    push(parts, next);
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
                    push(parts, b);
                    loop {
                        let Some(b) = self.raw(0) else {
                            return self.unclosed(line, '\'');
                        };
                        self.skip(1);
                        push(parts, b);
                        if b == b'\'' {
                            break;
                        }
                    }
                }
                (b'"', _) if !quoted || matches!(mode, Mode::QuotedBrace | Mode::HereBrace) => {
                    let mark = exact.then(|| self.input.mark());
                    self.skip(1);
                    let string = self.double(quoted);
                    if let Some(mark) = mark {
                        // One that is left over is nothing.
                        if quoted && string.is_err() {
                            self.cause = None;
                            self.input.rewind(mark);
                            self.skip(1);
                            continue;
                        }
                        self.input.keep(mark);
                    }
                    let string = string?;
                    make_room(parts);
                    parts.push(string);
                }
                (b'\'', _) if !quoted => {
                    self.skip(1);
                    let line = self.input.line;
                    let start = self.input.pos;
                    while self.raw(0) != Some(b'\'') {
                        if self.raw(0).is_none() {
                            return self.unclosed(line, '\'');
                        }
                        self.skip(self.input.run(0, |b| b != b'\''));
                    }
                    make_room(parts);
                    parts.push(Part::Quoted(self.input.slice(start).to_vec()));
                    self.skip(1);
                }
                (b'\\', _) => {
                    let next = self.raw(1);
                    let escapes = match next {
                        None => false,
                        Some(b'$' | b'`' | b'\\') => true,
                        Some(b'"') if mode == Mode::Here => self.prompts,
                        Some(b'"') => !mode.is_arithmetic(),
                        Some(b'}') if matches!(mode, Mode::QuotedBrace | Mode::HereBrace) => true,
                        Some(_) => !quoted || mode == Mode::Inner,
                    };
                    self.skip(1);
                    match next {
                        Some(c) if escapes => {
                            self.skip(1);
                            make_room(parts);
                            parts.push(Part::Quoted(vec![c]));
                        }
                        _ => push(parts, b),
                    }
                }
                (b'$', _) => self.dollar(mode, parts)?,
                (b'`', _) => {
                    let part = self.backquote(mode)?;
                    make_room(parts);
                    parts.push(part);
                }
                _ => {
                    let start = self.input.pos;
                    self.skip(self.input.run(0, is_plain).max(1));
                    push_all(parts, self.input.slice(start));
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
            Some(b'{') if self.scanning => {
                self.skip(2);
                self.over_expansion(
                    match mode {
                        Mode::Here | Mode::HereBrace => Mode::HereBrace,
                        _ if quoted => Mode::QuotedBrace,
                        _ => Mode::Brace,
                    },
                    None,
                )?;
                Part::Quoted(Vec::new())
            }
            Some(b'{') => {
                self.skip(2);
                let outer = (self.empties, self.strung);
                if self.empties == Empties::Outer {
                    self.empties = Empties::Vanish;
                }
                if quoted || self.strung != Strung::No {
                    self.strung = Strung::Inside;
                }
                let part = self.braced(mode);
                (self.empties, self.strung) = outer;
                part?
            }
            Some(b'(') => {
                let start = self.input.pos;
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
                        let part = if self.dialect.late_groups {
                            self.late_substitution()
                        } else {
                            self.substitution().map(|list| Part::Command(Rc::new(list)))
                        };
                        if let (true, Ok(Part::Command(list))) = (self.keeps, &part) {
                            self.respell(start, self.input.pos, substitution(b"$(", list));
                        }
                        let ends = endless.is_none() && self.at(0).is_none();
                        let endless = if ends && begins { Some(line) } else { endless };
                        part.map_err(|error| self.or_endless(error, endless))?
                    }
                }
            }
            Some(b'\'')
                if match mode {
                    Mode::Index | Mode::Key => !self.here,
                    Mode::QuotedBrace => self.dialect.inner_quotes && !self.here,
                    _ => !quoted || mode == Mode::Kept,
                } =>
            {
                self.skip(2);
                let text = self.shown_quoted(mode)?;
                if text.is_empty() && self.empties == Empties::Vanish {
                    return Ok(());
                }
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
                let inner = self.double(quoted)?;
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
                self.input.pass(2);
                simple(Name::Special(b))
            }
            Some(b) if name_byte(b) => {
                self.input.pass(1);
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
            self.input.pass(self.input.run(0, name_byte));
        }
        self.input.slice(start).to_vec()
    }

    /// The part for `$(...)` where groups such as `@(a|b)` in it are an error
    /// that waits until it runs.
    fn late_substitution(&mut self) -> Parsed<Part> {
        let (start, line) = (self.input.pos, self.input.line);
        let mark = self.input.mark();
        let list = self.substitution();
        let Err(error) = list else {
            self.input.keep(mark);
            return list.map(|list| Part::Command(Rc::new(list)));
        };
        let cause = self.cause.take();
        self.input.rewind(mark);
        self.dialect.groups = true;
        let ends = self.substitution().is_ok();
        self.dialect.groups = false;
        if !ends {
            self.cause = cause;
            return Err(error);
        }
        let text = self.input.slice(start);
        let text = text[2..text.len() - 1].to_vec();
        Ok(Part::Late(Source { text, line }.into()))
    }

    /// The commands of `$(...)`.
    fn substitution(&mut self) -> Parsed<List> {
        let flags = (self.inner, self.here, self.exact);
        let more = (self.again, self.hides, self.replaces, self.dialect);
        let empties = std::mem::replace(&mut self.empties, Empties::Stay);
        let strung = std::mem::replace(&mut self.strung, Strung::No);
        (self.inner, self.here, self.exact) = (false, false, false);
        if std::mem::take(&mut self.again) {
            // The level counts for these when they run.
            self.dialect.kept_quotes = false;
            self.dialect.hiding = self.host.dialect().hiding;
        }
        // A here-document inside belongs to the inner commands.
        let pending = std::mem::take(&mut self.pending);
        let list = self.substituted();
        self.pending = pending;
        (self.inner, self.here, self.exact) = flags;
        (self.again, self.hides, self.replaces, self.dialect) = more;
        (self.empties, self.strung) = (empties, strung);
        list.inspect_err(|error| {
            let start = &b"command substitution: "[..];
            let message = [start, &error.message].concat();
            self.cause = Some(Cause::Message(message));
        })
    }

    fn substituted(&mut self) -> Parsed<List> {
        self.skip(2);
        let list = self.commands();
        // The end of the text is the end of this first.
        let ends = |error: &Box<SyntaxError>| error.message == AT_END;
        if self.at(0).is_none() && list.as_ref().err().is_none_or(ends) {
            let reasons = list.err().map_or(Vec::new(), |error| error.reasons);
            let failed = self.unclosed(self.input.line, ')');
            return failed.map_err(|mut error| {
                (error.reasons, error.in_quotes) = (reasons, false);
                error
            });
        }
        let list = list?;
        if !self.take(")") {
            return self.unexpected();
        }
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
        if self.unclear {
            self.pending = outer;
            self.input.keep(mark);
            return self.unclear();
        }
        self.cause = None;
        let endless = parts.is_none() && self.at(0).is_none();
        let parts = parts.map(|parts| self.expression(start, parts));
        self.pending = outer;
        // Text inside is read again with its outer command, and must not
        // be tried again each time.
        if let Some(place) = place.filter(|_| !self.input.is_held()) {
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
    fn or_endless(&self, error: Box<SyntaxError>, endless: Option<usize>) -> Box<SyntaxError> {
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
        // `${!x}` is about the parameter that x names, and `${!#}` about the
        // last one, but `${!}` and `${!-x}` are about `$!`.
        let indirect = bash
            && self.at(0) == Some(b'!')
            && self
                .at(1)
                .is_some_and(|b| name_byte(b) || b"#@*?".contains(&b));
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
        if !indirect && self.at(0) == Some(b'#') && self.at(1).is_some_and(|b| b != b'}') {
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
            return self.bad(start, opened);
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
            if self.exact && !colon {
                self.cause = Some(Cause::Bad);
            }
            return self.unclosed(opened, '}');
        };
        let operated = Param {
            name,
            indirect,
            bare: false,
            op: Op::Value,
        };
        let operates = match colon {
            true => !b"}-=?+".contains(&action),
            false => b"#%/^,~".contains(&action),
        };
        if mode != Mode::Here || !self.exact || self.strict || !operates {
            return self.operation(operated, (action, colon), mode, (start, opened));
        }
        let (held, end) = self.hold_first()?;
        self.closed = true;
        let part = self.operation(operated, (action, colon), mode, (start, opened));
        self.closed = false;
        self.input.hold(held);
        self.skip(self.input.left().saturating_sub(end));
        part
    }

    /// The operation of an expansion after its name, up to the brace.
    fn operation(
        &mut self,
        param: Param,
        (action, colon): (u8, bool),
        mode: Mode,
        (start, opened): (usize, usize),
    ) -> Parsed<Part> {
        let quoted = mode.is_quoted();
        let bash = self.dialect.bash;
        let through = param.indirect && matches!(param.name, Name::Special(b'#' | b'@' | b'?'));
        let indirect = param.indirect;
        let every = matches!(param.name, Name::Special(b'@'));
        let param = |op| Ok(Part::Param(Box::new(Param { op, ..param })));
        match action {
            b'^' | b',' | b'~' if through => self.bad(start, opened),
            b'@' if indirect && !every && self.at(1) == Some(b'}') => self.bad(start, opened),
            b'}' if !colon => {
                self.skip(1);
                param(Op::Value)
            }
            b'-' | b'=' | b'?' | b'+' => {
                self.skip(1 + usize::from(colon));
                let begins = self.input.pos;
                if self.strung == Strung::Inside {
                    self.strung = Strung::Word;
                }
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
                param(Op::Test {
                    colon,
                    action,
                    word,
                })
            }
            b'#' | b'%' if !colon => {
                let longest = self.at(1) == Some(action);
                self.skip(1 + usize::from(longest));
                // Quotes in a pattern count even inside double quotes.
                let mut pattern = self.word(Mode::Brace)?;
                mark_tildes(&mut pattern, false);
                param(Op::Trim {
                    suffix: action == b'%',
                    longest,
                    pattern: Word(pattern),
                })
            }
            _ if bash => match self.bash_operation(action, colon, quoted)? {
                Some(op) => param(op),
                None => self.bad(start, opened),
            },
            _ => self.bad(start, opened),
        }
    }

    /// The operations of `${...}` that only bash has.
    fn bash_operation(&mut self, action: u8, colon: bool, quoted: bool) -> Parsed<Option<Op>> {
        let opened = self.input.line;
        let closed = self.closed;
        if colon {
            // Not so for the expansions inside.
            self.closed = false;
            self.skip(1);
            if self.at(0) == Some(b'}') || closed && self.at(0).is_none() {
                return Ok(None);
            }
            let held = match self.exact && !closed {
                true => Some(self.hold_expansion()?),
                false => None,
            };
            let offset = self.word(Mode::Slice)?;
            let mut length = None;
            if self.at(0) == Some(b':') {
                self.skip(1);
                let mut rest = self.word(Mode::Slice)?;
                // Another colon is an error of the expression.
                while self.at(0) == Some(b':') {
                    self.skip(1);
                    push(&mut rest, b':');
                    rest.extend(self.word(Mode::Slice)?);
                }
                length = Some(rest.into());
            }
            held.map(|held| self.input.hold(held));
            if !closed && self.at(0) != Some(b'}') {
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
                // After # and % it is a plain character, as in ${x/#~/$HOME}.
                if matches!(place, Place::First | Place::Every) {
                    mark_tildes(&mut pattern, false);
                }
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
                    None if closed => {}
                    None => return self.unclosed(opened, '}'),
                }
                Op::Replace {
                    place,
                    pattern: Word(pattern).into(),
                    text: Word(text).into(),
                }
            }
            b'^' | b',' | b'~' => {
                let all = next == Some(action);
                self.skip(all.into());
                let outer = self.empties;
                self.empties = if quoted {
                    Empties::Outer
                } else {
                    Empties::Stay
                };
                let pattern = self.word(Mode::Brace);
                self.empties = outer;
                Op::Case {
                    letter: action,
                    all,
                    pattern: Word(pattern?),
                }
            }
            b'@' if self.at(1) == Some(b'}') && next.is_some_and(|b| b.is_ascii_alphabetic()) => {
                self.skip(2);
                Op::Transform(next.into_iter().collect())
            }
            b'@' if !self.exact => {
                let start = self.input.pos;
                if self.word(Mode::Brace).is_err() {
                    self.input.pos = start;
                    return Ok(None);
                }
                let text = self.input.slice(start);
                Op::Transform(text[..text.len() - 1].to_vec())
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
            let subscript = self.word(mode);
            if subscript.is_err() {
                self.cause = Some(Cause::Bad);
            }
            let subscript = subscript?;
            return Ok(Some(Name::Element(name, subscript.into())));
        }
        if is_special(b) {
            self.skip(1);
            return Ok(Some(Name::Special(b)));
        }
        Ok(None)
    }

    /// Skip an expansion with no meaning, which fails only if it is reached.
    fn bad(&mut self, start: usize, opened: usize) -> Parsed<Part> {
        if self.exact {
            self.cause = Some(Cause::Bad);
            return self.unclosed(opened, '}');
        }
        self.input.pos = start;
        if let Err(error) = self.word(Mode::Brace) {
            if self.unclear {
                return Err(error);
            }
            // A quote that opens in it is what bash misses.
            let quote = error.message.starts_with(UNCLOSED) && !error.message.ends_with(b"}'");
            if self.dialect.bash && quote {
                return Err(error);
            }
            return self.unclosed(opened, '}');
        }
        Ok(wrong(Op::Bad(self.input.slice(start - 2).into())))
    }

    fn backquote(&mut self, mode: Mode) -> Parsed<Part> {
        // A backslash goes before the characters that it quotes around this.
        let quotes = |c| match mode {
            Mode::Inner => c != b'"',
            _ => c == b'"' && mode.is_quoted() && mode != Mode::Here,
        };
        self.nest()?;
        let begins = self.input.pos;
        self.skip(1);
        let line = self.input.line;
        let mut text = Vec::new();
        loop {
            let Some(b) = self.raw(0) else {
                self.read_typed(&text);
                let start = b"bad substitution: no closing \"`\" in ";
                let text = [start, self.input.slice(begins)].concat();
                self.cause = Some(Cause::Message(text));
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
                    Some(c) if quotes(c) => {
                        self.skip(1);
                        text.push(c);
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
            (Err(_), Some(text)) => Ok(Part::Unparsed(Source { text, line }.into())),
            (list, _) => Ok(Part::Command(Rc::new(list?))),
        }
    }

    /// The commands of all of the text.
    pub fn whole(&mut self) -> Parsed<List> {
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
        let nested = mode == Mode::Brace && self.strung == Strung::Word;
        let bare = nested || mode == Mode::QuotedBrace;
        // The reference shows all text so, but some then has another meaning.
        let plain = |b: &u8| match nested {
            true => is_plain(*b),
            false => !b"\"'`\\${}[]:".contains(b),
        };
        if bare && text.iter().all(plain) {
            self.respell(start, self.input.pos, text.clone());
        } else if mode != Mode::QuotedBrace && !self.inside {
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
    let found = |part: &Part| match part {
        // Without colons only the first one can have a meaning.
        Part::Lit(text) if !colons => text.first() == Some(&b'~'),
        Part::Lit(text) => text.contains(&b'~'),
        _ => false,
    };
    let looked = if colons { parts.len() } else { 1 };
    if !parts.iter().take(looked).any(found) {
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
    match find_byte(source, b'\n') {
        Some(end) => [source[..end].trim_ascii_end(), b" ..."].concat().into(),
        None => source.into(),
    }
}
