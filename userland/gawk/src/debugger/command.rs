//! The commands of the debugger, as they are written. Their text has a character for each byte.
use crate::value::is_exact;
use std::collections::VecDeque;

/// The name of each command, its short form, and what it does.
pub(super) const COMMANDS: [(&str, &str, &str); 42] = [
    ("backtrace", "bt", "backtrace [N] - show the active functions, or the N innermost ones, or the outermost ones if N is negative"),
    ("break", "b", "break [[FILE:]LINE | [FILE:]FUNCTION] [\"CONDITION\"] - stop at this place, if the condition holds"),
    ("clear", "", "clear [[FILE:]LINE | [FILE:]FUNCTION] - delete the breakpoints at this place"),
    ("commands", "", "commands [N] - read commands, up to a line with end, to run when breakpoint or watchpoint N stops the program"),
    ("condition", "", "condition N [\"CONDITION\"] - give breakpoint or watchpoint N a condition, or take it away"),
    ("continue", "c", "continue [N] - go on, and pass the breakpoint here N times"),
    ("delete", "d", "delete [N | N-M]... - delete these breakpoints, or all"),
    ("disable", "", "disable [N | N-M]... - pass over these breakpoints, or all"),
    ("display", "", "display [VARIABLE | $N] - show this at every stop, or show all of these now"),
    ("down", "", "down [N] - select the function N levels further in"),
    ("dump", "", "dump [FILE] - show the inner instructions of the program, or write them to a file"),
    ("enable", "e", "enable [once | del] [N | N-M]... - use these breakpoints, or all, or only for one stop"),
    ("end", "", "end - end the commands of a breakpoint, or the statements of eval"),
    ("eval", "", "eval \"STATEMENTS\" | eval [NAME, ...] - run statements of the language here, those of the lines up to one with end if none are given, with the names as their own variables"),
    ("exit", "", "exit - the same as quit"),
    ("finish", "", "finish - go on until the selected function returns"),
    ("frame", "f", "frame [N] - select the active function N, where 0 is the innermost one"),
    ("help", "h", "help [COMMAND] - describe a command, or all"),
    ("ignore", "", "ignore N COUNT - pass breakpoint N this many times"),
    ("info", "i", "info args | break | display | frame | functions | locals | source | sources | variables | watch - show what there is of these"),
    ("list", "l", "list [- | + | [FILE:]LINE | FIRST-LAST | FUNCTION] - show lines of the program"),
    ("next", "n", "next [N] - go on to the next line, N times, and run the functions it calls to their end"),
    ("nexti", "ni", "nexti [N] - run one inner instruction, or N, and the functions it calls to their end"),
    ("option", "o", "option [NAME[=VALUE]] - show or change the options of the debugger"),
    ("print", "p", "print VARIABLE | $N | @ARRAY ... - show values, or all the elements of an array"),
    ("printf", "", "printf FORMAT[, ITEM]... - print values as the statement of the language does"),
    ("quit", "q", "quit - leave the debugger"),
    ("return", "", "return [VALUE] - leave the selected function now, with this value"),
    ("run", "r", "run - start the program, or start it again"),
    ("save", "", "save FILE - write the commands of this session to a file"),
    ("set", "", "set VARIABLE = VALUE - assign a number or a string to a variable, an element, or a field"),
    ("silent", "", "silent - show nothing at a stop, as one of the commands of a breakpoint"),
    ("source", "", "source FILE - run the commands of a file"),
    ("step", "s", "step [N] - go on to the next line, N times, also into functions"),
    ("stepi", "si", "stepi [N] - run one inner instruction, or N, also into functions"),
    ("tbreak", "t", "tbreak [[FILE:]LINE | [FILE:]FUNCTION] [\"CONDITION\"] - stop at this place once"),
    ("trace", "", "trace on | off - show each inner instruction before it runs, or stop that"),
    ("undisplay", "", "undisplay [N]... - show these items no longer, or none"),
    ("until", "u", "until [[FILE:]LINE | [FILE:]FUNCTION] - go on to a later line, or to this place, or until the function returns"),
    ("unwatch", "", "unwatch [N]... - delete these watchpoints, or all"),
    ("up", "", "up [N] - select the function N levels further out"),
    ("watch", "w", "watch VARIABLE | $N [\"CONDITION\"] - stop when the value of this changes"),
];
/// What is the same as another command, and is not to be found by a part of its name.
const WHERE: &str = "where";
pub(super) const TOPICS: [&str; 10] = [
    "args",
    "break",
    "display",
    "frame",
    "functions",
    "locals",
    "source",
    "sources",
    "variables",
    "watch",
];

