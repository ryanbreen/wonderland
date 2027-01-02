//! AWK syntax. A slash starts an ERE only where an operand is expected.
//! Infix binding powers follow the GNU Awk User's Guide, section 6.5.
use super::{
    cli::{Config, End, Lint},
    modules, raw, syntax, value, ByteSlice, ByteString, Unit,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

#[derive(Clone, Debug, Default)]
pub struct Program {
    pub rules: Vec<(Pattern, Vec<Stmt>)>,
    pub functions: HashMap<String, (Vec<String>, Vec<Stmt>)>,
    /// Where each rule and each function starts in the source.
    pub rule_at: Vec<usize>,
    pub function_at: HashMap<String, usize>,
    /// Where the comments start and end, in a program to print.
    pub comments: Vec<(usize, usize)>,
    /// Where each @namespace starts, and its name, which is empty for awk.
    pub spaces: Vec<(usize, String)>,
}

/// Where a statement starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub line: usize,
    pub at: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pattern {
    Begin,
    End,
    BeginFile,
    EndFile,
    Always,
    Test(Expr),
    Range(Expr, Expr),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Num(String),
    Str(Vec<u8>),
    Regex(Vec<u8>),
    Var(String),
    Field(Box<Expr>),
    Index(Box<Expr>, Vec<Expr>),
    Call(String, Vec<Expr>),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Getline(Option<Box<Expr>>, Option<(String, Box<Expr>)>),
    Tuple(Vec<Expr>),
    /// Parentheses in the source. Only a program to print has them.
    Paren(Box<Expr>),
    /// An assignment that is a whole condition, which lint warns about when it
    /// runs. A program to print has only the assignment.
    Tested(Box<Expr>),
    /// An expression on another line than what it is a part of. Only the debugger, which
    /// follows the lines, gets a program that has them.
    At(usize, Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Located(Spot, Box<Stmt>),
    /// A return that belongs to no function, because the debugger's user wrote it.
    Refused,
    /// The end of a block, in a program to print.
    Close(usize),
    Expr(Expr),
    Print(bool, Vec<Expr>, Option<(String, Expr)>),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    Do(Vec<Stmt>, Expr),
    For(Option<Expr>, Option<Expr>, Option<Expr>, Vec<Stmt>),
    ForIn(Expr, Expr, Vec<Stmt>),
    Switch(Expr, Vec<(Option<Expr>, Vec<Stmt>)>),
    Break,
    Continue,
    Return(Option<Expr>),
    Next,
    NextFile,
    Exit(Option<Expr>),
    Delete(Expr),
}

type Parsed<T> = Result<T, String>;

/// The value of a command-line assignment, which has no line to name.
pub fn unescape(s: &[u8], cfg: &Config) -> Vec<u8> {
    // The backslash at the end stands for nothing.
    let odd = s.iter().rev().take_while(|&&b| b == b'\\').count() % 2;
    escapes(&s[..s.len() - odd], Kind::Text, cfg, |text| {
        bu_sys::eprintln!("{}: warning: {text}", cfg.name());
    })
}

/// The unknown escapes that a warning has named, of strings and of patterns.
static NAMED: [[AtomicU64; 4]; 2] = [const { [const { AtomicU64::new(0) }; 4] }; 2];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Pattern,
    /// A pattern where a character that a number names stands for itself, as
    /// --traditional has it.
    Literal,
}

fn escapes(s: &[u8], kind: Kind, cfg: &Config, warn: impl Fn(&str)) -> Vec<u8> {
    let (ere, literal) = (kind != Kind::Text, kind == Kind::Literal);
    let mut out = Vec::with_capacity(s.len());
    let mut chars = s.iter().copied().peekable();
    let kind = if ere { "regexp escape" } else { "escape" };
    while let Some(c) = chars.next() {
        if c != b'\\' {
            out.push(c);
            continue;
        }
        let Some(next) = chars.next() else {
            out.push(b'\\');
            break;
        };
        let decoded = match next {
            b'\n' => continue,
            b'a' => b'\x07',
            b'b' => b'\x08',
            b'f' => b'\x0c',
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => b'\x0b',
            b'x' if cfg.posix => next,
            b'x' | b'0'..=b'7' => {
                let (radix, mut code) = match next {
                    b'x' => (16, None),
                    _ => (8, char::from(next).to_digit(8)),
                };
                for _ in 0..2 {
                    let Some(d) = chars.peek().and_then(|x| char::from(*x).to_digit(radix)) else {
                        break;
                    };
                    chars.next();
                    code = Some(code.unwrap_or(0) * radix + d);
                }
                match code {
                    Some(v) => {
                        if literal && b"$()*+.?[\\]^{|}".contains(&(v as u8)) {
                            out.push(b'\\');
                        }
                        v as u8
                    }
                    None => {
                        warn("no hex digits in `\\x' escape sequence");
                        next
                    }
                }
            }
            b'/' if ere => next,
            b'"' | b'\\' if !ere => next,
            other => {
                let plain = !ere || matches!(other, b'8' | b'9');
                // These operators are gawk's own. Without them, the letter is only itself.
                let added = ere && b"'<>BSW`swy".contains(&other);
                let known = ere && (added || b"$()*+-.?[]^{|}\\".contains(&other));
                let lost = added && cfg.traditional;
                let bit = 1 << (other % 64);
                if (!known || lost)
                    && NAMED[usize::from(ere)][usize::from(other / 64)].fetch_or(bit, Relaxed) & bit
                        == 0
                {
                    let shown = [other];
                    let shown = shown.diagnostic();
                    warn(&if plain {
                        format!("{kind} sequence `\\{shown}' treated as plain `{shown}'")
                    } else {
                        format!("{kind} sequence `\\{shown}' is not a known regexp operator")
                    });
                }
                if !plain && !lost {
                    out.push(b'\\')
                }
                other
            }
        };
        out.push(decoded);
    }
    out
}

/// The part of a pattern that an error shows, which has the length of what
/// the escapes in it stand for.
pub(super) fn shown<'a>(s: &'a [u8], cfg: &Config) -> &'a [u8] {
    let slashes = escapes(s, Kind::Pattern, cfg, |_| {}).len();
    let kept = s.windows(2).filter(|pair| pair == br"\/").count();
    &s[..s.len().min(slashes + kept)]
}

// bu-regex uses POSIX bracket syntax. Quote escaped members as
// single collating elements so even ']' and '-' retain literal meaning.
pub(super) fn regex_pattern(s: &[u8], cfg: &Config, warn: impl Fn(&str)) -> Vec<u8> {
    let kind = if cfg.traditional && !cfg.posix {
        Kind::Literal
    } else {
        Kind::Pattern
    };
    // Both computed patterns and slash literals get one ERE escape pass.
    let s = escapes(s, kind, cfg, warn);
    let mut out = ByteString::default();
    let mut chars = s.units().peekable();
    let mut class = false;
    let mut first = false;
    while let Some(unit) = chars.next() {
        let c = unit.scalar();
        if c == Some('\\') {
            if let Some(escaped) = chars.next() {
                if class {
                    out.extend_from_slice(b"[.");
                    out.push_unit(escaped);
                    out.extend_from_slice(b".]");
                    first = false;
                } else {
                    out.push(b'\\');
                    out.push_unit(if escaped == Unit::Scalar('y') {
                        Unit::Scalar('b')
                    } else {
                        escaped
                    });
                }
                continue;
            }
        } else if class {
            if c == Some('[') && matches!(chars.peek(), Some(Unit::Scalar(':' | '.' | '='))) {
                out.push(b'[');
                let marker = chars.next().unwrap();
                out.push_unit(marker);
                for ch in chars.by_ref() {
                    out.push_unit(ch);
                    if ch == marker {
                        break;
                    }
                }
                if chars.next_if_eq(&Unit::Scalar(']')).is_some() {
                    out.push(b']')
                }
                first = false;
                continue;
            }
            if c == Some(']') && !first {
                class = false
            }
            first = first && c == Some('^');
        } else if c == Some('[') {
            class = true;
            first = true;
        }
        out.push_unit(unit);
    }
    out.0
}

fn id_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}
fn name(s: &str) -> bool {
    s.as_bytes().first().copied().is_some_and(id_start)
}
/// The part of a text that is one name, without a namespace.
pub fn word(s: &str) -> &str {
    let part = |b: &u8| id_start(*b) || b.is_ascii_digit();
    let len = if name(s) {
        s.bytes().take_while(part).count()
    } else {
        0
    };
    &s[..len]
}
/// Refuse a word of awk's own as a part of a name with a namespace. The words that
/// gawk added are free there.
fn parts(id: &str) -> Parsed<()> {
    let Some((space, id)) = id.split_once("::") else {
        return Ok(());
    };
    let (word, role) = if own_word(space) {
        (space, "a namespace")
    } else if own_word(id) {
        (id, "second component of a qualified name")
    } else {
        return Ok(());
    };
    Err(format!(
        "error: using reserved identifier `{word}' as {role} is not allowed"
    ))
}
/// Whether awk has this word or function, and not only gawk.
pub fn own_word(name: &str) -> bool {
    !NEW.contains(&name)
        && !matches!(name, "default" | "eval" | "include" | "load" | "namespace")
        && (KEYWORDS.contains(&name) || super::code::builtin(name).is_some())
}
/// Names in capitals belong to awk in every namespace.
pub fn shared(id: &str) -> bool {
    id.bytes().all(|b| b.is_ascii_uppercase())
}

/// The length of the number at the start of S. The original awk knows only
/// decimal ones, and reads 0x as 0 and a name.
fn number_len(s: &str, traditional: bool) -> usize {
    if !traditional && (s.starts_with("0x") || s.starts_with("0X")) {
        let digits = s.bytes().skip(2).take_while(u8::is_ascii_hexdigit).count();
        if digits > 0 {
            return 2 + digits;
        }
    }
    let digits = |i| s.bytes().skip(i).take_while(u8::is_ascii_digit).count();
    let mut n = digits(0);
    if s[n..].starts_with('.') {
        n += 1 + digits(n + 1)
    }
    if s[n..].starts_with(['e', 'E']) {
        let i = n + 1 + usize::from(s[n + 1..].starts_with(['+', '-']));
        let m = digits(i);
        if m > 0 {
            n = i + m
        }
    }
    n
}

