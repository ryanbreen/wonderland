//! Command lines: words with quotes, variables, and patterns, and the signs that join programs.
//!
//! Only what somebody typed is taken apart. A value, whatever is in it, stays one word. What the
//! language of sh has beyond this gives `Stop::Shell`, and the line is then one for sh.
use crate::{braces, text::Bytes};
use bu_glob::Text;
use std::{collections::VecDeque, ops::Range};

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// Text, and whether quotes keep it from being a pattern.
    Text(Bytes, bool),
    Variable(Bytes),
    /// `~`, or `~` with the name of a user.
    Home(Bytes),
    /// What a template has at this place. The first goes on with the word, and each other one
    /// starts a new one.
    Values(Vec<Bytes>),
    /// A part that sh reads, such as `$(date)`, and whether it is in quotes.
    Output(Bytes, bool),
    /// An expression of JavaScript, such as that of `${pkg.name}`.
    Script(Bytes),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Word {
    pub parts: Vec<Part>,
    /// It has quotes, so it is a word also when it is empty.
    pub quoted: bool,
}

/// What a word asks of the shell.
pub trait Around {
    fn variable(&self, name: &[u8]) -> Option<Bytes>;
    fn home(&self, user: &[u8]) -> Option<Bytes>;
    fn paths(&self, pattern: &Text) -> Vec<Bytes>;
}