pub(super) const SYNTAX: &str = "error: syntax error";
const ZERO: &str = "error: non-zero integer value";
const CHARACTER: &str = "error: invalid character";
const UNTERMINATED: &str = "error: unterminated string";

/// What is wrong with a command, as it is shown.
type Read<T> = Result<T, String>;

/// A function of the program: its name, its parameters, and the line of the source where it is.
pub(super) struct Described {
    pub(super) name: String,
    pub(super) params: Vec<String>,
    pub(super) line: usize,
}
/// What the program has that commands can name.
pub(super) struct Known<'a> {
    pub(super) functions: &'a [Described],
    /// The names of the program's files.
    pub(super) files: &'a [String],
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Constant {
    Number(String, f64),
    Text(String),
}
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Root {
    Named(String),
    Field(usize),
}
/// A variable, an element of one, or a field.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Item {
    pub(super) root: Root,
    pub(super) keys: Vec<Vec<Constant>>,
    /// Whether all the elements are meant.
    pub(super) whole: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Argument {
    Constant(Constant),
    Item(Item),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Spot {
    /// A line of a file.
    Line(usize),
    /// A function of the program.
    Function(usize),
}
/// A place in the program, and its file if that is given.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub(super) file: Option<usize>,
    pub(super) spot: Spot,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum List {
    More,
    Before,
    Around(Place),
    Lines(usize, usize),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Disposition {
    Keep,
    /// Disable the breakpoint after a stop.
    Once,
    Delete,
}
pub(super) type Ranges = Vec<(usize, usize)>;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Command {
    Backtrace(Option<i64>),
    Break(bool, Option<Place>, Option<String>),
    Clear(Option<Place>),
    Commands(Option<usize>),
    Condition(usize, Option<String>),
    Continue(Option<usize>),
    Delete(Ranges),
    Enable(Option<Disposition>, Ranges),
    Display(Option<Item>),
    End,
    Eval(String),
    /// Statements that follow, with their own variables.
    EvalLines(Vec<String>),
    Finish,
    Frame(Option<i64>),
    Help(Option<String>),
    Ignore(usize, usize),
    Info(String),
    List(List),
    /// Go on by lines, also into functions if true.
    Step(bool, Option<usize>),
    /// The same for instructions.
    Instruction(bool, Option<usize>),
    Option(Option<(String, Option<String>)>),
    Print(Vec<Item>),
    Printf(Vec<Argument>),
    Quit,
    Return(Option<Constant>),
    Run,
    Save(String),
    Set(Item, Constant),
    Silent,
    Source(String),
    Trace(bool),
    Dump(Option<String>),
    Undisplay(Ranges),
    Until(Option<Place>),
    Unwatch(Ranges),
    Up(i64),
    Watch(Item, Option<String>),
}

/// The command that WORD is, whole or shortened to a part that only one name starts with.
pub(super) fn named(word: &str) -> Option<&'static str> {
    if let Some(found) = COMMANDS
        .iter()
        .find(|c| c.0 == word || c.1 == word && !word.is_empty())
    {
        return Some(found.0);
    }
    if word.len() > 1 && WHERE.starts_with(word) {
        return Some("backtrace");
    }
    let mut starting = COMMANDS.iter().filter(|c| c.0.starts_with(word));
    match (starting.next(), starting.next()) {
        (Some(found), None) => Some(found.0),
        _ => None,
    }
}

/// The text of a string that starts behind a quote, and what follows it.
fn quoted(s: &str) -> Option<(String, &str)> {
    let mut text = String::new();
    let mut chars = s.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((text, &s[at + 1..])),
            '\\' => {
                let (_, next) = chars.next()?;
                let known = match next {
                    '"' | '\\' => next,
                    'a' => '\x07',
                    'b' => '\x08',
                    'f' => '\x0c',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'v' => '\x0b',
                    // What it means is up to the language.
                    _ => {
                        text.push('\\');
                        next
                    }
                };
                text.push(known);
            }
            c => text.push(c),
        }
    }
    None
}