// Keep the unconsumed slice at the current token. Depending on context,
// "/=" may be a single operator or the start of a regexp matching "=".
#[derive(Clone)]
struct Parser<'a> {
    lines_at: &'a [usize],
    program_name: &'a [u8],
    /// Where the part of the source that is read now ends, and how it does.
    source_len: usize,
    end: End,
    traditional: bool,
    posix: bool,
    /// Keep what only the printed source needs.
    keep: bool,
    comments: &'a RefCell<BTreeMap<usize, usize>>,
    cfg: &'a Config,
    /// One bit for each word already warned about.
    warned: u64,
    /// How many expressions in parentheses have been read.
    groups: usize,
    /// Whether a group here can be the whole list of a print statement.
    list: bool,
    /// Whether a pattern like @/x/ can stand here, as a value of its own.
    typed: bool,
    /// The names that were used as variables so far, without the parameters.
    variables: HashSet<String>,
    functions: HashSet<String>,
    /// The namespace, or nothing for awk.
    space_name: &'a str,
    /// The parameters of the function being read.
    params: Vec<String>,
    /// The loops and switches around a statement, and the loops alone.
    breaks: usize,
    loops: usize,
    /// Whether the last item of the last list began with a parenthesis.
    wrapped: bool,
    /// Where the last list ended.
    closed: usize,
    rest: &'a str,
    tok: &'a str,
    space: bool,
    depth: usize,
    action: &'static str,
    /// How many notes on the sources were said.
    said: Cell<usize>,
    /// A note that is an error.
    fault: RefCell<Option<String>>,
    /// The included file that was named last as one.
    told: Cell<usize>,
    /// What is said of each rule that has nothing in it.
    empty: Vec<String>,
    /// Each division by a constant zero, as an error to print.
    zeros: Vec<String>,
    /// For the debugger, the line of what the next expression is a part of, or 0 if that is
    /// not known.
    around: Option<usize>,
}

impl<'a> Parser<'a> {
    fn scan(&mut self, mut s: &'a str) {
        self.space = false;
        loop {
            let trimmed = s.trim_start_matches([' ', '\t', '\r', '\x0c', '\x0b']);
            self.space |= trimmed.len() != s.len();
            if let Some(next) = trimmed.strip_prefix("\\\n") {
                s = next
            } else if trimmed.starts_with('#') {
                s = &trimmed[trimmed.find('\n').unwrap_or(trimmed.len())..];
                if self.keep {
                    let place = |s: &str| self.source_len - s.len();
                    self.comments.borrow_mut().insert(place(trimmed), place(s));
                }
            } else {
                s = trimmed;
                break;
            }
        }
        self.rest = s;
        let b = s.as_bytes();
        let len = if s.is_empty() {
            0
        } else if id_start(b[0]) {
            s.bytes()
                .enumerate()
                .take_while(|&(i, x)| {
                    // A namespace stands in front of its name, as in a::b.
                    let after = |n| b.get(n).copied().is_some_and(id_start);
                    id_start(x)
                        || x.is_ascii_digit()
                        || x == b':'
                            && !self.traditional
                            && (b.get(i + 1) == Some(&b':') && after(i + 2)
                                || i > 1 && b[i - 1] == b':' && b[i - 2] != b':' && after(i + 1))
                })
                .count()
        } else if b[0].is_ascii_digit() || b[0] == b'.' && b.get(1).is_some_and(u8::is_ascii_digit)
        {
            number_len(s, self.traditional)
        } else {
            [
                "**=", "**", "==", "!=", "<=", ">=", "++", "--", "&&", "||", "!~", "+=", "-=",
                "*=", "/=", "%=", "^=", ">>", "|&",
            ]
            .into_iter()
            .find(|&op| {
                // A mode without an operator reads its characters one by one.
                let lost =
                    self.traditional && op == "|&" || self.posix && matches!(op, "**" | "**=");
                s.starts_with(op) && !lost
            })
            .map_or_else(|| s.chars().next().unwrap().len_utf8(), str::len)
        };
        self.tok = &s[..len];
    }

    fn literal(&mut self, ere: bool) -> Parsed<Vec<u8>> {
        let body = &self.rest[1..];
        let mut escaped = false;
        let mut class = false;
        let mut first = false;
        let mut named = false;
        for (i, c) in body.char_indices() {
            if escaped {
                escaped = false;
                first = false;
                if c == 'x' && self.first(HEX) {
                    self.remark("POSIX does not allow `\\x' escapes")?;
                } else if c == '\n' && !ere {
                    self.remark("backslash string continuation is not portable")?;
                }
                continue;
            }
            if c == '\n' {
                break;
            }
            if c == '\\' {
                escaped = true;
                continue;
            }
            if class {
                if body[i..].starts_with("[:") {
                    named = true
                }
                if c == ']' && !first {
                    if named {
                        named = false
                    } else {
                        class = false
                    }
                }
                first = first && c == '^';
            } else if ere && c == '[' {
                class = true;
                first = true
            } else if c == if ere { '/' } else { '"' } {
                self.scan(&body[i + 1..]);
                let line = self
                    .lines_at
                    .partition_point(|&start| start <= self.source_len - body.len());
                let text = raw(&body[..i]);
                let kind = if ere { Kind::Pattern } else { Kind::Text };
                let plain = escapes(&text, kind, self.cfg, |text| {
                    let (name, place) = (self.program_name.diagnostic(), self.cfg.place(line));
                    bu_sys::eprintln!("{name}: {place}: warning: {text}");
                });
                // Without these, nothing can be wrong. An escape may stand
                // for one of the others. Under --posix, a repetition can be wrong too.
                let suspects = if self.cfg.posix {
                    &b"([{\\*+?"[..]
                } else {
                    b"([{\\"
                };
                if ere && text.iter().any(|b| suspects.contains(b)) {
                    let checked = super::pattern::Pattern::build(&text, self.cfg, false, |_| {});
                    if let Err(e) = checked {
                        return Err(format!("error: {e}"));
                    }
                }
                return Ok(if ere { text } else { plain });
            }
        }
        Err(if ere {
            "unterminated regexp"
        } else {
            "unterminated string"
        }
        .into())
    }