impl Word {
    /// The text of a word that has no quotes and nothing else that is special.
    pub fn plain(&self) -> Option<&[u8]> {
        match &self.parts[..] {
            [Part::Text(text, false)] if !self.quoted => Some(text),
            _ => None,
        }
    }
    /// Whether it starts with a name and `=`, as an argument of `export` does.
    pub fn assigns(&self) -> bool {
        matches!(self.parts.first(), Some(Part::Text(text, false))
            if text.get(name_length(text)) == Some(&b'=') && name_length(text) > 0)
    }
    /// Whether sh has to give a part of it.
    pub fn has_output(&self) -> bool {
        let given = |part: &Part| matches!(part, Part::Output(..));
        self.parts.iter().any(given)
    }
    pub fn add(&mut self, bytes: &[u8], quoted: bool) {
        match self.parts.last_mut() {
            Some(Part::Text(text, same)) if *same == quoted => text.extend(bytes),
            _ => self.parts.push(Part::Text(bytes.to_vec(), quoted)),
        }
    }
    /// This word with the parts of another one at its end.
    pub fn joined(&self, other: &Word) -> Word {
        let mut own = self.clone();
        for part in &other.parts {
            match part {
                Part::Text(text, quoted) => own.add(text, *quoted),
                part => own.parts.push(part.clone()),
            }
        }
        own
    }
    /// Take `~`, or `~` with a name, at the start for a home directory.
    pub fn find_home(&mut self) {
        let Some(Part::Text(text, false)) = self.parts.first() else {
            return;
        };
        let Some(rest) = text.strip_prefix(b"~") else {
            return;
        };
        let end = rest.iter().position(|b| *b == b'/');
        let len = match end {
            Some(len) => len,
            None if self.parts.len() == 1 => rest.len(),
            None => return,
        };
        if rest[..len].iter().all(is_of_user) {
            let (user, rest) = (rest[..len].to_vec(), rest[len..].to_vec());
            let parts = [Part::Home(user), Part::Text(rest, false)];
            self.parts.splice(..1, parts);
        }
    }
    /// The arguments that the word stands for.
    pub fn expand(&self, around: &impl Around) -> Vec<Bytes> {
        match braces::expand(self) {
            Some(words) => {
                let words = words.iter();
                words.flat_map(|word| word.expand_one(around)).collect()
            }
            None => self.expand_one(around),
        }
    }
    fn expand_one(&self, around: &impl Around) -> Vec<Bytes> {
        let mut done: Vec<Text> = Vec::new();
        let mut now = Text::default();
        let mut keeps = self.quoted;
        for part in &self.parts {
            match part {
                Part::Text(text, quoted) => now.add(text, *quoted),
                Part::Variable(name) => {
                    now.add(&around.variable(name).unwrap_or_default(), true);
                }
                Part::Home(user) => match around.home(user) {
                    Some(home) => now.add(&home, true),
                    None => now.add(&[b"~", &user[..]].concat(), true),
                },
                Part::Values(values) => {
                    for (i, value) in values.iter().enumerate() {
                        if i > 0 {
                            done.push(std::mem::take(&mut now));
                        }
                        now.add(value, true);
                        keeps = true;
                    }
                }
                // `Shell::fill` and `Shell::prepare` have put values in their place.
                Part::Output(source, _) | Part::Script(source) => now.add(source, true),
            }
        }
        done.push(now);
        let mut out = Vec::new();
        for text in done {
            if bu_glob::is_active(text.bytes(), text.flags(), false) {
                let found = around.paths(&text);
                if !found.is_empty() {
                    out.extend(found);
                    continue;
                }
            }
            if keeps || !text.bytes().is_empty() {
                out.push(text.bytes().to_vec());
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    Read,
    Write,
    Append,
    /// The same file as another descriptor.
    Same(i32),
    /// Standard output and standard error, and whether to append.
    Both(bool),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Redirect {
    pub fd: i32,
    pub how: How,
    pub to: Word,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Command {
    pub words: Vec<Word>,
    pub redirects: Vec<Redirect>,
}
/// When a pipeline runs, by how the one before it ended.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Link {
    #[default]
    Always,
    And,
    Or,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pipeline {
    pub link: Link,
    pub commands: Vec<Command>,
    pub background: bool,
    /// Where it is in the text.
    pub place: Range<usize>,
}

/// Why a text is no command line.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    /// A quote is open, or the line ends in a backslash or a sign such as `|`.
    Unfinished,
    /// It has a sign that means something to sh, and nothing here.
    Shell(String),
    Wrong(String),
}

/// A part of a template: its own text, or a value.
pub enum Piece<'a> {
    Text(&'a [u8]),
    Values(Vec<Bytes>),
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Word(Word),
    Redirect(i32, How),
    Sign(&'static str),
}

const BLANKS: &[u8] = b" \t\n";
/// What ends a word outside quotes.
const SIGNS: &[u8] = b" \t\n;&|<>()";

/// Whether a byte can be in the name of a user, or in a place such as `~+` and `~-`.
fn is_of_user(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.-+".contains(b)
}
pub fn is_name(text: &[u8]) -> bool {
    let starts = |b: &u8| b.is_ascii_alphabetic() || *b == b'_';
    text.first().is_some_and(starts) && text.iter().all(|b| starts(b) || b.is_ascii_digit())
}
fn name_length(text: &[u8]) -> usize {
    let len = text
        .iter()
        .position(|b| !b.is_ascii_alphanumeric() && *b != b'_')
        .unwrap_or(text.len());
    if is_name(&text[..len]) {
        len
    } else {
        0
    }
}

/// The length of the expression of JavaScript that a text after `${` starts with, if it does.
pub type Expression<'a> = dyn Fn(&[u8]) -> Option<usize> + 'a;

#[derive(Default)]
struct Lexer<'a> {
    tokens: VecDeque<(Token, Range<usize>)>,
    word: Option<Word>,
    start: usize,
    quote: Option<u8>,
    /// Whether a comment has begun, which goes on to the end of its line, also over values.
    comment: bool,
    /// Whether a word can have parts that sh reads.
    outputs: bool,
    /// Whether a newline ends a command. In a template it is a blank.
    lines: bool,
    /// Finds the expressions of JavaScript in `${...}`, where a line can have them.
    script: Option<&'a Expression<'a>>,
}

/// Where a part such as `$(date)` ends that begins at a place: at the first `close` after which
/// nothing is open.
fn end_of_output(s: &[u8], start: usize, close: u8) -> Option<usize> {
    let mut ends = (start + 1..s.len()).filter(|at| s[*at] == close);
    ends.find(|at| !shape(&s[start..=*at]).open)
}

impl<'a> Lexer<'a> {
    fn new(outputs: bool, lines: bool, script: Option<&'a Expression<'a>>) -> Self {
        Self {
            outputs,
            lines,
            script,
            ..Self::default()
        }
    }
    /// Read a part for sh up to its end.
    fn output(&mut self, s: &[u8], i: usize, quoted: bool, close: u8) -> Result<usize, Stop> {
        let end = end_of_output(s, i, close).ok_or(Stop::Unfinished)?;
        let part = Part::Output(s[i..=end].to_vec(), quoted);
        self.word(i).parts.push(part);
        Ok(end + 1)
    }
    fn word(&mut self, at: usize) -> &mut Word {
        if self.word.is_none() {
            self.start = at;
        }
        self.word.get_or_insert_default()
    }
    fn end_word(&mut self, at: usize) {
        if let Some(word) = self.word.take() {
            self.tokens.push_back((Token::Word(word), self.start..at));
        }
    }
    fn sign(&mut self, sign: &'static str, at: usize) -> usize {
        self.end_word(at);
        let end = at + sign.len();
        self.tokens.push_back((Token::Sign(sign), at..end));
        end
    }
    fn text(&mut self, s: &[u8]) -> Result<(), Stop> {
        let shell = |sign: &[u8]| Stop::Shell(String::from_utf8_lossy(sign).into_owned());
        let mut i = 0;
        while let Some(&b) = s.get(i) {
            self.comment &= b != b'\n';
            if self.comment {
                i += 1;
                continue;
            }
            let next = s.get(i + 1).copied();
            match self.quote {
                Some(b'\'') => {
                    if b == b'\'' {
                        self.quote = None;
                    } else {
                        self.word(i).add(&[b], true);
                    }
                    i += 1;
                    continue;
                }
                Some(_) => {
                    match (b, next) {
                        (b'"', _) => self.quote = None,
                        (b'\\', None) => return Err(Stop::Unfinished),
                        (b'\\', Some(b'\n')) => i += 1,
                        (b'\\', Some(next)) if b"\"\\$`".contains(&next) => {
                            self.word(i).add(&[next], true);
                            i += 1;
                        }
                        (b'`', _) if self.outputs => {
                            i = self.output(s, i, true, b'`')?;
                            continue;
                        }
                        (b'`', _) => return Err(shell(b"`")),
                        (b'$', _) => {
                            i = self.dollar(s, i, true)?;
                            continue;
                        }
                        _ => self.word(i).add(&[b], true),
                    }
                    i += 1;
                    continue;
                }
                None => {}
            }
            i = match b {
                b'\n' if self.lines => self.sign("\n", i),
                // A line can end as those of other systems do.
                _ if BLANKS.contains(&b) || b == b'\r' && matches!(next, None | Some(b'\n')) => {
                    self.end_word(i);
                    i + 1
                }
                b'\'' | b'"' => {
                    self.word(i).quoted = true;
                    self.quote = Some(b);
                    i + 1
                }
                b'\\' => match next {
                    None => return Err(Stop::Unfinished),
                    Some(b'\n') => i + 2,
                    Some(next) => {
                        self.word(i).add(&[next], true);
                        self.word(i).quoted = true;
                        i + 2
                    }
                },
                b'#' if self.word.is_none() => {
                    self.comment = true;
                    i + 1
                }
                b';' if next == Some(b';') => return Err(shell(b";;")),
                b';' => self.sign(";", i),
                b'&' => match next {
                    Some(b'&') => self.sign("&&", i),
                    Some(b'>') => {
                        self.end_word(i);
                        let append = s.get(i + 2) == Some(&b'>');
                        let end = i + 2 + usize::from(append);
                        self.redirect(1, How::Both(append), i..end)
                    }
                    _ => self.sign("&", i),
                },
                b'|' => match next {
                    Some(b'|') => self.sign("||", i),
                    Some(b'&') => return Err(shell(b"|&")),
                    _ => self.sign("|", i),
                },
                b'<' if next.is_some_and(|b| b"<>&(".contains(&b)) => {
                    return Err(shell(&s[i..i + 2]));
                }
                b'<' => {
                    let fd = self.number(i).unwrap_or(0);
                    self.redirect(fd, How::Read, i..i + 1)
                }
                b'>' => {
                    let fd = self.number(i).unwrap_or(1);
                    match next {
                        Some(b'(') => return Err(shell(b">(")),
                        Some(b'>') => self.redirect(fd, How::Append, i..i + 2),
                        Some(b'|') => self.redirect(fd, How::Write, i..i + 2),
                        Some(b'&') => match s.get(i + 2) {
                            Some(d @ b'0'..=b'9') => {
                                let how = How::Same((d - b'0').into());
                                let end = self.redirect(fd, how, i..i + 3);
                                self.tokens
                                    .push_back((Token::Word(Word::default()), end..end));
                                end
                            }
                            _ => return Err(shell(b">&")),
                        },
                        _ => self.redirect(fd, How::Write, i..i + 1),
                    }
                }
                b'`' if self.outputs => self.output(s, i, false, b'`')?,
                b'(' | b')' | b'`' => return Err(shell(&[b])),
                b'$' => self.dollar(s, i, false)?,
                b'~' if self.word.is_none() => {
                    let rest = &s[i + 1..];
                    let ends = |b: &u8| *b == b'/' || SIGNS.contains(b);
                    let len = rest.iter().position(ends).unwrap_or(rest.len());
                    if rest[..len].iter().all(is_of_user) {
                        let user = rest[..len].to_vec();
                        self.word(i).parts.push(Part::Home(user));
                        i + 1 + len
                    } else {
                        self.word(i).add(b"~", false);
                        i + 1
                    }
                }
                _ => {
                    self.word(i).add(&[b], false);
                    i + 1
                }
            };
        }
        Ok(())
    }
    /// The number before a redirection, which is a descriptor and no word.
    fn number(&mut self, at: usize) -> Option<i32> {
        let digits = self.word.as_ref().and_then(Word::plain);
        let digit = digits.filter(|text| text.len() == 1 && text[0].is_ascii_digit());
        let number = digit.map(|text| i32::from(text[0] - b'0'));
        match number {
            Some(_) => self.word = None,
            None => self.end_word(at),
        }
        number
    }
    fn redirect(&mut self, fd: i32, how: How, place: Range<usize>) -> usize {
        let end = place.end;
        self.tokens.push_back((Token::Redirect(fd, how), place));
        end
    }
    /// Read what a `$` starts.
    fn dollar(&mut self, s: &[u8], i: usize, quoted: bool) -> Result<usize, Stop> {
        let rest = &s[i + 1..];
        let (name, end) = match rest.first() {
            Some(b'{') => {
                if let Some(len) = self.script.and_then(|own| own(&rest[1..])) {
                    let part = Part::Script(rest[1..=len].to_vec());
                    self.word(i).parts.push(part);
                    return Ok(i + len + 3);
                }
                let len = name_length(&rest[1..]);
                if len == 0 || rest.get(len + 1) != Some(&b'}') {
                    if self.outputs {
                        return self.output(s, i, quoted, b'}');
                    }
                    return Err(Stop::Shell("${".into()));
                }
                (&rest[1..=len], i + len + 3)
            }
            Some(b'?' | b'$') => (&rest[..1], i + 2),
            Some(b'(') if self.outputs => return self.output(s, i, quoted, b')'),
            Some(b'(') => return Err(Stop::Shell("$(".into())),
            Some(b) if b"!#*@-0123456789".contains(b) || !quoted && b"'\"".contains(b) => {
                return Err(Stop::Shell(format!("${}", char::from(*b))));
            }
            _ => match name_length(rest) {
                0 => {
                    self.word(i).add(b"$", quoted);
                    return Ok(i + 1);
                }
                len => (&rest[..len], i + len + 1),
            },
        };
        let part = Part::Variable(name.to_vec());
        self.word(i).parts.push(part);
        Ok(end)
    }
    fn finish(mut self, at: usize) -> Result<VecDeque<(Token, Range<usize>)>, Stop> {
        if self.quote.is_some() {
            return Err(Stop::Unfinished);
        }
        self.end_word(at);
        Ok(self.tokens)
    }
}

/// Words of sh that begin what this shell writes in JavaScript.
const RESERVED: [&[u8]; 17] = [
    b"!",
    b"{",
    b"}",
    b"[[",
    b"if",
    b"then",
    b"else",
    b"elif",
    b"fi",
    b"for",
    b"while",
    b"until",
    b"do",
    b"done",
    b"case",
    b"esac",
    b"function",
];

/// Whether a word begins or joins a command of sh, such as `then`.
pub fn is_reserved(word: &[u8]) -> bool {
    RESERVED.contains(&word)
}

/// Read a command line in pieces, where a newline is a blank. `alias` gives the text that stands for
/// the first word of a command.
pub fn parse(
    pieces: Vec<Piece>,
    alias: &dyn Fn(&[u8]) -> Option<Bytes>,
) -> Result<Vec<Pipeline>, Stop> {
    parse_all(pieces, alias, Lexer::new(false, false, None))
}
/// The same for a text whose lines are commands of their own.
pub fn parse_lines(
    text: &[u8],
    alias: &dyn Fn(&[u8]) -> Option<Bytes>,
    script: &Expression,
) -> Result<Vec<Pipeline>, Stop> {
    let lexer = Lexer::new(false, true, Some(script));
    parse_all(vec![Piece::Text(text)], alias, lexer)
}
/// The same for a text whose words can have parts that sh reads, such as `$(date)`. It is one for
/// this shell if `changes` says so of the first word of some pipeline.
pub fn parse_own(
    line: &[u8],
    alias: &dyn Fn(&[u8]) -> Option<Bytes>,
    changes: &dyn Fn(&[u8]) -> bool,
    script: &Expression,
) -> Option<Vec<Pipeline>> {
    let lexer = Lexer::new(true, true, Some(script));
    let list = parse_all(vec![Piece::Text(line)], alias, lexer).ok()?;
    let own = |pipeline: &Pipeline| {
        let first = pipeline.commands.first();
        let first = first.and_then(|command| command.words.first());
        first.and_then(Word::plain).is_some_and(changes)
    };
    list.iter().any(own).then_some(list)
}
fn parse_all(
    pieces: Vec<Piece>,
    alias: &dyn Fn(&[u8]) -> Option<Bytes>,
    mut lexer: Lexer,
) -> Result<Vec<Pipeline>, Stop> {
    let (outputs, lines, script) = (lexer.outputs, lexer.lines, lexer.script);
    let mut end = 0;
    for piece in pieces {
        match piece {
            Piece::Text(text) => {
                lexer.text(text)?;
                end = text.len();
            }
            Piece::Values(_) if lexer.comment => {}
            Piece::Values(values) => lexer.word(0).parts.push(Part::Values(values)),
        }
    }
    // Each token has the names of the aliases that it came from.
    let tokens = lexer.finish(end)?.into_iter();
    let mut tokens: VecDeque<_> = tokens.map(|(token, at)| (token, at, Vec::new())).collect();
    let mut out: Vec<Pipeline> = Vec::new();
    let mut now = Pipeline::default();
    let mut command = Command::default();
    // What the last sign asks for: another command, or nothing.
    let mut open = false;
    while let Some((token, place, used)) = tokens.pop_front() {
        match token {
            Token::Word(word) => {
                if command.words.is_empty() {
                    let plain = word.plain().unwrap_or_default();
                    let known = plain.is_empty() || used.iter().any(|name: &Bytes| name == plain);
                    if let Some(text) = alias(plain).filter(|_| !known) {
                        let used = [&used[..], &[plain.to_vec()]].concat();
                        let mut lexer = Lexer::new(outputs, lines, script);
                        lexer.text(&text)?;
                        for (token, _) in lexer.finish(text.len())?.into_iter().rev() {
                            tokens.push_front((token, place.clone(), used.clone()));
                        }
                        continue;
                    }
                    if RESERVED.contains(&plain) {
                        return Err(Stop::Shell(String::from_utf8_lossy(plain).into_owned()));
                    }
                    if let Some(Part::Text(text, false)) = word.parts.first() {
                        let len = name_length(text);
                        if len > 0 && text.get(len) == Some(&b'=') {
                            return Err(Stop::Shell("=".into()));
                        }
                    }
                }
                if now.commands.is_empty() && command == Command::default() {
                    now.place.start = place.start;
                }
                now.place.end = place.end;
                command.words.push(word);
                open = false;
            }
            Token::Redirect(fd, how) => {
                let Some((Token::Word(to), end, _)) = tokens.pop_front() else {
                    return Err(Stop::Wrong("a redirection names no file".into()));
                };
                if now.commands.is_empty() && command == Command::default() {
                    now.place.start = place.start;
                }
                now.place.end = end.end;
                command.redirects.push(Redirect { fd, how, to });
                open = false;
            }
            // An empty line, or the end of one after a sign such as `|`.
            Token::Sign("\n") if command == Command::default() => {}
            Token::Sign(sign) => {
                if command.words.is_empty() {
                    if command.redirects.is_empty() {
                        return Err(Stop::Wrong(format!("there is no command before '{sign}'")));
                    }
                    return Err(Stop::Shell("<".into()));
                }
                now.commands.push(std::mem::take(&mut command));
                open = !matches!(sign, ";" | "&" | "\n");
                if sign == "|" {
                    continue;
                }
                now.background = sign == "&";
                if now.background && now.link != Link::Always {
                    // Only a second shell can wait for the first of them in the background.
                    return Err(Stop::Shell("&".into()));
                }
                out.push(std::mem::take(&mut now));
                now.link = match sign {
                    "&&" => Link::And,
                    "||" => Link::Or,
                    _ => Link::Always,
                };
            }
        }
    }
    if open {
        return Err(Stop::Unfinished);
    }
    if command != Command::default() {
        if command.words.is_empty() {
            return Err(Stop::Shell("<".into()));
        }
        now.commands.push(command);
        out.push(now);
    }
    Ok(out)
}

/// Whether a line has a sign that means something to sh and nothing to a line of `bsh -c`.
pub fn needs_shell(line: &[u8]) -> bool {
    let start = line.iter().position(|b| !b" \t".contains(b));
    let line = &line[start.unwrap_or(line.len())..];
    let assigns = name_length(line);
    if line.starts_with(b"#")
        || line.starts_with(b"~")
        || assigns > 0 && line.get(assigns) == Some(&b'=')
    {
        return true;
    }
    has_signs(line, b";&|<>()$`*?[\n", b"$`")
}

/// A line for sh that is one list and stays in the background as a whole, without its last sign.
pub fn stays_behind(line: &[u8]) -> Option<&[u8]> {
    let own = line.trim_ascii_end().strip_suffix(b"&")?;
    if own.ends_with(b"&") || own.ends_with(b"\\") || own.ends_with(b">") {
        return None;
    }
    // One block is one list, whatever is in it.
    let block = own.trim_ascii();
    let close = match block.first() {
        Some(b'(') => b')',
        Some(b'{') => b'}',
        _ => 0,
    };
    let mut ends = (1..block.len()).filter(|at| block[*at] == close);
    let end = ends.find(|at| !shape(&block[..=*at]).open);
    if end.is_some_and(|at| at + 1 == block.len()) {
        return Some(own);
    }
    // More lists than one, or a quote or a comment that has the sign.
    let mut rest = own.to_vec();
    while let Some(at) = rest.windows(2).position(|two| two == b"&&") {
        rest.drain(at..at + 2);
    }
    let marked = [&rest[..], b"\n"].concat();
    let ends = has_signs(&marked, b"\n", b"");
    (ends && !has_signs(&rest, b";&#\n", b"")).then_some(own)
}

/// Whether a line of `bsh -c` calls a function of JavaScript, as `print(1)` does. For sh that is
/// never right: there only `)` can follow, and then the body of a function that this defines.
pub fn is_call(line: &[u8]) -> bool {
    let line = line.trim_ascii();
    let known = |b: &u8| b.is_ascii_alphanumeric() || b"_.".contains(b);
    let len = line.iter().position(|b| !known(b)).unwrap_or(line.len());
    let Some(args) = line[len..].strip_prefix(b"(").map(<[u8]>::trim_ascii) else {
        return false;
    };
    let calls = match args.strip_prefix(b")").map(<[u8]>::trim_ascii_start) {
        None => !args.is_empty(),
        // A body is a compound command, which begins with a word, a brace, or a parenthesis.
        Some(after) => match after.first() {
            None => true,
            Some(b'[') => !after.starts_with(b"[["),
            Some(b) => !b.is_ascii_alphabetic() && !b"{(#".contains(b),
        },
    };
    calls && name_length(line) > 0
}

/// The utilities that a shell has itself (POSIX.1-2024 XCU 2.15 and 1.7), with some that others
/// than POSIX name. No program could do the same, and often there is none.
const OF_SH: [&[u8]; 34] = [
    b":",
    b".",
    b"alias",
    b"bg",
    b"break",
    b"cd",
    b"command",
    b"continue",
    b"eval",
    b"exec",
    b"export",
    b"fc",
    b"fg",
    b"getopts",
    b"hash",
    b"jobs",
    b"kill",
    b"local",
    b"read",
    b"readonly",
    b"return",
    b"set",
    b"shift",
    b"times",
    b"trap",
    b"type",
    b"ulimit",
    b"umask",
    b"unalias",
    b"unset",
    b"wait",
    b"declare",
    b"typeset",
    b"let",
];
/// Whether a line of `bsh -c` with this first word is one for sh.
pub fn is_of_shell(name: &[u8]) -> bool {
    OF_SH.contains(&name)
}

/// What an open part of a text of sh waits for.
#[derive(Clone, Copy, PartialEq)]
enum Open {
    /// `)`, and whether the parenthesis is one of `$(`.
    Paren(bool),
    /// So many `)` of an arithmetic expression.
    Sum(u32),
    Brace,
    Quote,
    Back,
    Fi,
    Done,
    Esac,
    /// `}` of a list of commands.
    Group,
}

/// The line that ends a here-document.
#[derive(Default)]
struct Mark {
    text: Bytes,
    /// Whether tabs before it do not count.
    tabs: bool,
    /// With a quote in it, a backslash in the here-document is one like any other byte.
    quoted: bool,
}

/// What a text of sh looks like from outside.
#[derive(Debug, Default, PartialEq)]
pub struct Shape {
    /// More has to come: the end of a quote, of a here-document, or of a command such as `for`.
    pub open: bool,
    /// It has a here-document, whose delimiter starts like a name or with a quote.
    pub document: bool,
}

/// What a text of sh names that JavaScript can have.
#[derive(Clone, Debug, PartialEq)]
pub enum Seen {
    /// `$name` or `${name}`.
    Name(Bytes),
    /// `${...}` with an expression of JavaScript.
    Script(Bytes),
    /// The name in something that only sh can compute, such as `${name%.c}` and `$((name + 1))`.
    Operand(Bytes),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub seen: Seen,
    /// Where the text is that a value can stand for.
    pub at: usize,
    pub end: usize,
    /// Whether sh takes a value there as one text without more quotes.
    pub quoted: bool,
    /// Whether sh computes what is there, and would run a command in it.
    pub computes: bool,
}

/// See whether a text of sh is whole. Whoever gives sh only its first line must not take the
/// lines after it, such as those of a here-document, for commands.
pub fn shape(s: &[u8]) -> Shape {
    look(s, &mut |_| None, &mut Vec::new())
}
/// What a `$` at this place names.
fn seen(s: &[u8], at: usize, script: &mut dyn FnMut(&[u8]) -> Option<usize>) -> Option<Place> {
    let place = |seen, len| Place {
        seen,
        at,
        end: at + len,
        quoted: false,
        computes: false,
    };
    let rest = &s[at + 1..];
    let Some(own) = rest.strip_prefix(b"{") else {
        let len = name_length(rest);
        return (len > 0).then(|| place(Seen::Name(rest[..len].to_vec()), len + 1));
    };
    if let Some(len) = script(own) {
        return Some(place(Seen::Script(own[..len].to_vec()), len + 3));
    }
    let start = usize::from(matches!(own.first(), Some(b'#' | b'!')));
    let len = name_length(&own[start..]);
    let name = own[start..start + len].to_vec();
    match own.get(len) {
        _ if len == 0 => None,
        Some(b'}') if start == 0 => Some(place(Seen::Name(name), len + 3)),
        // sh reads on in what follows.
        _ => Some(place(Seen::Operand(name), 2)),
    }
}
/// The places of a here-document in which sh puts values.
fn look_in_document(
    s: &[u8],
    range: Range<usize>,
    script: &mut dyn FnMut(&[u8]) -> Option<usize>,
    places: &mut Vec<Place>,
) {
    let mut i = range.start;
    while i < range.end {
        let close = match s[i..range.end] {
            [b'\\', ..] => {
                i += 2;
                continue;
            }
            [b'$', b'(', ..] => b')',
            [b'`', ..] => b'`',
            [b'$', ..] => {
                let own = seen(&s[..range.end], i, script);
                i = own.as_ref().map_or(i + 1, |own| own.end);
                places.extend(own.map(|own| Place {
                    quoted: true,
                    ..own
                }));
                continue;
            }
            _ => {
                i += 1;
                continue;
            }
        };
        let Some(end) = end_of_output(&s[..range.end], i, close) else {
            return;
        };
        let mut inner = Vec::new();
        look(&s[i..=end], script, &mut inner);
        places.extend(inner.into_iter().map(|own| Place {
            at: own.at + i,
            end: own.end + i,
            ..own
        }));
        i = end + 1;
    }
}

/// The same as `shape`, with the places that name something. `script` finds an expression of
/// JavaScript after `${`.
pub fn look(
    s: &[u8],
    script: &mut dyn FnMut(&[u8]) -> Option<usize>,
    places: &mut Vec<Place>,
) -> Shape {
    let mut document = false;
    let mut open: Vec<Open> = Vec::new();
    let mut awaited: Vec<Mark> = Vec::new();
    // Whether a word such as `do` means something here, and whether a word begins here.
    let (mut starts, mut fresh) = (true, true);
    // Whether a sign such as `|` asks for a command.
    let mut asks = false;
    let mut i = 0;
    while let Some(&b) = s.get(i) {
        let rest = &s[i..];
        let last = open.last().copied();
        // These mean the same in all places.
        match b {
            b'\\' => {
                match s.get(i + 1) {
                    None => {
                        return Shape {
                            open: true,
                            document,
                        }
                    }
                    Some(b'\n') => {}
                    Some(_) => (starts, fresh, asks) = (false, false, false),
                }
                i += 2;
                continue;
            }
            b'`' => {
                let ends = last == Some(Open::Back);
                if ends {
                    open.pop();
                } else {
                    open.push(Open::Back);
                }
                (starts, fresh, asks) = (!ends, !ends, false);
                i += 1;
                continue;
            }
            b'$' => {
                let own = seen(s, i, script);
                let around = open.iter().rev();
                let around =
                    around.take_while(|own| !matches!(own, Open::Paren(true) | Open::Back));
                let within = |kind: fn(&Open) -> bool| around.clone().any(kind);
                let sum = within(|own| matches!(own, Open::Sum(_)));
                let index = s[..i].iter().rposition(|b| b"[] \t\n;".contains(b));
                let index = index.is_some_and(|at| {
                    s[at] == b'['
                        && at > 0
                        && (s[at - 1].is_ascii_alphanumeric() || s[at - 1] == b'_')
                });
                let cut = last == Some(Open::Brace) && i > 0 && s[i - 1] == b':';
                let own = own.map(|own| Place {
                    quoted: sum || within(|own| *own == Open::Quote),
                    computes: sum || index || cut,
                    ..own
                });
                let known = own
                    .as_ref()
                    .filter(|own| matches!(own.seen, Seen::Script(_)));
                let end = known.map(|own| own.end);
                places.extend(own);
                if let Some(end) = end {
                    (starts, fresh, asks) = (false, false, false);
                    i = end;
                    continue;
                }
                let (kind, len) = if rest.starts_with(b"$((") {
                    (Some(Open::Sum(2)), 3)
                } else if rest.starts_with(b"$(") {
                    (Some(Open::Paren(true)), 2)
                } else if rest.starts_with(b"${") {
                    (Some(Open::Brace), 2)
                } else {
                    (None, 1)
                };
                let begins = kind == Some(Open::Paren(true));
                (starts, fresh, asks) = (begins, begins, false);
                open.extend(kind);
                i += len;
                continue;
            }
            b'"' => {
                if last == Some(Open::Quote) {
                    open.pop();
                } else {
                    open.push(Open::Quote);
                }
                (starts, fresh, asks) = (false, false, false);
                i += 1;
                continue;
            }
            _ if last == Some(Open::Quote) => {
                i += 1;
                continue;
            }
            b'\'' => {
                let Some(len) = rest[1..].iter().position(|b| *b == b'\'') else {
                    return Shape {
                        open: true,
                        document,
                    };
                };
                (starts, fresh, asks) = (false, false, false);
                i += len + 2;
                continue;
            }
            _ => {}
        }
        match last {
            Some(Open::Brace) => {
                if b == b'}' {
                    open.pop();
                }
                i += 1;
                continue;
            }
            Some(Open::Sum(depth)) => {
                let len = name_length(rest);
                let before = i.checked_sub(1).map_or(0, |at| s[at]);
                if len > 0 && !before.is_ascii_alphanumeric() && !b"_$".contains(&before) {
                    places.push(Place {
                        seen: Seen::Operand(rest[..len].to_vec()),
                        at: i,
                        end: i + len,
                        quoted: true,
                        computes: true,
                    });
                    i += len;
                    continue;
                }
                let depth = match b {
                    b'(' => depth + 1,
                    b')' => depth - 1,
                    _ => depth,
                };
                open.pop();
                if depth > 0 {
                    open.push(Open::Sum(depth));
                }
                i += 1;
                continue;
            }
            _ => {}
        }
        match b {
            b' ' | b'\t' => {
                fresh = true;
                i += 1;
            }
            b'\n' => {
                i += 1;
                for mark in awaited.drain(..) {
                    // Whether the line before ends in a backslash, and this one belongs to it.
                    let mut joined = false;
                    let begin = i;
                    loop {
                        if i > s.len() {
                            return Shape {
                                open: true,
                                document,
                            };
                        }
                        let len = s[i..].iter().position(|b| *b == b'\n');
                        let mut line = &s[i..len.map_or(s.len(), |len| i + len)];
                        i += line.len() + 1;
                        while let (true, Some(own)) = (mark.tabs, line.strip_prefix(b"\t")) {
                            line = own;
                        }
                        if line == mark.text && !joined {
                            if !mark.quoted {
                                look_in_document(s, begin..i.min(s.len()), script, places);
                            }
                            break;
                        }
                        let signs = line.iter().rev().take_while(|b| **b == b'\\').count();
                        joined = !mark.quoted && signs % 2 == 1;
                    }
                }
                (starts, fresh) = (true, true);
            }
            b'#' if fresh => {
                i += rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
            }
            b'&' if rest.starts_with(b"&>") => {
                (starts, fresh) = (false, true);
                i += 2;
            }
            b';' | b'&' | b'|' => {
                let twice = rest.get(1) == Some(&b);
                asks = b == b'|' || b == b'&' && twice;
                (starts, fresh) = (true, true);
                i += 1 + usize::from(twice || rest.starts_with(b"|&"));
            }
            b'(' if rest.starts_with(b"((") => {
                open.push(Open::Sum(2));
                asks = false;
                i += 2;
            }
            b'(' => {
                open.push(Open::Paren(false));
                (starts, fresh, asks) = (true, true, false);
                i += 1;
            }
            b')' => {
                starts = match last {
                    Some(Open::Paren(value)) => {
                        open.pop();
                        !value
                    }
                    // The end of a pattern.
                    Some(Open::Esac) => true,
                    // It is wrong, and sh says so.
                    _ => {
                        return Shape {
                            open: false,
                            document,
                        }
                    }
                };
                (fresh, asks) = (starts, false);
                i += 1;
            }
            b'<' if rest.starts_with(b"<<") && !rest.starts_with(b"<<<") => {
                let tabs = rest.get(2) == Some(&b'-');
                i += 2 + usize::from(tabs);
                while s.get(i).is_some_and(|b| b" \t".contains(b)) {
                    i += 1;
                }
                let from = i;
                let mut mark = Mark {
                    tabs,
                    ..Mark::default()
                };
                let mut quote = None;
                while let Some(&b) = s.get(i) {
                    let next = s.get(i + 1).copied();
                    let escapes = |b: u8| quote.is_none() || b"\"\\$`".contains(&b);
                    match b {
                        _ if quote == Some(b) => quote = None,
                        _ if quote == Some(b'\'') => mark.text.push(b),
                        b'\\' if next == Some(b'\n') => i += 1,
                        b'\\' if next.is_none_or(escapes) => {
                            mark.quoted = true;
                            mark.text.extend(next);
                            i += 1;
                        }
                        b'\'' | b'"' if quote.is_none() => {
                            mark.quoted = true;
                            quote = Some(b);
                        }
                        _ if quote.is_none() && SIGNS.contains(&b) => break,
                        _ => mark.text.push(b),
                    }
                    i += 1;
                }
                let begin = s.get(from).filter(|_| i > from);
                let named = |b: &u8| b.is_ascii_alphabetic() || b"_'\"\\".contains(b);
                document |= begin.is_some_and(named);
                if begin.is_some() {
                    awaited.push(mark);
                }
                (starts, fresh) = (false, true);
            }
            b'<' | b'>' => {
                let more = |b: &&u8| b"<>&|".contains(b);
                i += rest.iter().take_while(more).count();
                (starts, fresh) = (false, true);
            }
            _ => {
                let ends = |b: &u8| SIGNS.contains(b) || b"'\"`$\\".contains(b);
                let len = rest.iter().position(ends).unwrap_or(rest.len());
                let whole = rest.get(len).is_none_or(|b| SIGNS.contains(b));
                let word = &rest[..len];
                i += len;
                asks = false;
                if !(starts && fresh && whole) {
                    (starts, fresh) = (false, false);
                    continue;
                }
                fresh = false;
                let closes = match word {
                    b"if" => {
                        open.push(Open::Fi);
                        None
                    }
                    b"while" | b"until" => {
                        open.push(Open::Done);
                        None
                    }
                    b"{" => {
                        open.push(Open::Group);
                        None
                    }
                    b"!" | b"then" | b"elif" | b"else" | b"do" => None,
                    b"fi" => Some(Open::Fi),
                    b"done" => Some(Open::Done),
                    b"esac" => Some(Open::Esac),
                    b"}" => Some(Open::Group),
                    b"for" | b"select" | b"case" => {
                        open.push(match word {
                            b"case" => Open::Esac,
                            _ => Open::Done,
                        });
                        starts = false;
                        None
                    }
                    b"function" => {
                        // The name is none of these words, and the body follows it.
                        i += s[i..].iter().take_while(|b| b" \t".contains(b)).count();
                        i += s[i..].iter().take_while(|b| !SIGNS.contains(b)).count();
                        None
                    }
                    _ => {
                        starts = false;
                        None
                    }
                };
                if closes.is_some() && open.pop() != closes {
                    return Shape {
                        open: false,
                        document,
                    };
                }
            }
        }
    }
    Shape {
        open: asks || !open.is_empty() || !awaited.is_empty(),
        document,
    }
}

/// Whether a text of sh gives a variable a value, as `name=`, `for name in`, and `read name` do. Then
/// the name is one of that shell in all of the text.
pub fn sets(text: &[u8], name: &[u8]) -> bool {
    let of_name = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    let verbs = [
        &b"for"[..],
        b"select",
        b"read",
        b"mapfile",
        b"readarray",
        b"local",
        b"declare",
        b"typeset",
        b"export",
        b"readonly",
        b"getopts",
        b"unset",
        b"let",
    ];
    if name.is_empty() {
        return false;
    }
    let mut places = (0..text.len()).filter(|at| text[*at..].starts_with(name));
    places.any(|at| {
        let (before, after) = (&text[..at], &text[at + name.len()..]);
        let begins = before.last().is_none_or(|b| b" \t\n;&|(){,".contains(b));
        if !begins || before.ends_with(b"${") || after.first().is_some_and(of_name) {
            return false;
        }
        let given = [
            &b"="[..],
            b"+=",
            b"-=",
            b"*=",
            b"/=",
            b"%=",
            b"[",
            b"++",
            b"--",
        ];
        if !after.starts_with(b"==") && given.iter().any(|own| after.starts_with(own)) {
            return true;
        }
        let start = before.iter().rposition(|b| b";&|(\n".contains(b));
        let mut words = before[start.map_or(0, |at| at + 1)..].split(u8::is_ascii_whitespace);
        before.last().is_some_and(u8::is_ascii_whitespace)
            && (words.any(|word| verbs.contains(&word))
                || before.trim_ascii_end().ends_with(b"printf -v"))
    })
}

/// Whether a line that JavaScript cannot read begins a command of sh that has more lines, such as
/// `for f in *; do` or `f() {`.
pub fn begins_sh(line: &[u8]) -> bool {
    let line = line.trim_ascii();
    let len = name_length(line);
    let rest = line[len..].trim_ascii_start();
    match &line[..len] {
        b"if" | b"while" | b"until" | b"for" | b"select" | b"case" => {
            let first = line.split(|b| *b == b'\n').next().unwrap_or(line);
            let mut words = first.rsplit(|b| b.is_ascii_whitespace() || b";)".contains(b));
            let last = words.find(|word| !word.is_empty());
            // The three parts of `for ((i = 0; i < 3; i++))`.
            let sums = rest.strip_prefix(b"((").and_then(|own| {
                let end = own.windows(2).position(|two| two == b"))")?;
                own.get(..end)
            });
            !rest.starts_with(b"(")
                || matches!(last, Some(b"do" | b"then"))
                || line.starts_with(b"for") && sums.is_some_and(|own| own.contains(&b';'))
        }
        b"function" => true,
        _ => len > 0 && rest.starts_with(b"()"),
    }
}

/// Whether a line that JavaScript cannot read is one of sh by its first signs: `$(...)`, the command
/// `.`, or an array.
pub fn is_of_sh(line: &[u8]) -> bool {
    let after = &line[name_length(line)..];
    let after = after.strip_prefix(b"+").unwrap_or(after);
    line.starts_with(b"$(")
        || line.starts_with(b". ")
        || line.starts_with(b".\t")
        || name_length(line) > 0 && after.starts_with(b"=(")
}

/// Whether a bracket that JavaScript or sh opened has no end yet. This is for a text that neither
/// may be able to read, so an end that does not fit counts for nothing.
pub fn is_in_brackets(text: &[u8]) -> bool {
    let mut open = Vec::new();
    let mut quote = None;
    let mut fresh = true;
    let mut i = 0;
    while let Some(&b) = text.get(i) {
        let before = std::mem::replace(&mut fresh, b.is_ascii_whitespace() || b == b';');
        match quote {
            Some(own) if own == b => quote = None,
            Some(b'\'') => {}
            _ if b == b'\\' => i += 1,
            Some(_) => {}
            None => match b {
                b'\'' | b'"' | b'`' => quote = Some(b),
                b'(' | b'{' => open.push(b),
                b')' if open.last() == Some(&b'(') => drop(open.pop()),
                b'}' if open.last() == Some(&b'{') => drop(open.pop()),
                b'#' | b'/' if before && (b == b'#' || text.get(i + 1) == Some(&b'/')) => {
                    let rest = &text[i..];
                    i += rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
                    fresh = true;
                }
                _ => {}
            },
        }
        i += 1;
    }
    quote.is_some() || !open.is_empty()
}

/// Whether a bracket of JavaScript has no end yet. The text can have errors, so only brackets,
/// texts, comments, and regular expressions count, and an end that does not fit counts for nothing.
pub fn is_open_script(text: &[u8]) -> bool {
    /// The text of a template, and a value in it.
    const TEMPLATE: u8 = b'`';
    const VALUE: u8 = b'$';
    let mut open: Vec<u8> = Vec::new();
    // Where the last thing ended that is no blank and no comment.
    let mut last = 0;
    let mut i = 0;
    while let Some(&b) = text.get(i) {
        let next = text.get(i + 1).copied();
        let top = open.last().copied();
        if top == Some(TEMPLATE) {
            match b {
                b'\\' => i += 1,
                b'`' => drop(open.pop()),
                b'$' if next == Some(b'{') => {
                    open.push(VALUE);
                    i += 1;
                }
                _ => {}
            }
            i += 1;
            last = i;
            continue;
        }
        match b {
            // Each of these ends with its line at the latest.
            b'\'' | b'"' => i = end_on_line(text, i, b),
            b'/' if next == Some(b'/') => {
                let rest = &text[i..];
                i += rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
                continue;
            }
            b'/' if next == Some(b'*') => {
                match text[i + 2..].windows(2).position(|two| two == b"*/") {
                    Some(len) => i += len + 4,
                    None => return true,
                }
                continue;
            }
            b'/' if expects_value(&text[..last]) => i = end_on_line(text, i, b),
            b'(' | b'[' | b'{' | TEMPLATE => open.push(b),
            b')' if top == Some(b'(') => drop(open.pop()),
            b']' if top == Some(b'[') => drop(open.pop()),
            b'}' if matches!(top, Some(b'{' | VALUE)) => drop(open.pop()),
            _ => {}
        }
        i += 1;
        if !b.is_ascii_whitespace() {
            last = i;
        }
    }
    !open.is_empty()
}
/// Where a text in quotes, or a regular expression, ends that begins at a place.
fn end_on_line(text: &[u8], start: usize, sign: u8) -> usize {
    let mut set = false;
    let mut i = start + 1;
    while let Some(&b) = text.get(i) {
        match b {
            b'\\' => i += 1,
            b'[' => set = sign == b'/',
            b']' => set = false,
            _ if b == b'\n' || b == sign && !set => break,
            _ => {}
        }
        i += 1;
    }
    i
}
/// Whether a value follows this text of JavaScript, and `/` would begin a regular expression.
fn expects_value(before: &[u8]) -> bool {
    let words = [
        &b"return"[..],
        b"typeof",
        b"case",
        b"in",
        b"of",
        b"await",
        b"yield",
    ];
    match before.last() {
        None => true,
        Some(b) if b.is_ascii_alphanumeric() || *b == b'_' => {
            let start = before
                .iter()
                .rposition(|b| !b.is_ascii_alphanumeric() && *b != b'_');
            words.contains(&&before[start.map_or(0, |at| at + 1)..])
        }
        Some(b) => !b")]}'\"`$.".contains(b) && *b < 0x80,
    }
}

/// Whether a text begins with `function`. POSIX has no such word, so an sh can take the first line
/// for a command, and then run the body at once.
pub fn defines(line: &[u8]) -> bool {
    let line = line.trim_ascii();
    line[..name_length(line)] == *b"function"
}

/// The same as `needs_shell` for a line that starts with `exit`, whose argument is JavaScript.
pub fn exit_needs_shell(line: &[u8]) -> bool {
    let mut depth = 0;
    let mut quote = None;
    let mut bytes = line.iter().copied().enumerate().peekable();
    while let Some((i, b)) = bytes.next() {
        let next = line.get(i + 1);
        match quote {
            Some(_) if b == b'\\' => {
                bytes.next();
            }
            Some(own) if own == b => quote = None,
            Some(_) => {}
            None => match b {
                b'\'' | b'"' | b'`' => quote = Some(b),
                b'(' => depth += 1,
                b')' => depth -= 1,
                b'$' if next == Some(&b'(') => return true,
                b';' | b'&' | b'|' | b'\n' | b'#' if depth <= 0 => return true,
                _ => {}
            },
        }
    }
    false
}

fn has_signs(line: &[u8], signs: &[u8], quoted: &[u8]) -> bool {
    let mut quote = None;
    let mut bytes = line.iter().copied();
    while let Some(b) = bytes.next() {
        match quote {
            Some(own) if own == b => quote = None,
            Some(b'"') if b == b'\\' => {
                bytes.next();
            }
            Some(b'"') if quoted.contains(&b) => return true,
            Some(_) => {}
            None if b == b'\\' => {
                bytes.next();
            }
            None if b == b'\'' || b == b'"' => quote = Some(b),
            None if signs.contains(&b) => return true,
            None => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Around for Fixed {
        fn variable(&self, name: &[u8]) -> Option<Bytes> {
            (name == b"V").then(|| b"a * b".to_vec())
        }
        fn home(&self, user: &[u8]) -> Option<Bytes> {
            (user != b"nobody")
                .then(|| [&b"/home/"[..], if user.is_empty() { b"me" } else { user }].concat())
        }
        fn paths(&self, pattern: &Text) -> Vec<Bytes> {
            match pattern.bytes() {
                b"*.c" => vec![b"a.c".to_vec(), b"b c.c".to_vec()],
                _ => Vec::new(),
            }
        }
    }
    fn none(_: &[u8]) -> Option<Bytes> {
        None
    }
    fn words(line: &str) -> Vec<String> {
        let found = parse(vec![Piece::Text(line.as_bytes())], &none).unwrap();
        let mut out = Vec::new();
        for pipeline in found {
            for command in pipeline.commands {
                let words = command.words.iter().flat_map(|word| word.expand(&Fixed));
                out.extend(words.map(|word| String::from_utf8(word).unwrap()));
                out.extend(command.redirects.iter().map(|r| {
                    let to = r.to.expand(&Fixed).concat();
                    format!("{}{:?}{}", r.fd, r.how, String::from_utf8(to).unwrap())
                }));
                out.push("|".into());
            }
        }
        out.pop();
        out
    }

    #[test]
    fn quotes_keep_words_together() {
        assert_eq!(
            words(r#"a 'b  c' "d \" $V" e\ f """#),
            ["a", "b  c", "d \" a * b", "e f", ""]
        );
        assert_eq!(
            words("ls $V $NONE x$NONE ~/d ~root ~nobody a~"),
            [
                "ls",
                "a * b",
                "x",
                "/home/me/d",
                "/home/root",
                "~nobody",
                "a~"
            ]
        );
        assert_eq!(
            words("cc *.c '*.c' no*"),
            ["cc", "a.c", "b c.c", "*.c", "no*"]
        );
        assert_eq!(words("a # b"), ["a"]);
        assert_eq!(
            words("a#b $ $1x".split(" $1").next().unwrap()),
            ["a#b", "$"]
        );
    }
    #[test]
    fn braces_make_words() {
        for (line, expected) in [
            ("a{1,2}b {x,y{1..3}}", "a1b a2b x y1 y2 y3"),
            (
                "{08..11} {3..-1..2} {a..e..2} {c..a}",
                "08 09 10 11 3 1 -1 a c e c b a",
            ),
            ("f{,.bak} {,x}", "f f.bak x"),
            ("{a,b}{1,2} {{a,b},c}", "a1 a2 b1 b2 a b c"),
            // These are not what it takes.
            (
                "{} {a} {a,b '{a,b}' {a\\,b} \"{1..2}\"",
                "{} {a} {a,b {a,b} {a,b} {1..2}",
            ),
            (
                "{1..} {a..3} {1..2..x} {a{1,2}}",
                "{1..} {a..3} {1..2..x} {a1} {a2}",
            ),
            ("{1..99999999999}", "{1..99999999999}"),
            (
                "{$V,\"b c\"}/x {~,~root/y}",
                "a * b/x|b c/x|/home/me|/home/root/y",
            ),
            ("{*,q*}.c", "a.c|b c.c|q*.c"),
        ] {
            let sign = if expected.contains('|') { '|' } else { ' ' };
            let expected: Vec<_> = expected.split(sign).collect();
            assert_eq!(words(line), expected, "{line}");
        }
        // As many as that would not fit into any memory.
        let far = "{1,2}".repeat(100);
        assert_eq!(words(&far), [&far[..]]);
    }
    #[test]
    fn signs_join_programs() {
        assert_eq!(words("a|b 2>&1 >f"), ["a", "|", "b", "2Same(1)", "1Writef"]);
        assert_eq!(
            words("a 2 >f <g 3>>h &>i"),
            ["a", "2", "1Writef", "0Readg", "3Appendh", "1Both(false)i"]
        );
        let list = parse(vec![Piece::Text(b"a && b || c ; d & e;")], &none).unwrap();
        let links: Vec<_> = list
            .iter()
            .map(|p| (p.link, p.background, p.place.clone()))
            .collect();
        assert_eq!(
            links,
            [
                (Link::Always, false, 0..1),
                (Link::And, false, 5..6),
                (Link::Or, false, 10..11),
                (Link::Always, true, 14..15),
                (Link::Always, false, 18..19),
            ]
        );
    }
    #[test]
    fn each_line_of_a_text_is_a_command() {
        let read = |text: &str| {
            let list = parse_lines(text.as_bytes(), &none, &|_| None).unwrap();
            let words = |own: &Command| {
                let words = own.words.iter().flat_map(|word| word.expand(&Fixed));
                String::from_utf8(words.collect::<Vec<_>>().join(&b' ')).unwrap()
            };
            let list = list.iter().map(|own| {
                let commands: Vec<_> = own.commands.iter().map(words).collect();
                (own.link, commands.join("|"))
            });
            list.collect::<Vec<_>>()
        };
        let always = |all: &[&str]| -> Vec<_> {
            let all = all.iter().map(|own| (Link::Always, (*own).to_owned()));
            all.collect()
        };
        assert_eq!(read("rm a\ncp b a\n"), always(&["rm a", "cp b a"]));
        assert_eq!(read("a # b\r\n\n  \n# c\nd &\ne"), always(&["a", "d", "e"]));
        assert_eq!(read("a |\n\nb 'c\nd' \\\ne"), always(&["a|b c\nd e"]));
        let both = [(Link::Always, "a".to_owned()), (Link::And, "b".to_owned())];
        assert_eq!(read("a &&\nb"), both);
        let wrong = parse_lines(b"a >\nb", &none, &|_| None);
        assert!(matches!(wrong, Err(Stop::Wrong(_))));
    }
    #[test]
    fn some_lines_are_of_sh() {
        for line in ["$(echo ls) .", ". file", "a=(1 2)", "a+=(3 4)"] {
            assert!(is_of_sh(line.as_bytes()), "{line}");
        }
        for line in ["$x(a)", ".5 a", "a = (1 2)", "=(a b)", "a(b c)", "+=(a b)"] {
            assert!(!is_of_sh(line.as_bytes()), "{line}");
        }
    }
    #[test]
    fn a_line_of_sh_sets_its_own_names() {
        for line in [
            "n=1",
            "a; n+=1",
            "for n in a",
            "x | while read -r a n",
            "((n++))",
            "n[0]=1",
            "printf -v n a",
        ] {
            assert!(sets(line.as_bytes(), b"n"), "{line}");
        }
        for line in [
            "a $n",
            "a ${n}=",
            "a --n=1",
            "a.n=1",
            "an=1",
            "((n == 1))",
            "for a in $n",
        ] {
            assert!(!sets(line.as_bytes(), b"n"), "{line}");
        }
    }
    #[test]
    fn some_lines_stop() {
        let stop = |line: &str| parse(vec![Piece::Text(line.as_bytes())], &none).unwrap_err();
        for line in ["a 'b", "a \"b", "a \\", "a |", "a &&"] {
            assert_eq!(stop(line), Stop::Unfinished, "{line}");
        }
        for line in [
            "(a)",
            "a `b`",
            "a $(b)",
            "a \"$(b)\"",
            "X=1 a",
            "a << E",
            "if a",
            "a ${b:-c}",
            "a $1",
            "a;;",
        ] {
            assert!(matches!(stop(line), Stop::Shell(_)), "{line}");
        }
        for line in ["| a", "a ; ; b", "a >"] {
            assert!(matches!(stop(line), Stop::Wrong(_)), "{line}");
        }
    }
    #[test]
    fn aliases_stand_for_the_first_word() {
        let alias = |name: &[u8]| match name {
            b"ls" => Some(b"ls -F".to_vec()),
            b"ll" => Some(b"ls -l".to_vec()),
            _ => None,
        };
        let run = |line: &str| {
            let list = parse(vec![Piece::Text(line.as_bytes())], &alias).unwrap();
            let words = list.iter().flat_map(|p| &p.commands).flat_map(|c| &c.words);
            let words = words.flat_map(|word| word.expand(&Fixed));
            words
                .map(|w| String::from_utf8(w).unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(run("ll ls"), ["ls", "-F", "-l", "ls"]);
        assert_eq!(run("'ls' x"), ["ls", "x"]);
        assert_eq!(run("\\ls | ls"), ["ls", "ls", "-F"]);
    }
    #[test]
    fn an_alias_that_names_itself_after_a_sign_ends() {
        let alias = |name: &[u8]| match name {
            b"ls" => Some(b"clear; ls".to_vec()),
            b"a" => Some(b"b | a".to_vec()),
            b"b" => Some(b"a && b".to_vec()),
            _ => None,
        };
        let run = |line: &str| {
            let list = parse(vec![Piece::Text(line.as_bytes())], &alias).unwrap();
            let commands = list.iter().flat_map(|p| &p.commands);
            let words = commands.flat_map(|c| c.words.iter().flat_map(|w| w.expand(&Fixed)));
            let words: Vec<_> = words.map(|w| String::from_utf8(w).unwrap()).collect();
            words.join(" ")
        };
        assert_eq!(run("ls; ls"), "clear ls clear ls");
        assert_eq!(run("a"), "a b a");
    }
    #[test]
    fn a_text_of_sh_is_whole_or_not() {
        for text in [
            "cat > f <<EOF",
            "cat <<EOF\nrm -rf x",
            "cat <<EOF\nEOF ",
            "cat <<EOF\n\tEOF",
            "cat <<EOF\nEOF\r",
            "cat <<-'EOF'\n\tEOF\t",
            "cat <<A <<'B C'\nA\nB C ",
            "cat <<EOF\nx\\\nEOF",
            "cat <<\"E\\\"F\"\nEF",
            "cat <<'E F'\nE",
            "cat <<A <<B\nA",
            "cat <<-E\n\tx",
            "cat <<''\nx",
            "ssh $(host) '",
            "ssh $(host) \"",
            "echo $(cat <<E\nx\nE",
            "echo \"$(date)",
            "echo ${a:-",
            "echo `date",
            "echo $((1 + (2",
            "echo $(a) |",
            "echo $(a) &&\n",
            "echo $(a) \\",
            "ls | while read f; do",
            "ls | while read f; do\nrm \"$f\"; done | { cat",
            "for f in a; do if b; then c; fi",
            "for f in $(ls); do echo done",
            "case x in\na) b ;;",
            "f() {",
            "f()\n{ rm x",
            "function f {",
            "(a; b",
        ] {
            assert!(shape(text.as_bytes()).open, "{text}");
        }
        for text in [
            "cat > f <<EOF\nrm -rf 'x\nEOF",
            "cat <<E\\OF; b\nx\nEOF\nc",
            "cat <<A <<B\nA\nB",
            "cat <<A <<'B C'\nA \nA\nB C",
            "cat <<EOF\r\nx\r\nEOF\r",
            "cat <<'EOF'\nx\\\nEOF",
            "cat <<EOF\nx\\\\\nEOF",
            "cat <<\"E\\\"F\"\nE\"F",
            "cat <<E\\\nOF\nEOF",
            "cat <<-E\n\tx\n\t\tE\n",
            "cat <<''\nx\n",
            "cat <<< x",
            "echo $((1 << 2)) $(date)",
            "echo '<<E' \"<<E\" \\< x # <<E",
            "echo $(cat <<E\nx)\nE\n) y",
            "echo ${a:-'}'} `date` \"${b}\"",
            "ls | while read f; do echo $(date) done; done",
            "for f in a; do if b; then c; fi; done > f",
            "case x in\na) b ;;\n(c) if d; then e; fi ;;\nesac",
            "f() { a; }",
            "function f { a; }",
            "a & b &",
            "a 2>&1 &> f >| g",
            "done",
            "a )",
            "echo if while {",
        ] {
            assert!(!shape(text.as_bytes()).open, "{text}");
        }
        assert!(shape(b"cat <<'E'").document);
        assert!(!shape(b"1 << 2").document);
        for (line, begins) in [
            ("for f in *; do", true),
            ("for (const f of a b) {", false),
            ("for ((i = 0; i < 3; i++)); do\n:", true),
            ("for ((i = 0; i < 3; i++)) { :; }", true),
            ("for ((a, b) of [1]) { a b }", false),
            ("if test -d x; then", true),
            ("f() {", true),
            ("f(1) {", false),
        ] {
            assert_eq!(begins_sh(line.as_bytes()), begins, "{line}");
        }
    }
    #[test]
    fn values_of_a_template_are_never_taken_apart() {
        let values =
            |list: &[&str]| Piece::Values(list.iter().map(|s| s.as_bytes().to_vec()).collect());
        let pieces = vec![
            Piece::Text(b"cp --to="),
            values(&["a b; rm *"]),
            Piece::Text(b" "),
            values(&["x", "", "$V"]),
            Piece::Text(b"y "),
            values(&[]),
        ];
        let list = parse(pieces, &none).unwrap();
        let words = list[0].commands[0]
            .words
            .iter()
            .flat_map(|word| word.expand(&Fixed));
        let words: Vec<_> = words.map(|w| String::from_utf8(w).unwrap()).collect();
        assert_eq!(words, ["cp", "--to=a b; rm *", "x", "", "$Vy"]);
        let pieces = vec![Piece::Text(b"a # "), values(&["v"]), Piece::Text(b" b\nc")];
        let list = parse(pieces, &none).unwrap();
        assert_eq!(list[0].commands[0].words.len(), 2);
    }
    #[test]
    fn lines_of_an_option_go_to_sh() {
        for line in [
            "a; b",
            "a | b",
            "echo $X",
            "echo \"$X\"",
            "~/a",
            "X=1 a",
            "# a",
            "ls *",
            "a\nb",
        ] {
            assert!(needs_shell(line.as_bytes()), "{line}");
        }
        for line in [
            "ls /bin",
            "echo 'a; b'",
            "echo \"a; b\"",
            "echo a\\;b",
            "x --y=1",
        ] {
            assert!(!needs_shell(line.as_bytes()), "{line}");
        }
        for (line, call) in [
            ("print(1)", true),
            ("print()", true),
            ("pwd().length", true),
            ("console.log(); f()", true),
            ("f()\n{ a; }", false),
            ("f() (a)", false),
            ("f() if a; then b; fi", false),
            ("console.log('a'); print(2)", true),
            ("f() { a; }", false),
            ("(a)", false),
            ("a (b)", false),
        ] {
            assert_eq!(is_call(line.as_bytes()), call, "{line}");
        }
        for (line, own) in [
            ("a && b &", Some("a && b ")),
            ("a & b &", None),
            ("a; b &", None),
            ("a &&", None),
            ("a 'b &", None),
        ] {
            assert_eq!(
                stays_behind(line.as_bytes()),
                own.map(str::as_bytes),
                "{line}"
            );
        }
        for (line, needs) in [
            ("exit (0 || 37)", false),
            ("exit 0;", true),
            ("exit $(f)", true),
            ("exit 'a;b'", false),
        ] {
            assert_eq!(exit_needs_shell(line.as_bytes()), needs, "{line}");
        }
    }

    #[test]
    fn a_script_goes_on_to_its_last_bracket() {
        for (text, open) in [
            ("if (x) {\n  let a = = 1;", true),
            ("if (x) {\n  let a = = 1;\n}", false),
            ("const f = () => {\n  // it's }\n", true),
            ("f(`${a ? '}' : `b`} {`)", false),
            ("f(`${a", true),
            ("x = { a: /[/}]{'/.test(b) }", false),
            ("x = { a: 6 / 2 }; y = '}", false),
            ("return /* } */ /\"}/ {", true),
            ("/* {", true),
        ] {
            assert_eq!(is_open_script(text.as_bytes()), open, "{text}");
        }
    }
    #[test]
    fn a_block_goes_on_to_its_last_bracket() {
        for (text, open) in [
            ("{\ntouch one", true),
            ("{\ntouch one\n}", false),
            ("{ echo '}'", true),
            ("{ echo it\\'s }", false),
            ("{ # }\n", true),
            ("(cd /; {\nls)", true),
            ("(() => { if (a b) {} })()", false),
        ] {
            assert_eq!(is_in_brackets(text.as_bytes()), open, "{text}");
        }
    }
}