/// The first of these, if it is what is WANTED.
fn take<T>(of: &mut VecDeque<T>, wanted: impl Fn(&T) -> bool) -> Option<T> {
    of.front().is_some_and(wanted).then(|| of.pop_front())?
}
fn blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

#[derive(Clone, Debug, PartialEq)]
enum Word {
    Bare(String),
    Quoted(String),
}
/// The words of S up to a comment, and what ends them too early.
fn words(s: &str) -> (VecDeque<Word>, Option<&'static str>) {
    let mut found = VecDeque::new();
    let mut rest = s.trim_start_matches(blank);
    while !rest.is_empty() && !rest.starts_with('#') {
        if let Some(text) = rest.strip_prefix('"') {
            let Some((text, after)) = quoted(text) else {
                return (found, Some(UNTERMINATED));
            };
            found.push_back(Word::Quoted(text));
            rest = after;
        } else {
            let end = rest.find(blank).unwrap_or(rest.len());
            found.push_back(Word::Bare(rest[..end].to_owned()));
            rest = &rest[end..];
        }
        rest = rest.trim_start_matches(blank);
    }
    (found, None)
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Name(String),
    Number(String, f64),
    Text(String),
    Sign(char),
}
/// Where the number at the start of S ends, and its value.
fn number(s: &str) -> (usize, f64) {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        let end = hex.bytes().take_while(u8::is_ascii_hexdigit).count();
        if end > 0 {
            let value = |n: f64, c: char| n * 16. + f64::from(c.to_digit(16).unwrap_or(0));
            return (end + 2, hex[..end].chars().fold(0., value));
        }
    }
    let mut end = digits(s);
    if s[end..].starts_with('.') {
        end += 1 + digits(&s[end + 1..]);
    }
    if let Some(power) = s[end..].strip_prefix(['e', 'E']) {
        let sign = usize::from(power.starts_with(['+', '-']));
        let count = digits(&power[sign..]);
        if count > 0 {
            end += 1 + sign + count;
        }
    }
    (end, s[..end].parse().unwrap_or(0.))
}
/// The parts of an argument that names values, and what ends them too early.
fn tokens(s: &str) -> (VecDeque<Token>, Option<&'static str>) {
    let mut found = VecDeque::new();
    let mut rest = s.trim_start_matches(blank);
    let letter = |c: char| c.is_ascii_alphabetic() || c == '_';
    while let Some(c) = rest.chars().next().filter(|&c| c != '#') {
        if letter(c) {
            let mut end = 0;
            loop {
                let part = &rest[end..];
                let letters = |c: char| !letter(c) && !c.is_ascii_digit();
                end += part.find(letters).unwrap_or(part.len());
                let after = rest[end..].strip_prefix("::");
                if !after.is_some_and(|after| after.starts_with(letter)) {
                    break;
                }
                end += 2;
            }
            let name = &rest[..end];
            let name = name.strip_prefix("awk::").unwrap_or(name);
            found.push_back(Token::Name(name.to_owned()));
            rest = &rest[end..];
        } else if c.is_ascii_digit() {
            let (end, value) = number(rest);
            found.push_back(Token::Number(rest[..end].to_owned(), value));
            rest = &rest[end..];
        } else if c == '"' {
            let Some((text, after)) = quoted(&rest[1..]) else {
                return (found, Some(UNTERMINATED));
            };
            found.push_back(Token::Text(text));
            rest = after;
        } else if ",[]@$=+-:".contains(c) {
            found.push_back(Token::Sign(c));
            rest = &rest[1..];
        } else {
            return (found, Some(CHARACTER));
        }
        rest = rest.trim_start_matches(blank);
    }
    (found, None)
}