    fn pop(&mut self) -> &'a str {
        let t = self.tok;
        self.scan(&self.rest[t.len()..]);
        t
    }
    fn eat(&mut self, t: &str) -> bool {
        if self.tok == t {
            self.pop();
            true
        } else {
            false
        }
    }
    fn need(&mut self, t: &str) -> Parsed<()> {
        if self.eat(t) {
            Ok(())
        } else {
            Err(format!("expected '{t}'"))
        }
    }
    fn ident(&mut self) -> Parsed<String> {
        if name(self.tok) {
            let id = self.pop();
            parts(id)?;
            Ok(self.qualified(id))
        } else {
            Err("expected identifier".into())
        }
    }
    /// The name of a variable. A parameter has no namespace.
    fn variable(&self, id: &str) -> String {
        if self.params.iter().any(|p| p == id) {
            id.into()
        } else {
            self.qualified(id)
        }
    }
    /// The full name of a function, or of a variable that is not local.
    fn qualified(&self, id: &str) -> String {
        if let Some(id) = id.strip_prefix("awk::") {
            return id.into();
        }
        if self.space_name.is_empty() || id.contains("::") || shared(id) {
            id.into()
        } else {
            format!("{}::{id}", self.space_name)
        }
    }
    /// Whether ID, which has no namespace, is the program's own name although
    /// gawk added a function with this name to awk. It is in a namespace other
    /// than awk, where such a function needs awk::, and as a parameter.
    fn own(&self, id: &str) -> bool {
        let free = !self.space_name.is_empty() || self.is_parameter(id);
        free && NEW.contains(&id) && modules::BUILTINS.contains(&id)
    }
    /// Whether ID is a function that we have, and not a name of the program's.
    fn builtin(&self, id: &str) -> bool {
        let plain = id.strip_prefix("awk::").unwrap_or(id);
        modules::BUILTINS.contains(&plain)
            && !(self.traditional && NEW.contains(&plain))
            && !(plain == id && self.own(id))
    }
    fn is_parameter(&self, id: &str) -> bool {
        self.params.iter().any(|p| p == id)
    }
    /// Whether ID, a word that gawk added to awk, is a name like any other here: with
    /// --traditional, and where it is a parameter.
    fn free(&self, id: &str) -> bool {
        self.traditional || self.is_parameter(id)
    }
    /// Remember that ID is a variable. One that is a function already is found later.
    fn note_variable(&mut self, id: &str) {
        let local = self.is_parameter(id) || self.functions.contains(id);
        if !local && !self.variables.contains(id) {
            self.variables.insert(id.to_owned());
        }
    }
    /// Whether ID was a variable before, which a function cannot be then.
    fn taken(&self, id: &str) -> bool {
        self.variables.contains(id)
            || super::code::SPECIAL.contains(&id) && !(self.traditional && id == "PROCINFO")
            || !self.traditional && matches!(id, "SYMTAB" | "FUNCTAB")
    }
    /// Report a word or an operator that lint was asked to look for.
    fn note(&mut self, word: &str) -> Parsed<()> {
        let power = matches!(word, "**" | "**=");
        let (lists, text): (&[&str], _) = match self.cfg.lint {
            Lint::Off => return Ok(()),
            Lint::NoExtensions if !power => return Ok(()),
            Lint::Old => (&OLD, "not supported in old awk"),
            _ => (&NEW, "a gawk extension"),
        };
        let Some(i) = lists.iter().position(|&w| w == word) else {
            return Ok(());
        };
        // It says nothing of this one.
        if self.warned & 1 << i != 0 || word == "|&" {
            return Ok(());
        }
        self.warned |= 1 << i;
        if power && self.cfg.lint != Lint::Old {
            return self.warn(&format!("POSIX does not allow operator `{word}'"));
        }
        let operator = if name(word) { "" } else { "operator " };
        self.warn(&format!("{operator}`{word}' is {text}"))
    }
    /// Warn about something that every kind of lint but that for old awk looks for.
    fn remark(&self, text: &str) -> Parsed<()> {
        // The program is read again for its profile.
        let off = matches!(self.cfg.lint, Lint::Off | Lint::Old);
        if off || self.keep && self.cfg.profile.is_some() {
            return Ok(());
        }
        self.warn(text)
    }
    /// Say what --lint has to say of the sources up to here.
    fn sources_noted(&self) -> Parsed<()> {
        let off = matches!(self.cfg.lint, Lint::Off | Lint::Old);
        if off || self.keep && self.cfg.profile.is_some() {
            return Ok(());
        }
        while let Some(note) = self.cfg.notes.get(self.said.get()) {
            if note.at > self.at() {
                break;
            }
            self.said.set(self.said.get() + 1);
            if note.extension && self.cfg.lint == Lint::NoExtensions {
                continue;
            }
            let place = note.place.iter().map(|at| format!("{at}: "));
            let place: String = place.collect();
            let text = &note.text;
            if self.cfg.lint == Lint::Fatal {
                *self.fault.borrow_mut() = Some(format!("{place}fatal: {text}"));
                return Err(String::new());
            }
            bu_sys::eprintln!("{}: {place}warning: {text}", self.program_name.diagnostic());
        }
        Ok(())
    }
    /// The lines that say what includes the file that LINE is in, if something on the way was
    /// not said yet.
    fn included(&self, line: usize) -> String {
        let mut file = self
            .cfg
            .lines
            .get(line.wrapping_sub(1))
            .map_or(0, |at| at.0);
        let mut out = String::new();
        if self.told.replace(file) == file {
            return out;
        }
        let name = self.program_name.diagnostic();
        while let Some(&Some((from, line))) = self.cfg.included.get(file) {
            let start = match &out[..] {
                "" => "In file included".to_owned(),
                _ => {
                    out.push_str(&format!(",\n{name}: "));
                    " ".repeat(16)
                }
            };
            out.push_str(&format!("{start} from {}:{line}", self.cfg.files[from]));
            file = from;
        }
        if !out.is_empty() {
            out.push_str(&format!(":\n{name}: "));
        }
        out
    }
    /// Whether the thing BIT stands for has not been warned about, which it is then.
    fn first(&mut self, bit: u64) -> bool {
        let first = self.warned & bit == 0;
        self.warned |= bit;
        first
    }
    /// Warn that only gawk has WHAT.
    fn extension(&self, what: &str) -> Parsed<()> {
        if self.cfg.lint == Lint::NoExtensions {
            return Ok(());
        }
        self.remark(&format!("{what} a gawk extension"))
    }
    /// Warn about what --lint finds in a call of the function ID of the language.
    fn call_noted(&mut self, id: &str, args: &[Expr]) -> Parsed<()> {
        match (id, args) {
            ("sub" | "gsub", [_, _, target]) if constant(target) => self.remark(&format!(
                "{id}: string literal as last argument of substitute has no effect"
            )),
            ("match", [_, _, _]) if self.first(MATCH) => self.extension("match: third argument is"),
            ("close", [_, _]) if self.first(CLOSE) => self.extension("close: second argument is"),
            _ => Ok(()),
        }
    }
    /// Warn that a pattern among ARGS is matched with the record at once.
    fn truth_values(&self, args: &[Expr]) {
        // The program is read again for its profile.
        if self.keep && self.cfg.profile.is_some() {
            return;
        }
        let place = self.cfg.place(self.spot().line);
        for (i, _) in args
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e, Expr::Regex(_)))
        {
            bu_sys::eprintln!(
                "{}: {place}: warning: regexp constant for parameter #{} yields boolean value",
                self.program_name.diagnostic(),
                i + 1
            );
        }
    }
    fn warn(&self, text: &str) -> Parsed<()> {
        self.sources_noted()?;
        if self.cfg.lint == Lint::Fatal {
            return Err(format!("fatal: {text}"));
        }
        let line = self.spot().line;
        let place = self.cfg.place(line);
        bu_sys::eprintln!(
            "{}: {}{place}: warning: {text}",
            self.program_name.diagnostic(),
            self.included(line)
        );
        Ok(())
    }
    fn lines(&mut self) {
        while self.eat("\n") {}
    }
    fn separators(&mut self) {
        while self.eat(";") || self.eat("\n") {}
    }
    /// Skip newlines, and the one semicolon that can end a rule.
    fn between_rules(&mut self, mut ended: bool) -> Parsed<()> {
        loop {
            if self.tok == ";" && !std::mem::take(&mut ended) {
                self.eat(";");
                self.lines();
                let source = &self.cfg.source[..self.source_len];
                let read = source[..self.at()].matches('\n').count();
                let last = self.tok.is_empty() && source.ends_with('\n');
                let line = 1 + read - usize::from(last);
                // The rest is looked at before the program is refused.
                self.empty
                    .push(format!("{}: {EMPTY}", self.cfg.place(line)));
                continue;
            }
            if !self.eat(";") && !self.eat("\n") {
                return Ok(());
            }
        }
    }
    fn end(&self) -> bool {
        matches!(self.tok, ";" | "\n" | "}" | "")
    }

    fn expr_list(&mut self, close: &str, typed: bool) -> Parsed<Vec<Expr>> {
        let mut items = Vec::new();
        self.closed = self.at();
        if !self.eat(close) {
            loop {
                self.typed = typed;
                let wrapped = self.tok == "(";
                items.push(self.expr()?);
                self.wrapped = wrapped;
                self.closed = self.at();
                if self.eat(close) {
                    break;
                }
                self.need(",")?;
                self.lines();
            }
        }
        Ok(items)
    }

    fn getline(&mut self, pipe: Option<(String, Box<Expr>)>) -> Parsed<Expr> {
        let target = if self.tok == "$" || name(self.tok) {
            let value = self.expression(15, false)?;
            if !lvalue(&value) {
                return Err("invalid getline target".into());
            }
            Some(Box::new(value))
        } else {
            None
        };
        let redir = if pipe.is_none() && self.eat("<") {
            Some(("<".into(), Box::new(self.expression(10, false)?)))
        } else {
            pipe
        };
        if redir.is_none() && self.action == "END" {
            self.remark("non-redirected `getline' undefined inside END action")?;
        }
        Ok(Expr::Getline(target, redir))
    }

    /// The name of an array, or an element that is one.
    fn array(&mut self) -> Parsed<Expr> {
        let called = self.rest[self.tok.len()..].starts_with('(');
        if !name(self.tok) || called || self.builtin(self.tok) {
            return Err("syntax error".into());
        }
        self.expression(15, false)
    }
    /// What follows KEY in a test like (1, 2) in a.
    fn member(&mut self, key: Expr) -> Parsed<Expr> {
        self.pop();
        if self.cfg.lint == Lint::Old {
            self.warn("old awk does not support the keyword `in' except after `for'")?;
            if matches!(key, Expr::Tuple(_)) {
                self.warn("old awk does not support multidimensional arrays")?;
            }
        }
        let array = Box::new(self.array()?);
        Ok(Expr::Binary("in".into(), Box::new(key), array))
    }

    fn atom(&mut self, printing: bool) -> Parsed<Expr> {
        match self.tok {
            "\"" => Ok(Expr::Str(self.literal(false)?)),
            "/" | "/=" => {
                if self.rest.starts_with("//") {
                    self.remark("regexp constant `//' looks like a C++ comment, but is not")?;
                }
                Ok(Expr::Regex(self.literal(true)?))
            }
            "(" => {
                self.pop();
                if self.tok == ")" {
                    return Err("syntax error".into());
                }
                let whole = std::mem::take(&mut self.list);
                let mut args = self.expr_list(")", false)?;
                self.groups += usize::from(args.len() == 1);
                match args.len() {
                    1 if self.keep => Ok(Expr::Paren(Box::new(args.remove(0)))),
                    1 => Ok(args.remove(0)),
                    // More than one is a subscript, or all that print writes.
                    _ if self.tok == "in" => self.member(Expr::Tuple(args)),
                    _ if whole && (self.end() || redirect(self.tok)) => Ok(Expr::Tuple(args)),
                    _ => Err("syntax error".into()),
                }
            }
            "$" => {
                self.pop();
                Ok(Expr::Field(Box::new(self.expression(15, printing)?)))
            }
            "-" | "+" | "!" | "++" | "--" => {
                let op = self.pop();
                let modify = op.len() == 2;
                if modify && self.tok != "$" && !name(self.tok) {
                    return Err("syntax error".into());
                }
                let x = self.expression(if modify { 14 } else { 12 }, printing)?;
                if modify && !lvalue(&x) {
                    return Err("invalid increment target".into());
                }
                Ok(Expr::Unary(op.into(), Box::new(x)))
            }
            "getline" => {
                self.note("getline")?;
                self.pop();
                self.getline(None)
            }
            // An indirect call: the variable holds the function's name.
            "@" if !self.rest[1..].starts_with('/') => {
                self.pop();
                if !name(self.tok) || !self.rest[self.tok.len()..].starts_with('(') {
                    return Err("syntax error".into());
                }
                let id = self.pop();
                let id = self.variable(id);
                self.note_variable(&id);
                self.pop();
                let args = self.expr_list(")", true)?;
                if self.traditional {
                    return Err("indirect function calls are a gawk extension".into());
                }
                if self.first(INDIRECT) {
                    self.extension("indirect function calls are")?;
                }
                self.truth_values(&args);
                Ok(Expr::Call(format!("@{id}"), args))
            }
            "@" => {
                self.pop();
                let pattern = self.literal(true).map_err(|err| {
                    if !err.starts_with("error: ") {
                        return err;
                    }
                    let line = self
                        .lines_at
                        .partition_point(|&start| start <= self.source_len - self.rest.len());
                    let (name, place) = (self.program_name.diagnostic(), self.cfg.place(line));
                    format!("{err}\n{name}: {place}: fatal: could not make typed regex")
                });
                let pattern = Expr::Regex(pattern?);
                Ok(Expr::Unary("@".into(), Box::new(pattern)))
            }
            "BEGINFILE" | "ENDFILE" if !self.free(self.tok) => {
                self.note(self.tok)?;
                Err("syntax error".into())
            }
            "func" if !self.posix => Err("syntax error".into()),
            "switch" | "case" | "default" if !self.free(self.tok) => Err("syntax error".into()),
            "BEGIN" | "END" | "function" | "in" | "if" | "else" | "while" | "for" | "do"
            | "break" | "continue" | "next" | "nextfile" | "exit" | "return" | "delete"
            | "print" | "printf" => Err("syntax error".into()),
            s if name(s) => {
                // Only a quote right after it makes this a mark.
                let mark = !self.traditional && s == "_" && self.rest[1..].starts_with('"');
                self.pop();
                if mark {
                    return Ok(Expr::Call(
                        MARK.into(),
                        vec![Expr::Str(self.literal(false)?)],
                    ));
                }
                parts(s)?;
                let full = s;
                let s = s.strip_prefix("awk::").unwrap_or(s);
                let builtin = self.builtin(full);
                if builtin {
                    self.note(s)?;
                }
                if (builtin || !self.space) && self.eat("(") {
                    let id = self.variable(full);
                    let refused =
                        format!("error: attempt to use non-function `{id}' in function call");
                    if !builtin && (self.is_parameter(full) || self.taken(&id)) {
                        return Err(refused);
                    }
                    let args = self.expr_list(")", true)?;
                    // It can be a variable among its own arguments.
                    if !builtin && self.taken(&id) {
                        return Err(refused);
                    }
                    if matches!(s, "and" | "or" | "xor") && builtin && args.len() < 2 {
                        return Err(format!("fatal: {s}: called with less than two arguments"));
                    }
                    if builtin && !super::builtins::arity(s).contains(&args.len()) {
                        return Err(format!(
                            "{} is invalid as number of arguments for {s}",
                            args.len()
                        ));
                    }
                    if builtin && self.traditional {
                        let extra = match (s, args.len()) {
                            ("match", 3) => "third",
                            ("close", 2) => "second",
                            _ => "",
                        };
                        if !extra.is_empty() {
                            return Err(format!("{s}: {extra} argument is a gawk extension"));
                        }
                    }
                    if builtin {
                        if let ("sub" | "gsub", [_, _, target]) = (s, args.as_slice()) {
                            // Parentheses make a value of a variable, and keep has them.
                            if self.wrapped || !lvalue(target) && !constant(target) {
                                return Err(format!("{s} {UNCHANGEABLE}"));
                            }
                        }
                        self.call_noted(s, &args)?;
                    } else {
                        self.truth_values(&args);
                    }
                    Ok(Expr::Call(if builtin { s.into() } else { id }, args))
                } else if s == "length" {
                    if self.first(LENGTH) {
                        self.remark("call of `length' without parentheses is not portable")?;
                    }
                    Ok(Expr::Call(s.into(), Vec::new()))
                } else if builtin {
                    Err("syntax error".into())
                } else {
                    let id = self.variable(full);
                    self.note_variable(&id);
                    Ok(Expr::Var(id))
                }
            }
            s if s.starts_with(|c: char| c.is_ascii_digit())
                || s.starts_with('.') && s.len() > 1 =>
            {
                self.pop();
                if self.keep {
                    return Ok(Expr::Num(s.to_owned()));
                }
                let decimal = |digits: &[u8], bits: usize| {
                    syntax(&bu_num::Natural::from_based(digits, bits).to_decimal())
                };
                let number = if s.starts_with("0x") || s.starts_with("0X") {
                    let digits = &s.as_bytes()[2..];
                    if digits.is_empty() || !digits.iter().all(u8::is_ascii_hexdigit) {
                        return Err("invalid hexadecimal constant".into());
                    }
                    self.remark(&format!("numeric constant `{s}' treated as hexadecimal"))?;
                    decimal(digits, 4)
                } else if s.starts_with('0')
                    && s.len() > 1
                    && !self.traditional
                    && s.bytes().all(|x| matches!(x, b'0'..=b'7'))
                {
                    self.remark(&format!("numeric constant `{s}' treated as octal"))?;
                    decimal(s.as_bytes(), 3)
                } else {
                    s.to_owned()
                };
                Ok(Expr::Num(number))
            }
            _ => Err("syntax error".into()),
        }
    }
    fn expr(&mut self) -> Parsed<Expr> {
        self.expression(1, false)
    }

    fn expression(&mut self, min: u8, printing: bool) -> Parsed<Expr> {
        if self.around.is_none() {
            return self.operation(min, printing).map(|found| found.0);
        }
        let around = self.around;
        let (e, line) = self.operation(min, printing)?;
        self.around = around;
        Ok(self.placed(e, line, around))
    }
    /// The line of the token, if the debugger is to know it.
    fn here(&mut self) -> usize {
        if self.around.is_none() {
            return 0;
        }
        let line = self.spot().line;
        self.around = Some(line);
        line
    }
    /// E, which is on LINE, as a part of what is on the line AROUND.
    fn placed(&self, e: Expr, line: usize, around: Option<usize>) -> Expr {
        // Patterns and lists are read by what is around them.
        let whole = matches!(e, Expr::Regex(_) | Expr::Tuple(_))
            || matches!(&e, Expr::Unary(op, _) if op == "@");
        if whole || around.is_none_or(|around| around == line) {
            return e;
        }
        Expr::At(line, Box::new(e))
    }

    /// Read an expression. Its line is that of the operator that comes last.
    fn operation(&mut self, min: u8, printing: bool) -> Parsed<(Expr, usize)> {
        self.enter()?;
        let mut line = self.here();
        let mut grouped = self.tok == "(";
        let typed = std::mem::take(&mut self.typed);
        if self.tok == "@" && self.rest[1..].starts_with('/') {
            if !typed {
                return Err("syntax error".into());
            }
            self.depth -= 1;
            return Ok((self.atom(printing)?, line));
        }
        let mut left = self.atom(printing)?;
        // Left-associative chains create nested evaluation and drop frames
        // without recursively calling the parser.
        let mut chain = 0;
        // The power of the operator that made the left side, if that can only be a part
        // of what binds less.
        let mut last = u8::MAX;
        loop {
            let op = self.tok;
            if printing && redirect(op) {
                break;
            }
            let power = match op {
                "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "^=" | "**=" => 1,
                "?" => 2,
                "||" => 3,
                "&&" => 4,
                "in" => 5,
                "~" | "!~" => 6,
                "==" | "!=" | "<" | ">" | "<=" | ">=" => 7,
                "|" | "|&" => 8,
                "+" | "-" => 10,
                "*" | "/" | "%" => 11,
                "^" | "**" => 13,
                // After a value, these belong to what follows.
                "++" | "--" if grouped || !lvalue(&left) => 9,
                "++" | "--" => 14,
                "[" => 16,
                "case" | "default" | "switch" if !self.free(op) => break,
                "else" | "while" | "break" | "continue" | "print" | "printf" | "return"
                | "exit" | "next" | "nextfile" | "delete" | "if" | "for" | "do" => break,
                "\"" | "$" | "(" | "!" | "@" => 9,
                s if name(s) || s.starts_with(|c: char| c.is_ascii_digit() || c == '.') => 9,
                _ => break,
            };
            if power < min {
                break;
            }
            // No comparison is compared again without parentheses.
            if last < 8 && (power > 7 || power == 7 && last == 7) {
                return Err("syntax error".into());
            }
            chain += 1;
            if chain > 1024 {
                return Err("expression too long".into());
            }
            if matches!(power, 1 | 16) && (grouped || !lvalue(&left)) {
                return Err("syntax error".into());
            }
            grouped = false;
            last = if matches!(op, "?" | "|" | "|&") || power > 8 {
                u8::MAX
            } else {
                power
            };
            // The operands were joined, or are the name of an array or a variable, on the line
            // of the left one.
            if !matches!(power, 1 | 9 | 14 | 16) && self.around.is_some() {
                let operator = self.here();
                left = self.placed(left, line, Some(operator));
                line = operator;
            } else if power == 1 {
                line = self.here();
            }
            if op == "in" {
                left = self.member(left)?;
                continue;
            }
            if power != 9 {
                self.note(op)?;
                self.pop();
            }
            left = match op {
                "[" => {
                    if self.traditional && matches!(left, Expr::Index(..)) {
                        return Err("fatal: multidimensional arrays are a gawk extension".into());
                    }
                    if self.tok == "]" {
                        return Err("syntax error".into());
                    }
                    let keys = self.expr_list("]", false)?;
                    if matches!(left, Expr::Index(..)) {
                        self.extension("multidimensional arrays are")?;
                    }
                    Expr::Index(Box::new(left), keys)
                }
                "++" | "--" if power == 14 => Expr::Unary(format!("post{op}"), Box::new(left)),
                "?" => {
                    if !self.posix {
                        self.lines();
                    }
                    let yes = self.expression(1, printing)?;
                    self.need(":")?;
                    if !self.posix {
                        self.lines();
                    }
                    let no = self.expression(1, printing)?;
                    Expr::Ternary(Box::new(left), Box::new(yes), Box::new(no))
                }
                "|" | "|&" => {
                    self.need("getline")?;
                    self.getline(Some((op.into(), Box::new(left))))?
                }
                _ => {
                    if matches!(op, "&&" | "||") {
                        self.lines()
                    }
                    let grouped = self.tok == "(";
                    self.typed = matches!(op, "=" | "~" | "!~");
                    let mut right = self.expression(
                        if matches!(power, 1 | 13) {
                            power
                        } else {
                            power + 1
                        },
                        printing,
                    )?;
                    if matches!(right.bare(), Expr::Regex(_)) && !grouped {
                        let what = match power {
                            1 => "assignment",
                            7 => "comparison",
                            _ => "",
                        };
                        if !what.is_empty() {
                            self.remark(&format!("regular expression on right of {what}"))?;
                        }
                    }
                    // Parentheses leave this to the run, which may never come here.
                    if matches!(op, "/" | "%") && !grouped && zero(&right, self.cfg.big) {
                        let which = if op == "%" { " in `%'" } else { "" };
                        let place = self.cfg.place(self.spot().line);
                        self.zeros
                            .push(format!("{place}: error: division by zero attempted{which}"));
                    }
                    // As in x && y = 1, where only y can be assigned to.
                    let assigned = matches!(
                        self.tok,
                        "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "^=" | "**="
                    );
                    if matches!(power, 3 | 4 | 6 | 7) && assigned && !grouped && lvalue(&right) {
                        right = self.assignment(right, printing)?;
                        if matches!(op, "&&" | "||") {
                            right = self.truth(right);
                        }
                    }
                    let op = match op {
                        "**" => "^",
                        "**=" => "^=",
                        _ if power == 9 => " ",
                        _ => op,
                    };
                    Expr::Binary(op.into(), Box::new(left), Box::new(right))
                }
            }
        }
        self.depth -= 1;
        Ok((left, line))
    }
    /// Assign to TO, which is the right side of a comparison or a condition.
    fn assignment(&mut self, to: Expr, printing: bool) -> Parsed<Expr> {
        self.note(self.tok)?;
        let op = match self.pop() {
            "**=" => "^=",
            op => op,
        };
        self.typed = op == "=";
        let value = self.expression(1, printing)?;
        if matches!(value, Expr::Regex(_)) {
            self.remark("regular expression on right of assignment")?;
        }
        let e = Expr::Binary(op.into(), Box::new(to), Box::new(value));
        Ok(if self.keep {
            Expr::Paren(Box::new(e))
        } else {
            e
        })
    }
    fn enter(&mut self) -> Parsed<()> {
        if self.depth >= 128 {
            return Err("too much nesting".into());
        }
        self.depth += 1;
        Ok(())
    }

    fn block(&mut self) -> Parsed<Vec<Stmt>> {
        self.need("{")?;
        let mut out = Vec::new();
        self.separators();
        while self.tok != "}" {
            if self.tok.is_empty() {
                return Err(END.into());
            }
            out.extend(self.statement()?);
            self.separators();
        }
        if self.keep {
            out.push(Stmt::Close(self.at()));
        }
        self.pop();
        Ok(out)
    }
    /// The offset of the current token.
    fn at(&self) -> usize {
        self.source_len - self.rest.len()
    }
    fn spot(&self) -> Spot {
        let at = self.at();
        let line = self.lines_at.partition_point(|&start| start <= at);
        Spot { line, at }
    }
    /// The text of a constant that a case can name. Two cases are the same if
    /// their texts are. A whole number has all of its digits then, and another one
    /// at most six.
    fn constant(&self, e: &Expr) -> Option<Vec<u8>> {
        let (sign, digits) = match e {
            Expr::Str(s) => return Some(s.clone()),
            Expr::Num(s) => (1., s),
            Expr::Unary(op, e) => match (op.as_str(), &**e) {
                ("-", Expr::Num(s)) => (-1., s),
                ("+", Expr::Num(s)) => (1., s),
                _ => return None,
            },
            _ => return None,
        };
        let n = sign * digits.parse::<f64>().ok()?;
        let mut text = Vec::new();
        if n.fract() == 0. || n.is_infinite() {
            // With -M, a number without an exponent keeps the digits that a double
            // cannot hold.
            let (whole, rest) = digits.split_once('.').unwrap_or((digits, ""));
            let exact =
                whole.bytes().all(|b| b.is_ascii_digit()) && rest.bytes().all(|b| b == b'0');
            if self.cfg.big && value::whole(n).is_none() && exact {
                text.extend_from_slice(if sign < 0. { b"-" } else { b"" });
                text.extend_from_slice(whole.trim_start_matches('0').as_bytes());
            } else {
                text.extend_from_slice(value::number(n).as_ref());
            }
            return Some(text);
        }
        value::float(&mut text, n, b'g', 6);
        Some(text)
    }
    fn condition(&mut self) -> Parsed<Expr> {
        self.need("(")?;
        let e = self.expr()?;
        self.need(")")?;
        Ok(e)
    }
    /// The condition of an if or a loop.
    fn tested(&mut self) -> Parsed<Expr> {
        let grouped = self.tok == "(";
        let e = self.expr()?;
        Ok(if grouped { e } else { self.truth(e) })
    }
    /// E, whose truth is asked for, which --lint has something to say of.
    fn truth(&self, e: Expr) -> Expr {
        let assigns = matches!(&e, Expr::Binary(op, to, _)
            if op == "=" && matches!(**to, Expr::Var(_) | Expr::Field(_)));
        if assigns && !self.keep {
            Expr::Tested(Box::new(e))
        } else {
            e
        }
    }
    fn test(&mut self) -> Parsed<Expr> {
        self.need("(")?;
        let e = self.tested()?;
        self.need(")")?;
        Ok(e)
    }
    fn statement(&mut self) -> Parsed<Vec<Stmt>> {
        self.enter()?;
        self.lines();
        self.here();
        let result = match self.tok {
            "{" => self.block()?,
            ";" => {
                self.pop();
                Vec::new()
            }
            _ => {
                let spot = self.spot();
                let stmt = self.single()?;
                if self.lines_at.is_empty() {
                    vec![stmt]
                } else {
                    vec![Stmt::Located(spot, Box::new(stmt))]
                }
            }
        };
        self.depth -= 1;
        Ok(result)
    }
    /// The body of a loop, or an arm of a switch.
    fn body(&mut self) -> Parsed<Vec<Stmt>> {
        self.breaks += 1;
        self.loops += 1;
        let body = self.branch();
        self.breaks -= 1;
        self.loops -= 1;
        body
    }
    /// A statement that belongs to another one.
    fn branch(&mut self) -> Parsed<Vec<Stmt>> {
        self.lines();
        let braces = self.tok == "{";
        let mut body = self.statement()?;
        if self.keep && !braces {
            body.push(Stmt::Close(self.at()));
        }
        Ok(body)
    }
    fn single(&mut self) -> Parsed<Stmt> {
        if matches!(self.tok, "do" | "delete" | "return" | "nextfile") {
            self.note(self.tok)?;
        }
        match self.tok {
            "if" => {
                let mut arms = Vec::new();
                let mut no = loop {
                    let spot = self.spot();
                    self.here();
                    self.pop();
                    let test = self.test()?;
                    let mut yes = self.branch()?;
                    self.lines();
                    if self.keep && self.tok == "else" {
                        yes.push(Stmt::Close(self.at()));
                    }
                    arms.push((spot, test, yes));
                    if !self.eat("else") {
                        break Vec::new();
                    }
                    self.lines();
                    if self.tok != "if" {
                        break self.branch()?;
                    }
                    if arms.len() >= 512 {
                        return Err("too much nesting".into());
                    }
                };
                while let Some((spot, test, yes)) = arms.pop() {
                    let branch = Stmt::If(test, yes, no);
                    if arms.is_empty() {
                        return Ok(branch);
                    }
                    no = vec![Stmt::Located(spot, Box::new(branch))];
                }
                unreachable!()
            }
            "while" => {
                self.pop();
                return Ok(Stmt::While(self.test()?, self.body()?));
            }
            "for" => {
                self.pop();
                self.need("(")?;
                let mut ahead = self.clone();
                let word = ahead.pop();
                if name(word) && word != "getline" && ahead.tok == "in" {
                    let key = self.expression(15, false)?;
                    self.pop();
                    let array = self.array()?;
                    self.need(")")?;
                    return Ok(Stmt::ForIn(key, array, self.body()?));
                }
                let init = self.before(";")?;
                self.need(";")?;
                let test = match self.tok {
                    ";" => None,
                    _ => Some(self.tested()?),
                };
                self.need(";")?;
                let step = self.before(")")?;
                self.need(")")?;
                return Ok(Stmt::For(init, test, step, self.body()?));
            }
            "switch" if !self.free("switch") => {
                self.note("switch")?;
                self.pop();
                let x = self.condition()?;
                self.lines();
                self.need("{")?;
                self.separators();
                let mut arms = Vec::new();
                let (first, mut seen, mut twice) = (self.rest, HashSet::new(), None);
                while !self.eat("}") {
                    let label = if self.eat("default") {
                        if self.first(DEFAULT) {
                            self.extension("`default' is")?;
                        }
                        if !seen.insert(None) {
                            twice.get_or_insert("`default' detected in switch body".into());
                        }
                        None
                    } else {
                        self.note("case")?;
                        let line = self.here();
                        self.need("case")?;
                        let label = self.label()?;
                        let label = match self.around {
                            Some(_) => Expr::At(line, Box::new(label)),
                            None => label,
                        };
                        if let Some(value) = self.constant(label.bare()) {
                            if !seen.insert(Some(value.clone())) {
                                let value = value.as_slice().diagnostic();
                                twice.get_or_insert(format!("case values in switch body: {value}"));
                            }
                        }
                        Some(label)
                    };
                    self.need(":")?;
                    self.separators();
                    let mut arm = Vec::new();
                    self.breaks += 1;
                    while !matches!(self.tok, "}" | "case" | "default") {
                        arm.extend(self.statement()?);
                        self.separators()
                    }
                    self.breaks -= 1;
                    if self.keep {
                        arm.push(Stmt::Close(self.at()));
                    }
                    arms.push((label, arm));
                }
                if let Some(what) = twice {
                    // The place is that of the first case.
                    self.rest = first;
                    return Err(format!("error: duplicate {what}"));
                }
                return Ok(Stmt::Switch(x, arms));
            }
            _ => {}
        }
        let stmt = match self.tok {
            "do" => {
                self.pop();
                let body = self.body()?;
                self.lines();
                // The body ends on another line.
                self.around = self.around.map(|_| 0);
                self.need("while")?;
                // Nothing has to separate this from the next statement.
                return Ok(Stmt::Do(body, self.test()?));
            }
            "print" | "printf" => {
                let formatted = self.pop() == "printf";
                let mut args = Vec::new();
                if !self.end() && !redirect(self.tok) {
                    self.list = self.tok == "(";
                    loop {
                        match self.expression(1, true)? {
                            Expr::Tuple(items) => args.extend(items),
                            x => args.push(x),
                        }
                        if !self.eat(",") {
                            break;
                        }
                        self.lines();
                    }
                }

                let redir = if redirect(self.tok) {
                    let op = self.pop();
                    let groups = self.groups;
                    let to = self.expression(8, false)?;
                    let joined = matches!(&to, Expr::Binary(op, ..) if op == " ");
                    if op == ">" && joined && self.groups == groups && !constant(&to) {
                        self.remark("concatenation as I/O `>' redirection target is ambiguous")?;
                    }
                    Some((op.into(), to))
                } else {
                    None
                };
                let apart = matches!(self.action, "BEGIN" | "END");
                if apart && !formatted && args.is_empty() && self.first(PLAIN) {
                    self.remark(
                        "plain `print' in BEGIN or END rule should probably be `print \"\"'",
                    )?;
                }
                Stmt::Print(formatted, args, redir)
            }
            "return" | "exit" => {
                let returning = self.tok == "return";
                if returning && self.action != "function" {
                    return Err("\x60return' used outside function context".into());
                }
                self.pop();
                self.typed = returning;
                let e = if self.end() { None } else { Some(self.expr()?) };
                if returning {
                    Stmt::Return(e)
                } else {
                    Stmt::Exit(e)
                }
            }
            "delete" => {
                self.pop();
                if !self.eat("(") {
                    Stmt::Delete(self.array()?)
                } else if name(self.tok) {
                    let whole = self.expression(17, false)?;
                    self.need(")")?;
                    Stmt::Delete(whole)
                } else {
                    return Err("syntax error".into());
                }
            }
            "next" => {
                self.pop();
                if !matches!(self.action, "" | "function") {
                    return Err(format!("error: \x60next' used in {} action", self.action));
                }
                Stmt::Next
            }
            "nextfile" => {
                self.pop();
                if matches!(self.action, "BEGIN" | "END" | "ENDFILE") {
                    return Err(format!(
                        "error: \x60nextfile' used in {} action",
                        self.action
                    ));
                }
                Stmt::NextFile
            }
            "break" => {
                if self.breaks == 0 {
                    return Err("error: `break' is not allowed outside a loop or switch".into());
                }
                self.pop();
                Stmt::Break
            }
            "continue" => {
                if self.loops == 0 {
                    return Err("error: `continue' is not allowed outside a loop".into());
                }
                self.pop();
                Stmt::Continue
            }
            _ => {
                let groups = self.groups;
                let e = self.expr()?;
                if self.groups == groups && effectless(&e) {
                    self.remark("statement has no effect")?;
                }
                Stmt::Expr(e)
            }
        };
        if !self.end() {
            return Err("expected end of statement".into());
        }
        self.eat(";");
        Ok(stmt)
    }
    /// The constant of a case.
    fn label(&mut self) -> Parsed<Expr> {
        let sign = matches!(self.tok, "-" | "+").then(|| self.pop());
        let number = self
            .tok
            .trim_start_matches('.')
            .starts_with(|c: char| c.is_ascii_digit());
        let other = matches!(self.tok, "\"" | "/" | "/=") || self.rest.starts_with("@/");
        if !number && (sign.is_some() || !other) {
            return Err("syntax error".into());
        }
        let value = self.atom(false)?;
        Ok(match sign {
            Some(sign) => Expr::Unary(sign.into(), Box::new(value)),
            None => value,
        })
    }
    fn before(&mut self, t: &str) -> Parsed<Option<Expr>> {
        if self.tok == t {
            Ok(None)
        } else {
            self.expr().map(Some)
        }
    }
    /// Whether the token is a word that cannot be the name of a function.
    fn reserved(&self) -> bool {
        match self.tok {
            "func" => !self.posix,
            "BEGINFILE" | "ENDFILE" | "switch" | "case" | "default" => !self.traditional,
            word => own_word(word),
        }
    }
    /// Does an @ start a directive here? If not, it is an indirect call.
    fn directive(&self) -> bool {
        let next = self.rest[1..].trim_ascii_start();
        !name(next) || self.traditional || matches!(word(next), "namespace" | "include" | "load")
    }
    fn namespace(&mut self) -> Parsed<()> {
        if self.rest[1..].starts_with('/') {
            return Err("syntax error".into());
        }
        self.pop();
        let known = matches!(self.tok, "namespace" | "include" | "load");
        if self.traditional || !known || self.pop() != "namespace" || self.tok != "\"" {
            return Err("syntax error".into());
        }
        if self.first(NAMESPACE) {
            self.extension("`namespace' is")?;
        }
        let quoted = &self.rest[1..];
        let id = quoted.split('"').next().unwrap_or_default();
        if id.is_empty() || word(id) != id {
            return Err(format!(
                "error: namespace name `{id}' must meet identifier naming rules"
            ));
        }
        parts(&format!("{id}::_"))?;
        self.literal(false)?;
        if !matches!(self.tok, "\n" | ";" | "") {
            return Err("syntax error".into());
        }
        self.space_name = if id == "awk" { "" } else { id };
        Ok(())
    }
    fn program(&mut self, source: &'a str) -> Parsed<Program> {
        let mut result = Program::default();
        // A rule cannot go on in the next source.
        for end in &self.cfg.ends {
            self.part(source, end.clone(), &mut result)?;
        }
        // Behind them is only text of ours.
        let end = End {
            at: source.len(),
            ..End::default()
        };
        self.part(source, end, &mut result)?;
        Ok(result)
    }
    /// Read the source up to END.
    fn part(&mut self, source: &'a str, end: End, result: &mut Program) -> Parsed<()> {
        let from = std::mem::replace(&mut self.source_len, end.at);
        self.end = end;
        self.scan(&source[from..self.source_len]);
        self.between_rules(false)?;
        self.sources_noted()?;
        while !self.tok.is_empty() {
            self.sources_noted()?;
            let start = self.at();
            let mut ended = true;
            self.here();
            if self.tok == "@" && self.directive() {
                self.namespace()?;
                if !self.cfg.implied.contains(&start) {
                    result.spaces.push((start, self.space_name.to_owned()));
                }
            } else if matches!(self.tok, "function" | "func") && !(self.posix && self.tok == "func")
            {
                self.note(self.tok)?;
                if self.tok == "func" && matches!(self.cfg.lint, Lint::On | Lint::Fatal) {
                    self.warn("POSIX does not allow `func'")?;
                }
                self.pop();
                self.action = "function";
                if !modules::BUILTINS.contains(&self.tok) {
                } else if !(self.cfg.traditional && NEW.contains(&self.tok) || self.own(self.tok)) {
                    return Err(format!(
                        "`{}' is a built-in function, it cannot be redefined",
                        self.tok
                    ));
                }
                if self.reserved() {
                    return Err("syntax error".into());
                }
                let id = self.ident()?;
                let known = !self.functions.insert(id.clone())
                    || self.taken(&id)
                    || modules::function(&self.cfg.modules, &id).is_some()
                    || modules::variables(&self.cfg.modules).any(|name| name == id);
                if known {
                    return Err(format!("error: function name `{id}' previously defined"));
                }
                self.need("(")?;
                let mut params = Vec::new();
                if !self.eat(")") {
                    loop {
                        if !name(self.tok) || own_word(self.tok) && self.reserved() {
                            return Err("expected identifier".into());
                        }
                        let arg = self.pop().to_owned();
                        if arg.contains("::") {
                            return Err(format!("error: function `{id}': parameter `{arg}' cannot contain a namespace"));
                        }
                        if arg == id {
                            return Err(format!(
                                "error: function `{id}': cannot use function name as parameter name"
                            ));
                        }
                        if let Some(i) = params.iter().position(|p| *p == arg) {
                            let (n, first) = (params.len() + 1, i + 1);
                            return Err(format!("error: function `{id}': parameter #{n}, `{arg}', duplicates parameter #{first}"));
                        }
                        params.push(arg);
                        if self.eat(")") {
                            break;
                        }
                        self.need(",")?;
                        self.lines()
                    }
                }
                self.lines();
                result.function_at.insert(id.clone(), start);
                self.params = params;
                let body = self.block()?;
                let params = std::mem::take(&mut self.params);
                result.functions.insert(id, (params, body));
            } else {
                self.action = match self.tok {
                    "BEGIN" => "BEGIN",
                    "END" => "END",
                    "BEGINFILE" if !self.traditional => "BEGINFILE",
                    "ENDFILE" if !self.traditional => "ENDFILE",
                    _ => "",
                };
                self.note(self.action)?;
                if !self.action.is_empty() {
                    let mut next = self.clone();
                    next.pop();
                    if matches!(next.tok, "\n" | ";" | "") {
                        // The original names the line where the next rule starts.
                        while next.tok == "\n" {
                            next.pop();
                        }
                        if !next.tok.is_empty() {
                            *self = next;
                        }
                        return Err(format!("{} {ACTION}", self.action));
                    }
                }
                if self.cfg.lint == Lint::Old && matches!(self.action, "BEGIN" | "END") {
                    let same = if self.action == "BEGIN" {
                        Pattern::Begin
                    } else {
                        Pattern::End
                    };
                    if result.rules.iter().filter(|(p, _)| *p == same).count() == 1 {
                        self.warn("old awk does not support multiple `BEGIN' or `END' rules")?;
                    }
                }
                let pattern = match self.tok {
                    "BEGIN" => {
                        self.pop();
                        Pattern::Begin
                    }
                    "END" => {
                        self.pop();
                        Pattern::End
                    }
                    "BEGINFILE" if !self.traditional => {
                        self.pop();
                        Pattern::BeginFile
                    }
                    "ENDFILE" if !self.traditional => {
                        self.pop();
                        Pattern::EndFile
                    }
                    "{" => Pattern::Always,
                    _ => {
                        let first = self.expr()?;
                        if self.eat(",") {
                            self.lines();
                            Pattern::Range(first, self.expr()?)
                        } else {
                            Pattern::Test(first)
                        }
                    }
                };
                let action =
                    if matches!(pattern, Pattern::Test(_) | Pattern::Range(_, _)) && self.end() {
                        // The newline behind a pattern ends the rule, as its semicolon does.
                        ended = self.tok != "\n";
                        vec![Stmt::Print(false, Vec::new(), None)]
                    } else {
                        self.lines();
                        self.block()?
                    };
                result.rules.push((pattern, action));
                result.rule_at.push(start);
            }
            self.between_rules(ended)?;
        }
        self.sources_noted()
    }
}

impl Expr {
    /// What this is, wherever it stands.
    pub fn bare(&self) -> &Self {
        match self {
            Self::At(_, e) => e,
            e => e,
        }
    }
    /// The name, if this is a variable.
    pub fn variable(&self) -> Option<&str> {
        match self {
            Self::Var(name) => Some(name),
            _ => None,
        }
    }
}
fn lvalue(e: &Expr) -> bool {
    matches!(e.bare(), Expr::Var(_) | Expr::Field(_) | Expr::Index(_, _))
}
fn redirect(s: &str) -> bool {
    matches!(s, ">" | ">>" | "|" | "|&")
}

const EMPTY: &str = "each rule must have a pattern or an action part";
const ACTION: &str = "blocks must have an action part";
const UNCHANGEABLE: &str = "third parameter is not a changeable object";
/// What a source file says where it ends too early.
const WHOLE: &str =
    "source files / command-line arguments must contain complete functions or rules";

/// The text ran out, or a line did, where more was needed.
const END: &str = "unexpected newline or end of string";

/// What a call to translate a string is known by. No function has this name.
pub const MARK: &str = "_\"";

/// What the first awk lacked.
const OLD: [&str; 22] = [
    "function", "func", "return", "delete", "getline", "do", "close", "system", "sub", "gsub",
    "match", "atan2", "cos", "sin", "rand", "srand", "tolower", "toupper", "**", "**=", "^", "^=",
];
/// What only gawk has.
/// The words of the language that are not functions of ours.
pub const KEYWORDS: [&str; 36] = [
    "BEGIN",
    "BEGINFILE",
    "END",
    "ENDFILE",
    "asort",
    "asorti",
    "break",
    "case",
    "continue",
    "default",
    "delete",
    "do",
    "else",
    "eval",
    "exit",
    "for",
    "func",
    "function",
    "gensub",
    "getline",
    "gsub",
    "if",
    "in",
    "include",
    "load",
    "match",
    "namespace",
    "next",
    "nextfile",
    "patsplit",
    "print",
    "printf",
    "return",
    "split",
    "sub",
    "switch",
];
pub const NEW: [&str; 27] = [
    "BEGINFILE",
    "ENDFILE",
    "switch",
    "case",
    "gensub",
    "patsplit",
    "asort",
    "asorti",
    "systime",
    "strftime",
    "mktime",
    "typeof",
    "isarray",
    "strtonum",
    "and",
    "or",
    "xor",
    "lshift",
    "rshift",
    "compl",
    "mkbool",
    "dcgettext",
    "dcngettext",
    "bindtextdomain",
    "**",
    "**=",
    "|&",
];