struct Tokens(VecDeque<Token>);
impl Tokens {
    fn sign(&mut self, c: char) -> bool {
        take(&mut self.0, |t| *t == Token::Sign(c)).is_some()
    }
    fn end(&self) -> Read<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        Err(SYNTAX.into())
    }
    fn text(&mut self) -> Option<String> {
        match take(&mut self.0, |t| matches!(t, Token::Text(_)))? {
            Token::Text(text) => Some(text),
            _ => None,
        }
    }
    fn constant(&mut self) -> Read<Constant> {
        let minus = self.sign('-');
        let signed = minus || self.sign('+');
        match self.0.pop_front() {
            Some(Token::Number(_, value)) if value.is_infinite() && !is_exact() => {
                Err("error: Numerical result out of range".into())
            }
            Some(Token::Number(text, value)) if minus => {
                Ok(Constant::Number(format!("-{text}"), -value))
            }
            Some(Token::Number(text, value)) => Ok(Constant::Number(text, value)),
            Some(Token::Text(text)) if !signed => Ok(Constant::Text(text)),
            _ => Err(SYNTAX.into()),
        }
    }
    fn item(&mut self) -> Read<Item> {
        let whole = self.sign('@');
        if !whole && self.sign('$') {
            return match self.0.pop_front() {
                Some(Token::Number(_, n)) => Ok(Item {
                    root: Root::Field(n as usize),
                    keys: Vec::new(),
                    whole,
                }),
                _ => Err(SYNTAX.into()),
            };
        }
        let Some(Token::Name(name)) = self.0.pop_front() else {
            return Err(SYNTAX.into());
        };
        let mut keys = Vec::new();
        while self.sign('[') {
            let mut key = vec![self.constant()?];
            while self.sign(',') {
                key.push(self.constant()?);
            }
            if !self.sign(']') {
                return Err(SYNTAX.into());
            }
            keys.push(key);
        }
        Ok(Item {
            root: Root::Named(name),
            keys,
            whole,
        })
    }
    /// An item that is not all the elements of an array.
    fn single(&mut self) -> Read<Item> {
        self.item().and_then(|item| {
            if item.whole {
                Err(SYNTAX.into())
            } else {
                Ok(item)
            }
        })
    }
    fn argument(&mut self) -> Read<Argument> {
        match self.0.front() {
            Some(Token::Name(_) | Token::Sign('$' | '@')) => self.single().map(Argument::Item),
            _ => self.constant().map(Argument::Constant),
        }
    }
}

/// Read values with GRAMMAR. What ends them too early is an error, and so is what lacks then.
fn data(s: &str, grammar: impl FnOnce(&mut Tokens) -> Read<Command>) -> Read<Command> {
    let (found, cut) = tokens(s);
    let mut found = Tokens(found);
    let read = grammar(&mut found).and_then(|command| found.end().map(|()| command));
    match (cut, read) {
        (None, read) => read,
        (Some(cut), Ok(_)) => Err(cut.into()),
        (Some(cut), Err(e)) => Err(format!("{cut}\n{e}")),
    }
}

/// N, if it is written as a number without a sign.
fn whole(s: &str) -> Option<usize> {
    let digits = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    // One with more digits than there are is larger than all that it could mean.
    digits.then(|| s.parse().unwrap_or(usize::MAX))
}
fn positive(s: &str) -> Read<usize> {
    match whole(s) {
        Some(0) => Err(ZERO.into()),
        Some(n) => Ok(n),
        None => Err(SYNTAX.into()),
    }
}