#[cfg(test)]
pub fn parse(source: &str) -> Parsed<Program> {
    let cfg = Config {
        source: source.into(),
        ..Config::default()
    };
    run(&cfg, &[], false)
}

/// Parse the program. With `keep`, the result is one to print.
pub fn compile(cfg: &Config, keep: bool) -> Parsed<Program> {
    let mut starts = vec![0];
    starts.extend(cfg.source.match_indices('\n').map(|(i, _)| i + 1));
    run(cfg, &starts, keep)
}

fn run<'a>(cfg: &'a Config, lines_at: &'a [usize], keep: bool) -> Parsed<Program> {
    let source = cfg.source.as_str();
    let comments = RefCell::default();
    let mut p = Parser {
        comments: &comments,
        program_name: cfg.args.first().map_or(b"awk", Vec::as_slice),
        lines_at,
        source_len: 0,
        end: End::default(),
        traditional: cfg.traditional,
        posix: cfg.posix,
        keep,
        cfg,
        warned: 0,
        groups: 0,
        list: false,
        typed: false,
        variables: cfg.vars.iter().map(|(name, _)| name.clone()).collect(),
        functions: HashSet::new(),
        space_name: "",
        params: Vec::new(),
        breaks: 0,
        loops: 0,
        wrapped: false,
        closed: 0,
        rest: "",
        tok: "",
        depth: 0,
        action: "",
        space: false,
        zeros: Vec::new(),
        said: Cell::new(0),
        fault: RefCell::default(),
        told: Cell::new(0),
        empty: Vec::new(),
        around: (cfg.debug.is_some() && !keep).then_some(0),
    };
    let mut parsed = p.program(source).map_err(|err| complain(cfg, &p, &err));
    if let (Ok(_), Some(last)) = (&parsed, p.empty.pop()) {
        for text in &p.empty {
            bu_sys::eprintln!("{}: {text}", cfg.name());
        }
        parsed = Err(last);
    }
    let mut errors = std::mem::take(&mut p.zeros);
    let parsed = parsed.map_err(|err| errors.push(err));
    let Some(mut program) = parsed.ok().filter(|_| errors.is_empty()) else {
        return Err(errors.join(&format!("\n{}: ", cfg.name())));
    };
    program.comments = comments.take().into_iter().collect();
    if !keep || cfg.profile.is_none() {
        unmatched(cfg, &program)?;
        shadowed(cfg, &program, &p)?;
        no_rules(cfg, &program)?;
    }
    if !keep {
        check(cfg, &program)?;
    }
    Ok(program)
}