struct Words<'a> {
    words: VecDeque<Word>,
    known: &'a Known<'a>,
}
impl Words<'_> {
    fn end(&self) -> Read<()> {
        if self.words.is_empty() {
            return Ok(());
        }
        Err(SYNTAX.into())
    }
    fn next(&mut self) -> Option<String> {
        match self.words.pop_front()? {
            Word::Bare(word) | Word::Quoted(word) => Some(word),
        }
    }
    /// The next word, if there is one, which has no quotes.
    fn bare(&mut self) -> Read<Option<String>> {
        match self.words.pop_front() {
            Some(Word::Bare(word)) => Ok(Some(word)),
            Some(Word::Quoted(_)) => Err(SYNTAX.into()),
            None => Ok(None),
        }
    }
    fn text(&mut self) -> Option<String> {
        match take(&mut self.words, |word| matches!(word, Word::Quoted(_)))? {
            Word::Quoted(text) => Some(text),
            Word::Bare(_) => None,
        }
    }
    fn count(&mut self) -> Read<Option<usize>> {
        self.bare()?.map(|word| positive(&word)).transpose()
    }
    fn level(&mut self) -> Read<Option<i64>> {
        let level = |word: String| {
            let digits = word.strip_prefix(['-', '+']).unwrap_or(&word);
            let n = whole(digits).ok_or(SYNTAX)?;
            let n = i64::try_from(n).unwrap_or(i64::MAX);
            Ok(if word.starts_with('-') { -n } else { n })
        };
        self.bare()?.map(level).transpose()
    }
    fn function(&self, name: &str) -> Read<Spot> {
        let found = self.known.functions.iter().position(|f| f.name == name);
        found.map(Spot::Function).ok_or_else(|| {
            let mut e = format!("error: no such function - `{name}'");
            if !self.words.is_empty() {
                e += "\n";
                e += SYNTAX;
            }
            e
        })
    }
    fn place(&mut self) -> Read<Option<Place>> {
        let word = match self.words.pop_front() {
            None => return Ok(None),
            Some(Word::Quoted(name)) => {
                let spot = self.function(&name)?;
                return Ok(Some(Place { file: None, spot }));
            }
            Some(Word::Bare(word)) => word,
        };
        if word.strip_prefix(['-', '+']).and_then(whole).is_some() {
            return Err(SYNTAX.into());
        }
        let (file, name) = match word.rsplit_once(':') {
            Some(("", _) | (_, "")) => return Err(SYNTAX.into()),
            // The two colons of a namespace are no mark of a file.
            Some((file, name)) if !file.ends_with(':') => {
                let files = &self.known.files;
                let found = files.iter().position(|f| f == file).ok_or_else(|| {
                    format!(
                        "error: cannot find source file named `{file}': No such file or directory"
                    )
                })?;
                (Some(found), name)
            }
            _ => (None, word.as_str()),
        };
        let spot = match whole(name) {
            Some(_) => Spot::Line(positive(name)?),
            None => self.function(name)?,
        };
        Ok(Some(Place { file, spot }))
    }
    /// Numbers, and numbers from one to another.
    fn ranges(&mut self) -> Read<Ranges> {
        let mut text = String::new();
        while let Some(word) = self.bare()? {
            text += &word.replace('-', " - ");
            text.push(' ');
        }
        let mut parts = text.split_ascii_whitespace().peekable();
        let mut found = Vec::new();
        while let Some(first) = parts.next() {
            let first = positive(first)?;
            let mut last = first;
            if parts.next_if_eq(&"-").is_some() {
                last = positive(parts.next().unwrap_or_default())?;
            }
            if last < first {
                return Err(format!(
                    "error: invalid range specification: {first} - {last}"
                ));
            }
            found.push((first, last));
        }
        Ok(found)
    }
}

/// The name of an option and its new value.
fn setting(s: &str) -> Read<Command> {
    let s = s.trim_matches(blank);
    if s.is_empty() || s.starts_with('#') {
        return Ok(Command::Option(None));
    }
    let end = s.find(|c| blank(c) || c == '=').unwrap_or(s.len());
    let (name, rest) = (s[..end].to_owned(), s[end..].trim_start_matches(blank));
    if rest.is_empty() || rest.starts_with('#') {
        return Ok(Command::Option(Some((name, None))));
    }
    let Some(value) = rest.strip_prefix('=') else {
        return Err(SYNTAX.into());
    };
    let (mut words, cut) = words(value);
    if let Some(cut) = cut {
        return Err(cut.into());
    }
    match (words.pop_front(), words.pop_front()) {
        (Some(Word::Bare(value) | Word::Quoted(value)), None) => {
            Ok(Command::Option(Some((name, Some(value)))))
        }
        _ => Err(SYNTAX.into()),
    }
}

/// The names that eval gives its own variables, or its statements.
fn statements(s: &str) -> Read<Command> {
    data(s, |t| {
        if let Some(text) = t.text() {
            return Ok(Command::Eval(text));
        }
        let mut names = Vec::new();
        while let Some(token) = t.0.pop_front() {
            let Token::Name(name) = token else {
                return Err(SYNTAX.into());
            };
            names.push(name);
            if t.0.is_empty() {
                break;
            }
            if !t.sign(',') || t.0.is_empty() {
                return Err(SYNTAX.into());
            }
        }
        Ok(Command::EvalLines(names))
    })
}

/// Read a command, which is not blank and no comment.
pub(super) fn parse(line: &str, known: &Known) -> Read<Command> {
    let line = line.trim_matches(blank);
    let end = line.find(blank).unwrap_or(line.len());
    let (word, rest) = line.split_at(end);
    let word = if word == "?" { "help" } else { word };
    if !word.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err("error: invalid character in command".into());
    }
    let Some(name) = named(word) else {
        return Err(format!("error: unknown command - `{word}', try help"));
    };
    match name {
        "option" => return setting(rest),
        "eval" => return statements(rest),
        "display" => {
            return data(rest, |t| {
                let item = (!t.0.is_empty()).then(|| t.single()).transpose()?;
                Ok(Command::Display(item))
            })
        }
        "print" => {
            return data(rest, |t| {
                let mut items = vec![t.item()?];
                while !t.0.is_empty() {
                    t.sign(',');
                    items.push(t.item()?);
                }
                Ok(Command::Print(items))
            })
        }
        "printf" => {
            return data(rest, |t| {
                let mut all = vec![t.argument()?];
                while t.sign(',') {
                    all.push(t.argument()?);
                }
                Ok(Command::Printf(all))
            })
        }
        "return" => {
            return data(rest, |t| {
                let value = (!t.0.is_empty()).then(|| t.constant()).transpose()?;
                Ok(Command::Return(value))
            })
        }
        "set" => {
            return data(rest, |t| {
                let item = t.single()?;
                if !t.sign('=') {
                    return Err(SYNTAX.into());
                }
                Ok(Command::Set(item, t.constant()?))
            })
        }
        "watch" => {
            return data(rest, |t| {
                let item = t.single()?;
                Ok(Command::Watch(item, t.text()))
            })
        }
        _ => {}
    }
    let (found, cut) = words(rest);
    let mut words = Words {
        words: found,
        known,
    };
    let read = arguments(name, &mut words).and_then(|command| words.end().map(|()| command));
    match (cut, read) {
        (None, read) => read,
        (Some(cut), Ok(_)) => Err(cut.into()),
        (Some(cut), Err(e)) => Err(format!("{cut}\n{e}")),
    }
}