/// Is E a constant to divide by that is refused before the program runs? With -M, that is
/// only a whole number.
fn zero(e: &Expr, big: bool) -> bool {
    match e.bare() {
        Expr::Num(n) => n.parse() == Ok(0.) && !(big && n.contains(['.', 'e', 'E'])),
        Expr::Unary(op, e) => op == "-" && zero(e, big),
        _ => false,
    }
}

/// The bits for what is not a word, or not a new one, among those already warned about.
const LENGTH: u64 = 1 << 63;
const HEX: u64 = 1 << 62;
const INDIRECT: u64 = 1 << 61;
const PLAIN: u64 = 1 << 60;
const MATCH: u64 = 1 << 59;
const CLOSE: u64 = 1 << 58;
const DEFAULT: u64 = 1 << 57;
const NAMESPACE: u64 = 1 << 56;

/// Whether E is a text that is known before the program runs.
fn constant(e: &Expr) -> bool {
    match e.bare() {
        Expr::Str(_) | Expr::Num(_) => true,
        Expr::Unary(op, a) => op == "-" && matches!(**a, Expr::Num(_)),
        Expr::Binary(op, a, b) => op == " " && constant(a) && constant(b),
        _ => false,
    }
}

/// Does a statement that is only E do nothing? The reference also finds no
/// effect in fewer expressions than there are: it takes a concatenation, a
/// choice, and the counts of records and fields for something that acts.
fn effectless(e: &Expr) -> bool {
    match e.bare() {
        Expr::Num(_) | Expr::Str(_) | Expr::Regex(_) => true,
        Expr::Var(id) => !matches!(id.as_str(), "NF" | "NR" | "FNR"),
        Expr::Field(e) => effectless(e),
        Expr::Index(array, keys) => matches!(**array, Expr::Var(_)) && keys.iter().all(effectless),
        Expr::Tuple(items) => items.iter().all(effectless),
        Expr::Unary(op, e) => matches!(op.as_str(), "-" | "!") && effectless(e),
        Expr::Binary(op, a, b) => {
            let constant = |e: &Expr| matches!(e, Expr::Num(_) | Expr::Str(_));
            if op == " " && constant(a) && constant(b) {
                return true;
            }
            let compares = matches!(op.as_str(), "==" | "!=" | "<=" | ">=");
            (compares || op != " " && !op.ends_with('=')) && effectless(a) && effectless(b)
        }
        _ => false,
    }
}

/// Warn about the functions that no call names, and the calls of those that are not there.
/// Measured: both in one list, whose order is that of most names.
fn unmatched(cfg: &Config, program: &Program) -> Parsed<()> {
    if matches!(cfg.lint, Lint::Off | Lint::Old) {
        return Ok(());
    }
    let mut called = HashSet::new();
    visit(program, &mut |e, _| {
        if let Expr::Call(id, _) = e {
            called.insert(id.as_str());
        }
    });
    let given = |id: &str| {
        let own = modules::BUILTINS.contains(&id) && !(cfg.traditional && NEW.contains(&id));
        own || id == MARK || id.starts_with('@') || modules::function(&cfg.modules, id).is_some()
    };
    let idle = program.functions.keys().map(String::as_str);
    let idle = idle.filter(|id| !called.contains(id));
    let mut found: Vec<_> = idle
        .map(|id| (id, "defined but never called directly"))
        .collect();
    let missing = called.iter().copied();
    let missing = missing.filter(|&id| !program.functions.contains_key(id) && !given(id));
    found.extend(missing.map(|id| (id, "called but never defined")));
    found.sort_unstable_by_key(|&(id, _)| (id.len(), id));
    for (id, what) in found {
        let text = format!("function `{id}' {what}");
        if cfg.lint == Lint::Fatal {
            return Err(format!("fatal: {text}"));
        }
        bu_sys::eprintln!("{}: warning: {text}", cfg.name());
    }
    Ok(())
}

/// Warn about a program that has nothing to do.
fn no_rules(cfg: &Config, program: &Program) -> Parsed<()> {
    let off = matches!(cfg.lint, Lint::Off | Lint::Old);
    if off
        || program
            .items()
            .iter()
            .any(|item| matches!(item, Item::Rule(_)))
    {
        return Ok(());
    }
    let text = "no program text at all!";
    if cfg.lint == Lint::Fatal {
        return Err(format!("fatal: {text}"));
    }
    bu_sys::eprintln!("{}: warning: {text}", cfg.name());
    Ok(())
}

/// Warn about the parameters that have the name of a global variable.
fn shadowed(cfg: &Config, program: &Program, p: &Parser) -> Parsed<()> {
    if matches!(cfg.lint, Lint::Off | Lint::Old) {
        return Ok(());
    }
    let mut found = None;
    for item in program.items() {
        let Item::Function(id) = item else {
            continue;
        };
        let start = program.start(&item);
        let place = cfg.place(p.lines_at.partition_point(|&at| at <= start));
        for name in program.local(&item).iter().filter(|name| {
            let tables = !cfg.traditional && matches!(name.as_str(), "SYMTAB" | "FUNCTAB");
            tables || p.variables.contains(*name)
        }) {
            bu_sys::eprintln!(
                "{}: {place}: warning: function `{id}': parameter `{name}' shadows global variable",
                cfg.name()
            );
            found = Some(place.clone());
        }
    }
    match found {
        Some(place) if cfg.lint == Lint::Fatal => {
            Err(format!("{place}: fatal: there were shadowed variables"))
        }
        _ => Ok(()),
    }
}

/// Look for mistakes that only the whole program shows.
fn check(cfg: &Config, program: &Program) -> Parsed<()> {
    let mut found = None;
    let mut look = |local: &[String], e: &Expr, line| {
        let message = match e {
            Expr::Var(id) if program.functions.contains_key(id) && !local.contains(id) => format!(
                "error: function `{id}' called with space between name and `(',\nor used as a variable or an array"
            ),
            Expr::Call(id, args) => {
                // A function that is missing only matters when it is called.
                let declared = program.functions.get(id).map(|f| f.0.len());
                if declared.is_some_and(|n| args.len() > n) {
                    bu_sys::eprintln!(
                        "{}: {}: warning: function `{id}' called with more arguments than declared",
                        cfg.name(),
                        cfg.place(line)
                    );
                }
                return;
            }
            _ => return,
        };
        found.get_or_insert_with(|| format!("{}: {message}", cfg.place(line)));
    };
    for item in program.items() {
        let local = program.local(&item);
        program.visit(&item, &mut |e, line| look(local, e, line));
    }
    found.map_or(Ok(()), Err)
}