fn arguments(name: &str, words: &mut Words) -> Read<Command> {
    let syntax = || String::from(SYNTAX);
    Ok(match name {
        "backtrace" => Command::Backtrace(words.level()?),
        "break" | "tbreak" => {
            let once = name == "tbreak";
            let place = match words.words.front() {
                // A condition alone is for the place where the program is.
                Some(Word::Quoted(_)) if words.words.len() == 1 => None,
                _ => words.place()?,
            };
            Command::Break(once, place, words.text())
        }
        "clear" => Command::Clear(words.place()?),
        "commands" => Command::Commands(words.count()?),
        "condition" => {
            let n = words.count()?.ok_or_else(syntax)?;
            Command::Condition(n, words.text())
        }
        "continue" => Command::Continue(words.count()?),
        "delete" => Command::Delete(words.ranges()?),
        "disable" => Command::Enable(None, words.ranges()?),
        "enable" => {
            let mut how = Disposition::Keep;
            if let Some(Word::Bare(word)) = words.words.front() {
                if !word.starts_with(|c: char| c.is_ascii_digit()) {
                    how = match word.as_str() {
                        "once" => Disposition::Once,
                        "del" => Disposition::Delete,
                        _ => return Err(format!("error: enable: invalid option - `{word}'")),
                    };
                    words.words.pop_front();
                }
            }
            Command::Enable(Some(how), words.ranges()?)
        }
        "down" => Command::Up(-words.level()?.unwrap_or(1)),
        "up" => Command::Up(words.level()?.unwrap_or(1)),
        "end" => Command::End,
        "exit" | "quit" => Command::Quit,
        "finish" => Command::Finish,
        "frame" => Command::Frame(words.level()?),
        "help" => Command::Help(words.next()),
        "ignore" => {
            let n = words.count()?.ok_or_else(syntax)?;
            let count = words.bare()?.as_deref().and_then(whole);
            Command::Ignore(n, count.ok_or_else(syntax)?)
        }
        "info" => {
            let topic = words.bare()?.ok_or_else(syntax)?;
            if !words.words.is_empty() || whole(&topic).is_some() {
                return Err(syntax());
            }
            if !TOPICS.contains(&topic.as_str()) {
                return Err(format!("error: info: invalid option - `{topic}'"));
            }
            Command::Info(topic)
        }
        "list" => Command::List(match words.words.front() {
            None => List::More,
            Some(Word::Bare(word)) if word == "+" || word == "-" => {
                let list = if word == "+" {
                    List::More
                } else {
                    List::Before
                };
                words.words.pop_front();
                list
            }
            Some(Word::Bare(word))
                if word.starts_with(|c: char| c.is_ascii_digit())
                    && word.bytes().all(|b| b.is_ascii_digit() || b == b'-')
                    && (word.contains('-') || words.words.len() > 1) =>
            {
                match words.ranges()?[..] {
                    [(first, last)] => List::Lines(first, last),
                    _ => return Err(syntax()),
                }
            }
            Some(_) => List::Around(words.place()?.ok_or_else(syntax)?),
        }),
        "next" => Command::Step(false, words.count()?),
        "step" => Command::Step(true, words.count()?),
        "nexti" => Command::Instruction(false, words.count()?),
        "stepi" => Command::Instruction(true, words.count()?),
        "dump" => Command::Dump(words.next()),
        "run" => Command::Run,
        "save" => Command::Save(words.next().ok_or_else(syntax)?),
        "silent" => Command::Silent,
        "source" => Command::Source(words.next().ok_or_else(syntax)?),
        "trace" => match words.bare()?.as_deref() {
            Some("off") => Command::Trace(false),
            Some("on") => Command::Trace(true),
            _ => return Err(syntax()),
        },
        "undisplay" => Command::Undisplay(words.ranges()?),
        "until" => Command::Until(words.place()?),
        "unwatch" => Command::Unwatch(words.ranges()?),
        _ => return Err(syntax()),
    })
}