/// Say what is wrong, and first what is known of the sources up to there.
fn complain(cfg: &Config, p: &Parser, err: &str) -> String {
    for text in &p.empty {
        bu_sys::eprintln!("{}: {text}", cfg.name());
    }
    if p.fault.borrow().is_none() {
        let _ = p.sources_noted();
    }
    if let Some(fault) = p.fault.take() {
        return fault;
    }
    if let Some(text) = p.end.directive.as_ref().filter(|_| p.tok.is_empty()) {
        return text.clone();
    }
    let text = complaint(cfg, p, err);
    // It names the file first, also at its end.
    let line = p.spot().line - usize::from(p.tok.is_empty() && p.at() > 0);
    p.told.set(0);
    p.included(line) + &text
}

/// Say what is wrong, with the line and the place in it.
fn complaint(cfg: &Config, p: &Parser, err: &str) -> String {
    let source = &cfg.source[..p.source_len];
    let mut at = p.at();
    let mut start = source[..at].rfind('\n').map_or(0, |i| i + 1);
    let mut line = 1 + source[..at].matches('\n').count();
    if err.starts_with("error: ") || err.starts_with("fatal: ") || err.ends_with(ACTION) {
        return format!("{}: {err}", cfg.place(line));
    }
    // A program on the command line ends like any other line.
    let last = source.matches('\n').count();
    let file = last.checked_sub(1).and_then(|last| cfg.lines.get(last));
    let file = file.is_some_and(|&(file, _)| file > 0);
    if file && (p.tok.is_empty() || p.end.cut && p.rest == "\n") && !err.starts_with("unterminated")
    {
        let (name, place) = (p.program_name.diagnostic(), cfg.place(last));
        let width = source.lines().last().map_or(0, |line| line.chars().count());
        let gap = " ".repeat(if p.end.cut {
            width.saturating_sub(1)
        } else {
            0
        });
        return format!("{place}: (END OF FILE)\n{name}: {place}: {gap}^ {WHOLE}");
    }
    let strange;
    let err = match err {
        "unterminated string" => err,
        _ if err.ends_with("nested includes") => err,
        _ if err.contains("number of arguments")
            || err.ends_with(UNCHANGEABLE)
            || err.ends_with("is a gawk extension")
            || err.starts_with("indirect") =>
        {
            at = p.closed;
            err
        }

        // The place is after the slash, or at the @ of a typed one.
        "unterminated regexp" => {
            let last = file && p.end.cut && source[at..].trim_end_matches('\n').lines().count() < 2;
            at = if source[..at].ends_with('@') {
                at - 1
            } else {
                at + 1
            };
            if last {
                "unterminated regexp at end of file"
            } else {
                err
            }
        }
        _ if matches!(p.tok, "" | "\n") => {
            // The text ends with a line of its own.
            if p.tok.is_empty() && source.ends_with('\n') {
                at -= 1;
                line -= 1;
                start = source[..at].rfind('\n').map_or(0, |i| i + 1);
            } else if let [here, next] = cfg.lines.get(line - 1..=line).unwrap_or_default() {
                // The end of a line is found on the next one.
                line += usize::from(*next == (here.0, here.1 + 1));
            }
            END
        }
        _ if err == "syntax error" || err.starts_with("expected") => {
            // No word of the language begins with some characters.
            match source[at..].chars().next() {
                Some('\\') => "backslash not last character on line",
                Some(c @ ('\'' | '`' | '\u{80}'..)) => {
                    let c = raw(c.encode_utf8(&mut [0; 4])).diagnostic().to_string();
                    strange = format!("invalid char '{c}' in expression");
                    &strange
                }
                Some(c) if c.is_ascii_control() && !matches!(c, '\n' | '\r' | '\t') => {
                    let c = u32::from(c);
                    let place = cfg.place(line);
                    return format!(
                        "{place}: fatal: error: invalid character '\\{c:03o}' in source code"
                    );
                }
                _ => "syntax error",
            }
        }
        _ => err,
    };
    let text = source[start..].split('\n').next().unwrap_or_default();
    let name = p.program_name.diagnostic();
    let place = cfg.place(line);
    // Tabs keep the mark in its column.
    let gap: String = source[start..at]
        .chars()
        .map(|c| if c == '\t' { c } else { ' ' })
        .collect();
    let text = raw(text).diagnostic().to_string();
    format!("{place}: {text}\n{name}: {place}: {gap}^ {err}")
}

/// Call `f` for every expression of the program.
pub fn visit<'a>(program: &'a Program, f: &mut dyn FnMut(&'a Expr, usize)) {
    let items = program.items();
    items.iter().for_each(|item| program.visit(item, f));
}
pub enum Item<'a> {
    Rule(usize),
    Function(&'a str),
}
impl Program {
    /// The variables that only a function has.
    fn local(&self, item: &Item) -> &[String] {
        match *item {
            Item::Function(id) => &self.functions[id].0,
            Item::Rule(_) => &[],
        }
    }
    fn visit<'a>(&'a self, item: &Item<'a>, f: &mut dyn FnMut(&'a Expr, usize)) {
        let (pattern, body) = match *item {
            Item::Rule(i) => (&self.rules[i].0, &self.rules[i].1),
            Item::Function(id) => (&Pattern::Always, &self.functions[id].1),
        };
        let line = first_line(body);
        match pattern {
            Pattern::Test(e) => expressions(e, line, f),
            Pattern::Range(a, b) => [a, b].iter().for_each(|e| expressions(e, line, f)),
            _ => {}
        }
        statements(body, line, f);
    }
    /// Where an item starts in the source.
    pub fn start(&self, item: &Item) -> usize {
        match *item {
            Item::Rule(i) => self.rule_at[i],
            Item::Function(name) => self.function_at[name],
        }
    }
    /// The rules and the functions as they stand in the source.
    pub fn items(&self) -> Vec<Item<'_>> {
        let rules = self.rule_at.iter().enumerate();
        let functions = self.function_at.iter();
        let mut all: Vec<_> = rules
            .map(|(i, &at)| (at, Item::Rule(i)))
            .chain(functions.map(|(id, &at)| (at, Item::Function(id))))
            .collect();
        all.sort_by_key(|item| item.0);
        all.into_iter().map(|item| item.1).collect()
    }
}
fn first_line(body: &[Stmt]) -> usize {
    match body.first() {
        Some(Stmt::Located(spot, _)) => spot.line,
        _ => 1,
    }
}
/// Show F the expressions of these statements, and the line of each.
pub fn statements<'a>(body: &'a [Stmt], mut line: usize, f: &mut dyn FnMut(&'a Expr, usize)) {
    for mut stmt in body {
        while let Stmt::Located(spot, inner) = stmt {
            line = spot.line;
            stmt = inner;
        }
        match stmt {
            Stmt::Expr(e) | Stmt::Delete(e) | Stmt::Return(Some(e)) | Stmt::Exit(Some(e)) => {
                expressions(e, line, f)
            }
            Stmt::Print(_, args, redirect) => {
                let to = redirect.iter().map(|r| &r.1);
                args.iter().chain(to).for_each(|e| expressions(e, line, f));
            }
            Stmt::If(e, yes, no) => {
                expressions(e, line, f);
                statements(yes, line, f);
                statements(no, line, f);
            }
            Stmt::While(e, body) | Stmt::Do(body, e) => {
                expressions(e, line, f);
                statements(body, line, f);
            }
            Stmt::ForIn(key, e, body) => {
                [key, e].iter().for_each(|e| expressions(e, line, f));
                statements(body, line, f);
            }
            Stmt::For(a, b, c, body) => {
                let parts = [a, b, c].into_iter().flatten();
                parts.for_each(|e| expressions(e, line, f));
                statements(body, line, f);
            }
            Stmt::Switch(e, arms) => {
                expressions(e, line, f);
                for (label, body) in arms {
                    label.iter().for_each(|e| expressions(e, line, f));
                    statements(body, line, f);
                }
            }
            _ => {}
        }
    }
}
fn expressions<'a>(e: &'a Expr, line: usize, f: &mut dyn FnMut(&'a Expr, usize)) {
    f(e, line);
    match e {
        Expr::Num(_) | Expr::Str(_) | Expr::Regex(_) | Expr::Var(_) => {}
        Expr::Field(a) | Expr::Unary(_, a) | Expr::Paren(a) | Expr::Tested(a) => {
            expressions(a, line, f)
        }
        Expr::At(line, a) => expressions(a, *line, f),
        Expr::Index(a, args) => {
            expressions(a, line, f);
            args.iter().for_each(|e| expressions(e, line, f));
        }
        Expr::Call(_, args) | Expr::Tuple(args) => {
            args.iter().for_each(|e| expressions(e, line, f));
        }
        Expr::Binary(_, a, b) => [a, b].iter().for_each(|e| expressions(e, line, f)),
        Expr::Ternary(a, b, c) => [a, b, c].iter().for_each(|e| expressions(e, line, f)),
        Expr::Getline(target, from) => {
            let from = from.iter().map(|r| &r.1);
            target
                .iter()
                .chain(from)
                .for_each(|e| expressions(e, line, f));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn division_ere_and_concatenation() {
        let p = parse(r#"/[/]x/,/end/ { print $1/2 ":" -3^2, $2 ~ /=/ > f }"#).unwrap();
        let (Pattern::Range(Expr::Regex(a), _), body) = &p.rules[0] else {
            panic!()
        };
        assert_eq!(a, b"[/]x");
        let Stmt::Print(false, args, Some((redirect, _))) = &body[0] else {
            panic!()
        };
        assert_eq!(redirect, ">");
        assert!(
            matches!(&args[0],Expr::Binary(op,l,_) if op==" " && matches!(**l,Expr::Binary(ref div,_,_) if div=="/"))
        );
        assert!(
            matches!(&args[1],Expr::Binary(_,_,r) if matches!(**r,Expr::Regex(ref s) if s==b"="))
        );
    }

    #[test]
    fn pipe_and_loop_boundaries() {
        let p = parse(
            r#"BEGIN { while (("sort" |& getline a[i]) > 0)
                if (i++ % 2) print (a[i] > limit); else break
                for (k in a) delete a[k]
            }"#,
        )
        .unwrap();
        assert!(
            matches!(&p.rules[0].1[..],[Stmt::While(_,body),Stmt::ForIn(_,_,_)] if matches!(&body[..],[Stmt::If(_,_,other)] if other==&[Stmt::Break]))
        );
        assert!(parse("{ print /unterminated }").is_err());
        assert!(parse("BEGIN { 1 = x }").is_err());
    }
}
