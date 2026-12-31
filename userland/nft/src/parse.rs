//! The grammar of a ruleset: commands, the blocks of tables, chains, and sets, and variables.
//! A mistake ends its statement, and reading goes on with the next, so that one run finds them all.
use crate::ast::*;
use crate::lex::{is_keyword, is_plain, tokens, Tok, Token};
use crate::proto::family;
use std::collections::HashMap;

/// A text that is read: its name, and the place of the `include` that asked for it.
#[derive(Clone, Debug)]
pub struct Source {
    pub name: String,
    pub text: Vec<u8>,
    pub from: Option<Span>,
    /// The words of the command line, which messages show without a name.
    pub is_command: bool,
}

struct Reading {
    tokens: Vec<Token>,
    at: usize,
    /// How many files are open around this one, each of which includes the next, and this one.
    depth: usize,
}

pub struct Parser {
    pub sources: Vec<Source>,
    reading: Vec<Reading>,
    pub troubles: Vec<Trouble>,
    /// Mistakes that are told after all of those.
    pub late: Vec<Trouble>,
    /// The variables, those of the innermost block last.
    scopes: Vec<HashMap<String, Expr>>,
    /// The folders that `include` looks in.
    pub folders: Vec<String>,
    /// The last token that was taken.
    pub last: Span,
    pub commands: Vec<Command>,
    /// The statement that was read may stand without an end behind it.
    is_loose: bool,
    /// A protocol stands for its number where no field of it follows, as after `ether type set`.
    pub names_protocols: bool,
    /// How many brackets and braces of values are open.
    open: usize,
}

const NAME: &str = "string or last";
pub const DONE: &str = "end of file or newline or semicolon";
const SEPARATOR: &str = "newline or semicolon";
pub const TEXT: &str = "string or quoted string or string with a trailing asterisk";
/// The keywords that a command may begin with, where it does not begin with what it does.
const BEGINS: &[&str] = &[
    "table", "chain", "rule", "set", "map", "element", "flowtable", "counter", "quota", "limit", "secmark", "synproxy",
    "ct", "ip", "ip6", "inet", "arp", "bridge", "netdev",
];
/// How deep one file may include another.
const DEEPEST: usize = 16;
/// How deep values may stand within each other, and how many signs of arithmetic may follow each
/// other. More than this is a mistake, and would use up the stack.
pub const MOST_NESTED: usize = 100;

impl Parser {
    pub fn new(folders: Vec<String>) -> Self {
        Self {
            sources: Vec::new(),
            reading: Vec::new(),
            troubles: Vec::new(),
            late: Vec::new(),
            is_loose: false,
            names_protocols: false,
            open: 0,
            scopes: vec![HashMap::new()],
            folders,
            last: Span::default(),
            commands: Vec::new(),
        }
    }

    pub fn add(&mut self, source: Source) {
        let number = u16::try_from(self.sources.len()).unwrap_or(u16::MAX);
        let mut tokens = tokens(number, &source.text);
        if source.from.is_some() {
            // The end of an included file is only the end of its last line.
            if let Some(end) = tokens.last_mut() {
                end.tok = Tok::Newline;
            }
        }
        self.sources.push(source);
        self.reading.push(Reading { tokens, at: 0, depth: 1 });
    }

    /// Read these tokens, which have no place in any text.
    pub fn give(&mut self, toks: Vec<Tok>) {
        let all = toks.into_iter().chain([Tok::End]);
        let tokens = all.map(|tok| Token { tok, at: Span::default(), is_exact: false }).collect();
        self.reading.push(Reading { tokens, at: 0, depth: 1 });
    }

    pub fn token(&self) -> &Token {
        let top = &self.reading[self.reading.len() - 1];
        &top.tokens[top.at]
    }
    pub fn ahead(&self, n: usize) -> &Tok {
        let top = &self.reading[self.reading.len() - 1];
        top.tokens.get(top.at + n).map_or(&Tok::End, |t| &t.tok)
    }
    fn place_ahead(&self, n: usize) -> Span {
        let top = &self.reading[self.reading.len() - 1];
        top.tokens.get(top.at + n).map_or(self.last, |t| t.at)
    }
    pub fn tok(&self) -> &Tok {
        &self.token().tok
    }
    pub fn here(&self) -> Span {
        self.token().at
    }
    pub fn take(&mut self) -> Token {
        let token = self.token().clone();
        self.last = token.at;
        let depth = self.reading.len();
        let top = &mut self.reading[depth - 1];
        if top.at + 1 < top.tokens.len() {
            top.at += 1;
        } else if depth > 1 {
            self.reading.pop();
        }
        token
    }
    pub fn trouble(&self, expecting: &str) -> Trouble {
        let mut what = format!("syntax error, unexpected {}", self.tok().name());
        if !expecting.is_empty() {
            what += &format!(", expecting {expecting}");
        }
        Trouble::new(self.here(), what)
    }
    /// Read what may hold more of its own kind, as brackets do.
    pub fn within<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.open >= MOST_NESTED {
            return Err(self.too_deep());
        }
        self.open += 1;
        let found = read(self);
        self.open -= 1;
        found
    }
    pub fn too_deep(&self) -> Trouble {
        Trouble::new(self.here(), format!("Values nested too deeply, max {MOST_NESTED} levels"))
    }
    pub fn fail<T>(&self, expecting: &str) -> Result<T> {
        Err(self.trouble(expecting))
    }
    pub fn is(&self, sign: &str) -> bool {
        matches!(self.tok(), Tok::Sign(s) if *s == sign)
    }
    pub fn is_word(&self, word: &str) -> bool {
        matches!(self.tok(), Tok::Word(w) if w == word)
    }
    pub fn word(&self) -> &str {
        match self.tok() {
            Tok::Word(w) => w,
            _ => "",
        }
    }
    pub fn eat(&mut self, sign: &str) -> bool {
        let is = self.is(sign);
        if is {
            self.take();
        }
        is
    }
    pub fn eat_word(&mut self, word: &str) -> bool {
        let is = self.is_word(word);
        if is {
            self.take();
        }
        is
    }
    pub fn need(&mut self, sign: &str, expecting: &str) -> Result<Span> {
        if !self.is(sign) {
            return self.fail(expecting);
        }
        Ok(self.take().at)
    }
    pub fn need_word(&mut self, word: &str) -> Result<Span> {
        if !self.is_word(word) {
            return self.fail(word);
        }
        Ok(self.take().at)
    }
    pub fn newlines(&mut self) {
        if *self.tok() == Tok::Newline {
            self.take();
        }
    }
    /// A name that somebody chose.
    pub fn name(&mut self, expecting: &str) -> Result<Name> {
        match self.tok() {
            Tok::Word(w) if !is_keyword(w) => {
                let text = w.clone();
                Ok(Name { text, at: self.take().at })
            }
            // Quotes are for the names that can't be written without them.
            Tok::Quoted(w) if !w.is_empty() && !is_plain(w) => {
                let text = w.clone();
                Ok(Name { text, at: self.take().at })
            }
            _ => self.fail(expecting),
        }
    }
    /// Text with or without quotes.
    pub fn text(&mut self) -> Result<Name> {
        match self.tok() {
            Tok::Word(w) if is_keyword(w) => self.fail(TEXT),
            Tok::Word(w) | Tok::Quoted(w) | Tok::Wild(w) => {
                let text = w.clone();
                Ok(Name { text, at: self.take().at })
            }
            _ => self.fail(TEXT),
        }
    }
    pub fn number(&mut self) -> Result<(u64, Span)> {
        self.number_or("number")
    }
    pub fn number_or(&mut self, expecting: &str) -> Result<(u64, Span)> {
        let Tok::Number(n) = self.tok() else { return self.fail(expecting) };
        // What is too large wraps, as it does where the numbers are 64 bits long.
        let value = crate::types::number(n).unwrap_or(0) as u64;
        Ok((value, self.take().at))
    }
    /// A length of time in milliseconds: a word such as `1d2h`, or seconds.
    pub fn span(&mut self) -> Result<u64> {
        let text = match self.tok() {
            Tok::Word(w) if !is_keyword(w) => w.clone(),
            _ => return self.fail("string"),
        };
        let at = self.take().at;
        crate::types::span(&text).ok_or_else(|| {
            let first = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(0);
            let _ = first;
            Trouble::new(at, "Wrong time format, expecting [0-9]+(d|h|m|s|ms)")
        })
    }
    pub fn comment(&mut self) -> Result<String> {
        self.need_word("comment")?;
        let text = self.text()?;
        if text.text.len() > 128 {
            return Err(Trouble::new(text.at, "comment too long, 128 characters maximum allowed"));
        }
        Ok(text.text)
    }

    /// Read every command.
    pub fn run(&mut self) {
        loop {
            match self.tok() {
                Tok::End => return,
                Tok::Newline | Tok::Sign(";") => {
                    self.take();
                    continue;
                }
                _ => {}
            }
            let before = self.commands.len();
            let done = self.line().and_then(|()| match self.tok() {
                Tok::End | Tok::Newline | Tok::Sign(";") => Ok(()),
                _ => self.fail(DONE),
            });
            if let Err(trouble) = done {
                self.commands.truncate(before);
                self.recover(trouble);
            }
        }
    }
    /// Go on after the end of the statement that a mistake is in.
    fn recover(&mut self, trouble: Trouble) {
        // Nothing is left to say at the end of a last line that has no end of its own.
        let is_cut = *self.tok() == Tok::End && self.sources[self.last.source as usize].text.last().is_some_and(|b| *b != b'\n');
        if is_cut && !self.troubles.is_empty() && trouble.at == self.here() {
            return;
        }
        // The end of the file is told once, whatever is open there.
        let is_told = self.troubles.last().is_some_and(|t| t.at == trouble.at && t.what == trouble.what);
        if !is_told {
            self.troubles.push(trouble);
        }
        while !matches!(self.tok(), Tok::End | Tok::Newline | Tok::Sign(";")) {
            self.take();
        }
        if *self.tok() != Tok::End {
            self.take();
        }
    }
    /// The statements between braces, each with its end. `one` reads one of them.
    fn block(&mut self, mut one: impl FnMut(&mut Self) -> Result<()>) -> Result<Span> {
        let start = self.need("{", "'{'")?;
        self.scopes.push(HashMap::new());
        let mut before;
        let end = loop {
            before = self.last;
            match self.tok() {
                Tok::Newline | Tok::Sign(";") => {
                    self.take();
                    continue;
                }
                Tok::Sign("}") => break Ok(self.take().at),
                Tok::End => break self.fail(""),
                _ => {}
            }
            let is_setting = self.setting();
            let done = is_setting.and_then(|done| if done { Ok(()) } else { one(self) });
            let is_loose = std::mem::take(&mut self.is_loose);
            let done = done.and_then(|()| match self.tok() {
                Tok::Newline | Tok::Sign(";") => Ok(()),
                _ if is_loose => Ok(()),
                _ => self.fail(SEPARATOR),
            });
            if let Err(trouble) = done {
                self.recover(trouble);
            }
        };
        self.scopes.pop();
        end?;
        Ok(start.to(before))
    }

    /// `include`, `define`, and the like, which may stand in any block.
    fn setting(&mut self) -> Result<bool> {
        match self.word() {
            "include" => {
                let start = self.take().at;
                let Tok::Quoted(path) = self.tok().clone() else { return self.fail("quoted string") };
                let end = self.take().at;
                if *self.tok() == Tok::End {
                    let after = Span { first: end.last + 1, last: end.last + 1, ..end };
                    let words = format!("syntax error, unexpected end of file, expecting {SEPARATOR}");
                    return Err(Trouble::new(after, words));
                }
                if !matches!(self.tok(), Tok::Newline | Tok::Sign(";")) {
                    return self.fail(SEPARATOR);
                }
                self.include(&path, start.to(end))?;
            }
            "define" | "redefine" => {
                let again = self.take().tok == Tok::Word("redefine".into());
                let name = self.name("string or last")?;
                self.need("=", "'='")?;
                let value = self.initializer()?;
                let here = self.scopes.len() - 1;
                if !again && self.scopes.iter().any(|s| s.contains_key(&name.text)) {
                    self.skip_end();
                    return Err(Trouble::new(name.at, format!("redefinition of symbol '{}'", name.text)));
                }
                if again {
                    let known = self.scopes.iter_mut().rev().find(|s| s.contains_key(&name.text));
                    if let Some(scope) = known {
                        scope.insert(name.text, value);
                        return Ok(true);
                    }
                }
                self.scopes[here].insert(name.text, value);
            }
            "undefine" => {
                self.take();
                let name = self.name("string or last")?;
                // Only what the same block gave is taken away, and what no one gave is no mistake.
                self.scopes.last_mut().and_then(|s| s.remove(&name.text));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    /// The value of a definition.
    fn initializer(&mut self) -> Result<Expr> {
        if self.is("{") && *self.ahead(1) == Tok::Sign("}") {
            let start = self.take().at;
            let end = self.take().at;
            return Ok(Expr::new(Node::Set(Vec::new()), start.to(end)));
        }
        if self.is("-") {
            let start = self.take().at;
            let (n, at) = self.number()?;
            return Ok(Expr::new(Node::Symbol(format!("-{n}")), start.to(at)));
        }
        self.values()
    }
    /// Give a variable the value that the command line has for it.
    pub fn define(&mut self, definition: &str) -> std::result::Result<(), String> {
        let (name, value) = definition
            .split_once('=')
            .ok_or_else(|| format!("Failed to define variable '{definition}'"))?;
        let source = Source {
            name: "<cmdline>".into(),
            text: format!("define {name}={value}\n").into_bytes(),
            from: None,
            is_command: true,
        };
        self.add(source);
        self.run();
        self.reading.pop();
        Ok(())
    }
    pub fn variable(&mut self) -> Result<Expr> {
        let start = self.need("$", "'$'")?;
        let name = self.name("string or last")?;
        self.value_of(&name.text, name.at).map(|mut e| {
            e.at = start.to(name.at);
            e
        })
    }
    fn value_of(&self, name: &str, at: Span) -> Result<Expr> {
        if let Some(value) = self.scopes.iter().rev().find_map(|s| s.get(name)) {
            return Ok(value.clone());
        }
        let near = self.scopes.iter().flat_map(|s| s.keys()).map(|k| (distance(k, name), k));
        let hint = near.filter(|(d, _)| *d <= 2).min();
        Err(Trouble::new(
            at,
            match hint {
                Some((_, known)) => format!("unknown identifier '{name}'; did you mean identifier '{known}'?"),
                None => format!("unknown identifier '{name}'"),
            },
        ))
    }
    /// Text whose variables, such as `$x`, are replaced by their values.
    pub fn filled(&self, text: &Name) -> Result<String> {
        let mut out = String::new();
        let mut rest = &text.text[..];
        while let Some(at) = rest.find('$') {
            out += &rest[..at];
            rest = &rest[at + 1..];
            let word = |c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-'));
            let end = rest.find(word).unwrap_or(rest.len());
            if end == 0 {
                out.push('$');
                continue;
            }
            match self.value_of(&rest[..end], text.at)?.node {
                Node::Symbol(value) | Node::Text(value, _) => out += &value,
                _ => return Err(Trouble::new(text.at, format!("invalid value of variable '{}'", &rest[..end]))),
            }
            rest = &rest[end..];
        }
        Ok(out + rest)
    }

    fn include(&mut self, pattern: &str, at: Span) -> Result<()> {
        let at = at.to(self.here());
        // Files side by side, as a pattern finds them, are not inside each other.
        if self.reading.last().is_some_and(|r| r.depth >= DEEPEST) {
            return Err(Trouble::new(at, "Include nested too deeply, max 16 levels"));
        }
        if self.sources.len() >= usize::from(u16::MAX) {
            return Err(Trouble::new(at, "Too many files are included"));
        }
        let is_plain = pattern.starts_with(['/', '.']);
        let folders = if is_plain { vec![String::new()] } else { self.folders.clone() };
        let has_wildcard = pattern.contains(['*', '?', '[']);
        for folder in folders {
            let path = if folder.is_empty() { pattern.into() } else { format!("{folder}/{pattern}") };
            let mut found = if has_wildcard { matching(&path) } else { vec![path] };
            found.retain(|p| std::path::Path::new(p).is_file() || !has_wildcard);
            let mut texts = Vec::new();
            for path in found {
                match std::fs::read(&path) {
                    Ok(text) => texts.push((path, text)),
                    Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {}
                    Err(error) => {
                        let why = bu_inet::reason(&error);
                        return Err(Trouble::new(at, format!("Could not open file \"{path}\": {why}")));
                    }
                }
            }
            if !texts.is_empty() {
                // The statement that includes them ends first. The file that is read next goes on top.
                self.after_line(texts, at);
                return Ok(());
            }
        }
        if has_wildcard {
            return Ok(());
        }
        self.skip_end();
        Err(Trouble::new(at, format!("File not found: {pattern}")))
    }
    /// A mistake that shows only after the end of its statement leaves the next one unread too.
    fn skip_end(&mut self) {
        if matches!(self.tok(), Tok::Newline | Tok::Sign(";")) {
            self.take();
        }
    }
    /// Read these files before what follows, the first one first.
    fn after_line(&mut self, texts: Vec<(String, Vec<u8>)>, at: Span) {
        let depth = self.reading.last().map_or(0, |r| r.depth) + 1;
        // An end of a line stands between the `include` and what it brings in.
        for (name, text) in texts.into_iter().rev() {
            self.add(Source { name, text, from: Some(at), is_command: false });
            let top = self.reading.len() - 1;
            self.reading[top].depth = depth;
            self.reading[top].tokens.insert(0, Token { tok: Tok::Newline, at, is_exact: false });
        }
    }

    fn line(&mut self) -> Result<()> {
        if self.setting()? {
            return Ok(());
        }
        let start = self.here();
        let verb = match self.word() {
            "add" => Some(Verb::Add),
            "create" => Some(Verb::Create),
            "insert" => Some(Verb::Insert),
            "replace" => Some(Verb::Replace),
            "delete" => Some(Verb::Delete),
            "destroy" => Some(Verb::Destroy),
            "list" => Some(Verb::List),
            "flush" => Some(Verb::Flush),
            "reset" => Some(Verb::Reset),
            "get" => Some(Verb::Get),
            _ => None,
        };
        if verb.is_some() {
            self.take();
        }
        let is_change = !matches!(verb, Some(Verb::List | Verb::Reset | Verb::Flush | Verb::Get));
        if is_change && self.is_word("ct") && self.object_kind("ct").is_none() {
            return self.no_kind();
        }
        let task = match verb {
            None => match self.word() {
                "rename" => {
                    self.take();
                    self.need_word("chain")?;
                    let path = self.path(true)?;
                    Task::Rename(path, self.name(NAME)?)
                }
                "describe" => {
                    self.take();
                    self.describe()?
                }
                "monitor" => {
                    self.take();
                    self.monitor()?
                }
                "import" | "export" => {
                    let what = self.take().at;
                    return Err(Trouble::new(
                        what,
                        "JSON export is no longer supported, use 'list ruleset' with -j",
                    ));
                }
                "" if self.is("{") => {
                    self.values()?;
                    return self.fail("");
                }
                word if word.is_empty() || is_keyword(word) && !BEGINS.contains(&word) => return self.fail(""),
                _ => self.add_task(Verb::Add)?,
            },
            Some(Verb::Create) if self.is_word("rule") => return self.fail(""),
            // `add` may be followed by the table of a rule, and `create` only by a kind of thing.
            Some(Verb::Create) if family(self.word()).is_some() || !BEGINS.contains(&self.word()) => return self.fail(""),
            Some(verb @ (Verb::Add | Verb::Create)) => self.add_task(verb)?,
            Some(verb @ (Verb::Insert | Verb::Replace)) => {
                if verb == Verb::Insert && self.is_word("element") {
                    return self.fail("rule");
                }
                self.need_word("rule")?;
                self.rule_task(verb)?
            }
            Some(verb @ (Verb::Delete | Verb::Destroy)) => self.delete_task(verb)?,
            Some(Verb::Get) => {
                self.need_word("element")?;
                self.elements_task(Verb::Get)?
            }
            Some(verb) => self.list_task(verb)?,
        };
        // The end of the line belongs to the command.
        let ends = matches!(self.tok(), Tok::Newline | Tok::Sign(";"));
        let at = start.to(self.last).to(if ends { self.here() } else { self.last });
        self.commands.push(Command { task, at });
        Ok(())
    }

    /// A table, and where `inner` is, something in it.
    pub fn path(&mut self, inner: bool) -> Result<Path> {
        let mut path = Path { family: self.family_word(), table: self.name(NAME)?, ..Path::default() };
        if inner {
            path.name = self.name(NAME)?;
        }
        Ok(path)
    }
    fn family_word(&mut self) -> Option<u8> {
        let found = family(self.word())?;
        self.take();
        Some(found)
    }

    fn add_task(&mut self, verb: Verb) -> Result<Task> {
        match self.word() {
            "table" => {
                self.take();
                let path = self.path(false)?;
                let mut table = Table { family: path.family(), name: path.table.text.clone(), ..Table::default() };
                if self.is("{") {
                    self.table_block(&mut table)?;
                }
                Ok(Task::Table(verb, path, table))
            }
            "chain" => {
                self.take();
                let path = self.path(true)?;
                let mut chain = Chain { name: path.name.text.clone(), at: path.name.at, ..Chain::default() };
                if self.is("{") {
                    self.chain_block(&mut chain)?;
                }
                Ok(Task::Chain(verb, path, Box::new(chain)))
            }
            "set" | "map" => {
                let is_map = self.take().tok == Tok::Word("map".into());
                let path = self.path(true)?;
                let set = self.set_block(&path.name, is_map, false)?;
                Ok(Task::Set(verb, path, Box::new(set)))
            }
            "element" => {
                self.take();
                self.elements_task(verb)
            }
            "flowtable" => {
                self.take();
                let path = self.path(true)?;
                let table = self.flowtable_block(&path.name)?;
                Ok(Task::Flowtable(verb, path, table))
            }
            word => {
                if let Some(kind) = self.object_kind(word) {
                    self.object_words();
                    if let (LIMIT, "rate") | (COUNTER, "packets") = (kind, self.word()) {
                        let what = format!("syntax error, unexpected {}, expecting {NAME}", self.word());
                        return Err(Trouble::new(self.here(), what));
                    }
                    let path = self.path(true)?;
                    if verb == Verb::Create && self.is("{") {
                        // Only `add` reads these in braces.
                        match kind {
                            COUNTER => return self.fail("end of file or newline or semicolon"),
                            QUOTA => return self.fail("number"),
                            LIMIT => return self.fail("rate"),
                            SYNPROXY => return self.fail("mss"),
                            SECMARK => return self.fail("string or quoted string or string with a trailing asterisk"),
                            _ => {}
                        }
                    }
                    let object = self.object(kind, &path.name)?;
                    return Ok(Task::Object(verb, path, object));
                }
                self.eat_word("rule");
                self.rule_task(verb)
            }
        }
    }

    /// A word that begins no kind of object, or `ct` and a word that is none of its.
    fn no_kind<T>(&mut self) -> Result<T> {
        if !self.eat_word("ct") {
            return self.fail("");
        }
        let found = match self.tok() {
            Tok::Word(w)
                if matches!(&w[..], "original" | "reply" | "count") || crate::proto::CT.iter().any(|k| k.word == w) =>
            {
                w.clone()
            }
            tok => tok.name(),
        };
        Err(Trouble::new(self.here(), format!("syntax error, unexpected {found}, expecting timeout or expectation or helper")))
    }

    fn object_kind(&self, word: &str) -> Option<u32> {
        Some(match word {
            "counter" => COUNTER,
            "quota" => QUOTA,
            "limit" => LIMIT,
            "secmark" => SECMARK,
            "synproxy" => SYNPROXY,
            "ct" => match self.ahead(1) {
                Tok::Word(w) if w == "helper" => HELPER,
                Tok::Word(w) if w == "timeout" => CT_TIMEOUT,
                Tok::Word(w) if w == "expectation" => EXPECTATION,
                _ => return None,
            },
            _ => return None,
        })
    }
    /// Take the words that name a kind of object.
    fn object_words(&mut self) {
        if self.take().tok == Tok::Word("ct".into()) {
            self.take();
        }
    }

    fn position(&mut self, path: &mut Path, words: &[&str]) -> Result<()> {
        if words.iter().any(|w| self.is_word(w)) {
            let word = self.take();
            let is_index = word.tok == Tok::Word("index".into());
            let (n, at) = self.number()?;
            if is_index { path.index = Some((n, word.at.to(at))) } else { path.handle = Some((n, at)) }
        }
        Ok(())
    }

    fn rule_task(&mut self, verb: Verb) -> Result<Task> {
        let mut path = self.path(true)?;
        if verb == Verb::Replace {
            self.need_word("handle")?;
            path.handle = Some(self.number()?);
        } else {
            self.position(&mut path, &["handle", "position", "index"])?;
        }
        let rule = self.rule()?;
        Ok(Task::Rule(verb, path, rule))
    }

    fn elements_task(&mut self, verb: Verb) -> Result<Task> {
        let path = self.path(true)?;
        let at = self.here();
        let elems = if self.is("$") {
            match self.variable()?.node {
                Node::Set(elems) => elems,
                _ => return Err(Trouble::new(at, "variable does not hold a set")),
            }
        } else if self.is("{") {
            self.set_elements()?
        } else {
            return self.fail("'{' or '$'");
        };
        Ok(Task::Elements(verb, path, elems))
    }

    fn delete_task(&mut self, verb: Verb) -> Result<Task> {
        let word = self.word().to_string();
        let what = match &word[..] {
            "table" => What::Table,
            "chain" => What::Chain,
            "set" => What::Set,
            "map" => What::Map,
            "flowtable" => What::Flowtable,
            "element" => {
                self.take();
                return self.elements_task(verb);
            }
            word => match self.object_kind(word) {
                Some(kind) => What::Object(kind),
                None if word != "rule" => return self.fail(""),
                None => {
                    self.eat_word("rule");
                    let mut path = self.path(true)?;
                    self.need_word("handle")?;
                    path.handle = Some(self.number()?);
                    return Ok(Task::Rule(verb, path, Rule::default()));
                }
            },
        };
        self.object_words();
        let inner = what != What::Table;
        let family = self.family_word();
        // `delete table handle 5`, and `delete chain t handle 5`.
        let mut path = Path { family, ..Path::default() };
        if inner || !self.is_word("handle") {
            path.table = self.name(if inner { NAME } else { "string or last or handle" })?;
        }
        if self.is_word("handle") {
            self.position(&mut path, &["handle"])?;
        } else if inner {
            path.name = self.name("string or last or handle")?;
        }
        if self.is("{") {
            match what {
                // A block with devices takes only them away.
                What::Chain => {
                    let mut chain =
                        Chain { name: path.name.text.clone(), at: path.name.at, ..Chain::default() };
                    self.chain_block(&mut chain)?;
                    return Ok(Task::Chain(verb, path, Box::new(chain)));
                }
                What::Flowtable => {
                    let table = self.flowtable_block(&path.name)?;
                    return Ok(Task::Flowtable(verb, path, table));
                }
                _ => {}
            }
        }
        Ok(Task::One(verb, what, path))
    }

    fn list_task(&mut self, verb: Verb) -> Result<Task> {
        let word = self.word().to_string();
        let all = |what: What| Some((what, false));
        let one = |what: What| Some((what, true));
        let found = match (&word[..], verb) {
            ("ruleset", _) => {
                self.take();
                return Ok(Task::All(verb, What::Ruleset, Path { family: self.family_word(), ..Path::default() }));
            }
            ("tables", Verb::List) => all(What::Table),
            ("chains", Verb::List) => all(What::Chain),
            ("sets", Verb::List) => all(What::Set),
            ("maps", Verb::List) => all(What::Map),
            ("meters", Verb::List) => all(What::Meter),
            ("flowtables", Verb::List) => all(What::Flowtable),
            ("counters", Verb::List | Verb::Reset) => all(What::Object(COUNTER)),
            ("quotas", Verb::List | Verb::Reset) => all(What::Object(QUOTA)),
            ("limits", Verb::List) => all(What::Object(LIMIT)),
            ("secmarks", Verb::List) => all(What::Object(SECMARK)),
            ("synproxys", Verb::List) => all(What::Object(SYNPROXY)),
            ("rules", Verb::Reset) => {
                self.take();
                return self.reset_rules();
            }
            ("hooks", Verb::List) => {
                self.take();
                let mut path = Path { family: self.family_word(), ..Path::default() };
                if self.eat_word("device") {
                    path.name = self.text()?;
                }
                return Ok(Task::All(verb, What::Hooks, path));
            }
            ("ct", Verb::List) => {
                let kind = match self.ahead(1) {
                    Tok::Word(w) => w.clone(),
                    _ => String::new(),
                };
                let plural = [("helpers", HELPER), ("timeout", CT_TIMEOUT), ("expectation", EXPECTATION)];
                if kind == "helper" || !self.is_plural_ct() {
                    match self.object_kind("ct") {
                        Some(kind) => one(What::Object(kind)),
                        None => {
                            self.take();
                            return self.fail("timeout or expectation or helper or helpers");
                        }
                    }
                } else {
                    let found = plural.iter().find(|p| p.0 == kind).map(|p| p.1);
                    self.take();
                    if found.is_none() {
                        return self.fail("timeout or expectation or helper or helpers");
                    }
                    self.take();
                    self.need_word("table")?;
                    let path = self.path(false)?;
                    return Ok(Task::All(verb, What::Object(found.unwrap_or(HELPER)), path));
                }
            }
            ("table", Verb::List | Verb::Flush) => one(What::Table),
            ("chain", Verb::List | Verb::Flush) => one(What::Chain),
            ("set", _) => one(What::Set),
            ("map", _) => one(What::Map),
            ("meter", Verb::List | Verb::Flush) => one(What::Meter),
            ("element", Verb::Reset) => {
                self.take();
                return self.elements_task(Verb::Reset);
            }
            ("flowtable", Verb::List) => one(What::Flowtable),
            ("counter", Verb::List | Verb::Reset) => one(What::Object(COUNTER)),
            ("quota", Verb::List | Verb::Reset) => one(What::Object(QUOTA)),
            ("limit", Verb::List) => one(What::Object(LIMIT)),
            ("secmark", Verb::List) => one(What::Object(SECMARK)),
            ("synproxy", Verb::List) => one(What::Object(SYNPROXY)),
            ("rule", Verb::Reset) => {
                self.take();
                let mut path = self.path(true)?;
                self.need_word("handle")?;
                path.handle = Some(self.number()?);
                return Ok(Task::One(verb, What::Rule, path));
            }
            _ => None,
        };
        let Some((what, is_one)) = found else {
            if self.is_word("rules") {
                return Err(Trouble::new(self.here(), "syntax error, unexpected rules"));
            }
            return self.fail("");
        };
        self.object_words();
        if is_one {
            if verb == Verb::Reset && matches!(what, What::Set | What::Map) {
                let mut path = Path { family: self.family_word(), table: self.name(NAME)?, ..Path::default() };
                path.name = self.name("handle or string or last")?;
                return Ok(Task::One(verb, what, path));
            }
            let path = self.path(what != What::Table)?;
            return Ok(Task::One(verb, what, path));
        }
        let mut path = Path { family: self.family_word(), ..Path::default() };
        // `list counters table inet t`, and `list counters inet t`.
        let is_plain = matches!(what, What::Table | What::Chain | What::Meter);
        if path.family.is_none() && !is_plain && self.eat_word("table") {
            path = self.path(false)?;
        } else if !is_plain && self.tok().is_name() {
            path.table = self.name(NAME)?;
        }
        Ok(Task::All(verb, what, path))
    }
    /// Whether `ct timeout` or the like is followed by `table`, which asks for all of a table.
    fn is_plural_ct(&self) -> bool {
        matches!(self.ahead(1), Tok::Word(w) if w == "helpers")
            || matches!(self.ahead(2), Tok::Word(w) if w == "table")
    }
    fn reset_rules(&mut self) -> Result<Task> {
        let mut path = Path { family: self.family_word(), ..Path::default() };
        if self.eat_word("table") {
            path = self.path(false)?;
        } else if self.eat_word("chain") {
            path = self.path(true)?;
        } else if self.tok().is_name() {
            path.table = self.name(NAME)?;
            if self.tok().is_name() {
                path.name = self.name(NAME)?;
            }
        }
        Ok(Task::All(Verb::Reset, What::Rule, path))
    }

    fn describe(&mut self) -> Result<Task> {
        if let Tok::Word(w) = self.tok() {
            let ends = matches!(self.ahead(1), Tok::End | Tok::Newline | Tok::Sign(";"));
            if ends && !is_keyword(w) {
                let word = w.clone();
                self.take();
                return Ok(Task::DescribeType(word));
            }
        }
        let is_value = matches!(self.word(), "exists" | "missing" | "ecn") || matches!(self.tok(), Tok::Sign("(" | "*"));
        if is_value {
            return self.fail("");
        }
        Ok(Task::Describe(self.primary()?))
    }

    fn monitor(&mut self) -> Result<Task> {
        let events = ["new", "destroy"];
        let whats = ["tables", "chains", "rules", "sets", "elements", "ruleset", "trace"];
        let (mut event, mut what) = (None, None);
        if events.contains(&self.word()) {
            event = Some(self.word().to_string());
            self.take();
        }
        if whats.contains(&self.word()) {
            what = Some(self.word().to_string());
            self.take();
        }
        if event.is_none() && what.is_none() && self.tok().name() == "string" && !matches!(self.word(), "json" | "vm" | "xml") {
            return Err(Trouble::new(self.here(), format!("invalid event {}", self.word())));
        }
        if self.is_word("xml") {
            return Err(Trouble::new(self.here(), "monitor writes rules as text or as JSON: use `monitor json'"));
        }
        // JSON for a virtual machine is JSON.
        if self.eat_word("vm") && !self.is_word("json") {
            return self.fail("json");
        }
        let json = self.eat_word("json");
        Ok(Task::Monitor { event, what, json })
    }

    fn table_block(&mut self, table: &mut Table) -> Result<()> {
        self.block(|p| {
            match p.word() {
                "flags" => {
                    p.take();
                    loop {
                        let flag = p.name("string or last")?;
                        table.flags |= match &flag.text[..] {
                            "dormant" => 1,
                            "owner" => 2,
                            "persist" => 4,
                            other => {
                                return Err(Trouble::new(flag.at, format!("unknown table option {other}")));
                            }
                        };
                        if !p.eat(",") {
                            return Ok(());
                        }
                    }
                }
                "comment" => table.comment = Some(p.comment()?),
                "chain" => {
                    p.take();
                    let name = p.name(NAME)?;
                    let mut chain = Chain { name: name.text, at: name.at, ..Chain::default() };
                    let done = p.chain_block(&mut chain);
                    match table.chains.iter_mut().find(|c| c.name == chain.name) {
                        // A chain that is written twice has the rules of both.
                        Some(known) => {
                            known.rules.append(&mut chain.rules);
                            known.hook = known.hook.take().or(chain.hook);
                            known.policy = known.policy.or(chain.policy);
                            known.comment = known.comment.take().or(chain.comment);
                        }
                        None => table.chains.push(chain),
                    }
                    done?;
                }
                word @ ("set" | "map") => {
                    let is_map = word == "map";
                    p.take();
                    let name = p.name(NAME)?;
                    let mut set = p.set_block(&name, is_map, true)?;
                    set.body_at = name.at;
                    table.sets.push(set);
                }
                "flowtable" => {
                    p.take();
                    let name = p.name(NAME)?;
                    let flowtable = p.flowtable_block(&name)?;
                    table.flowtables.push(flowtable);
                }
                word => {
                    let Some(kind) = p.object_kind(word) else { return p.no_kind() };
                    p.object_words();
                    let name = p.name(NAME)?;
                    let object = p.object(kind, &name)?;
                    table.objects.push(object);
                }
            }
            Ok(())
        })?;
        Ok(())
    }

    fn chain_block(&mut self, chain: &mut Chain) -> Result<()> {
        self.block(|p| {
            match p.word() {
                "type" => chain.hook = Some(p.hook(true)?),
                "policy" => {
                    let start = p.take().at;
                    let policy = match p.word() {
                        "accept" => 1,
                        "drop" => 0,
                        _ if p.is("$") => {
                            let at = p.here();
                            match p.variable()?.node {
                                Node::Symbol(w) if w == "accept" => 1,
                                Node::Symbol(w) if w == "drop" => 0,
                                Node::Verdict(1, _) => 1,
                                Node::Verdict(0, _) => 0,
                                _ => return Err(Trouble::new(at, "invalid policy expression in this context")),
                            }
                        }
                        _ => return p.fail("accept or drop or '$'"),
                    };
                    chain.policy = Some(policy);
                    if !p.last_is_variable(&["accept", "drop"]) {
                        p.take();
                    }
                    chain.policy_at = start.to(p.last);
                }
                "flags" => {
                    p.take();
                    p.need_word("offload")?;
                    chain.flags |= 2;
                }
                "devices" => {
                    let start = p.place_ahead(2);
                    let devices = p.devices()?;
                    let hook = chain.hook.get_or_insert_with(Hook::default);
                    hook.devices = devices;
                    hook.device_at = start.to(p.last);
                }
                "comment" => chain.comment = Some(p.comment()?),
                _ => {
                    let rule = p.rule()?;
                    if matches!(p.tok(), Tok::Newline | Tok::Sign(";")) {
                        chain.rules.push(rule);
                    }
                }
            }
            Ok(())
        })?;
        Ok(())
    }
    /// Whether the current token is no longer one of these words, because a variable stood there.
    fn last_is_variable(&self, words: &[&str]) -> bool {
        !words.contains(&self.word())
    }

    /// `type filter hook input device eth0 priority 0`, or for a flowtable from `hook` on.
    fn hook(&mut self, is_chain: bool) -> Result<Hook> {
        let mut hook = Hook::default();
        let start = self.here();
        if is_chain {
            self.take();
            let kind = self.name("string")?;
            hook.kind = kind.text;
            hook.kind_at = kind.at;
            self.need_word("hook")?;
        } else {
            self.need_word("hook")?;
        }
        let name = self.name("string")?;
        let known = ["prerouting", "input", "forward", "output", "postrouting", "ingress", "egress"];
        let is_known = known.contains(&&name.text[..]);
        hook.hook = name.text;
        hook.name_at = name.at;
        if self.is_word("device") {
            let at = self.take().at;
            if self.is("$") {
                hook.devices = self.device_list()?;
            } else {
                hook.devices.push(self.text()?.text);
            }
            hook.device_at = at.to(self.last);
        } else if self.is_word("devices") {
            let at = self.here();
            hook.devices = self.devices()?;
            hook.device_at = at.to(self.last);
        }
        let at = self.here();
        self.need_word("priority")?;
        self.priority(&mut hook)?;
        hook.priority_at = at.to(self.last);
        hook.at = start.to(self.last);
        if is_chain && !["filter", "nat", "route"].contains(&&hook.kind[..]) {
            return Err(Trouble::new(hook.kind_at, "unknown chain type"));
        }
        if !is_known {
            return Err(Trouble::new(hook.name_at, "unknown chain hook"));
        }
        Ok(hook)
    }
    pub fn priority(&mut self, hook: &mut Hook) -> Result<()> {
        let less = self.eat("-");
        if let Tok::Number(_) = self.tok() {
            let (n, _) = self.number()?;
            hook.priority = if less { (n as i32).wrapping_neg() } else { n as i32 };
            return Ok(());
        }
        let name = if self.is("$") {
            match self.variable()?.node {
                Node::Symbol(text) => text,
                Node::Text(text, _) => text,
                _ => return Err(Trouble::new(self.last, "invalid priority expression in this context")),
            }
        } else {
            self.name("string or last or number or '$'")?.text
        };
        if let Ok(n) = name.parse::<i64>() {
            hook.priority = n as i32;
            return Ok(());
        }
        let mut offset = 0;
        if self.is("+") || self.is("-") {
            let less = self.take().tok == Tok::Sign("-");
            let n = self.number()?.0 as i32;
            offset = if less { n.wrapping_neg() } else { n };
        }
        // `filter - 5` with no space before the number, inside a variable or a string.
        let words: Vec<_> = name.split_whitespace().collect();
        if let [word, sign @ ("+" | "-"), n] = words[..] {
            let n: i32 = n.parse().unwrap_or(0);
            hook.symbol = Some((word.into(), if sign == "-" { -n } else { n }));
            return Ok(());
        }
        hook.symbol = Some((name, offset));
        Ok(())
    }
    /// `devices = { eth0, eth1 }`
    fn devices(&mut self) -> Result<Vec<String>> {
        self.need_word("devices")?;
        self.need("=", "'='")?;
        self.device_list()
    }
    fn device_list(&mut self) -> Result<Vec<String>> {
        if self.is("$") {
            let at = self.here();
            return names_of(&self.variable()?)
                .ok_or_else(|| Trouble::new(at, "invalid device expression in this context"));
        }
        self.need("{", "'{' or '$'")?;
        self.newlines();
        let mut all = Vec::new();
        loop {
            if self.is("$") {
                all.extend(names_of(&self.variable()?).unwrap_or_default());
            } else {
                all.push(self.text()?.text);
            }
            self.newlines();
            if !self.eat(",") {
                break;
            }
            self.newlines();
            if self.is("}") {
                break;
            }
        }
        self.need("}", "comma or '}'")?;
        Ok(all)
    }

    fn flowtable_block(&mut self, name: &Name) -> Result<Flowtable> {
        let mut table = Flowtable { name: name.text.clone(), at: name.at, ..Flowtable::default() };
        let mut devices = Vec::new();
        let start = self.here();
        if !self.is("{") {
            return self.fail("'{'");
        }
        self.block(|p| {
            match p.word() {
                "hook" => table.hook = Some(p.hook(false)?),
                "devices" => devices = p.devices()?,
                "counter" => {
                    p.take();
                    p.is_loose = true;
                    table.flags |= 2;
                }
                "flags" => {
                    p.take();
                    p.need_word("offload")?;
                    table.flags |= 1;
                }
                _ => return p.fail(""),
            }
            Ok(())
        })?;
        if let Some(hook) = &mut table.hook {
            hook.at = start.to(hook.at);
        }
        if !devices.is_empty() {
            table.hook.get_or_insert_with(Hook::default).devices = devices;
        }
        Ok(table)
    }

    /// `is_inside` a table, where a set is called by its name.
    fn set_block(&mut self, name: &Name, is_map: bool, is_inside: bool) -> Result<Set> {
        let mut set = Set { name: name.text.clone(), at: name.at, is_map, ..Set::default() };
        if is_map {
            set.flags |= MAP;
        }
        if !self.is("{") {
            return self.fail("'{'");
        }
        let at = self.block(|p| p.set_line(&mut set))?;
        if set.key.0.is_empty() && set.key_of.is_none() {
            let at = if is_inside { name.at } else { at };
            self.late.push(Trouble::new(at, "set definition does not specify key"));
        }
        set.body_at = at;
        Ok(set)
    }

    fn set_line(&mut self, set: &mut Set) -> Result<()> {
        match self.word() {
            word @ ("type" | "typeof") => {
                let is_type = word == "type";
                self.take();
                let (mut key, mut key_of) = (Ty::default(), None);
                if is_type {
                    key = self.types()?;
                } else {
                    if matches!(self.tok(), Tok::Word(w) if !is_keyword(w)) {
                        return self.fail("");
                    }
                    key_of = Some(self.concat()?);
                }
                if !set.is_map {
                    if !matches!(self.tok(), Tok::Newline | Tok::Sign(";" | "}")) {
                        return self.fail(SEPARATOR);
                    }
                    (set.key, set.key_of) = (key, key_of);
                    return Ok(());
                }
                self.need(":", "colon or .")?;
                if self.is_word("interval") {
                    self.take();
                    set.data_ranges = true;
                }
                if let Some(kind) = self.object_kind(self.word()).filter(|_| {
                    // `ct helper` is a kind of object, and `ct mark` an expression.
                    is_type || !matches!(self.ahead(1), Tok::Word(w) if w != "helper" && w != "timeout" && w != "expectation")
                }) {
                    self.object_words();
                    set.object = kind;
                    set.flags = set.flags & !MAP | OBJECTS;
                    (set.key, set.key_of) = (key, key_of);
                    return Ok(());
                }
                if is_type {
                    set.data = Some(self.types()?);
                } else if self.is_word("verdict") {
                    self.take();
                    set.data = Some(Ty::one(&crate::types::VERDICT, 0));
                } else {
                    set.data_of = Some(self.concat()?);
                }
                (set.key, set.key_of) = (key, key_of);
            }
            "flags" => {
                self.take();
                loop {
                    set.flags |= match self.word() {
                        "constant" => CONSTANT,
                        "interval" => INTERVAL,
                        "timeout" => TIMEOUT,
                        "dynamic" => DYNAMIC,
                        _ => return self.fail("constant or interval or dynamic or timeout"),
                    };
                    self.take();
                    if !self.eat(",") {
                        break;
                    }
                }
                if !matches!(self.tok(), Tok::Newline | Tok::Sign(";")) {
                    return self.fail("newline or semicolon or comma");
                }
            }
            "timeout" => {
                self.take();
                set.timeout = Some(self.span()?);
                set.flags |= TIMEOUT;
            }
            "gc-interval" => {
                self.take();
                set.gc = Some(self.span()?);
            }
            "size" => {
                self.take();
                set.size = Some(self.number()?.0 as u32);
            }
            "policy" => {
                self.take();
                set.policy = Some(match self.word() {
                    "performance" => 0,
                    "memory" => 1,
                    _ => return self.fail("memory or performance"),
                });
                self.take();
            }
            "auto-merge" => {
                self.take();
                set.merge = true;
            }
            "comment" => set.comment = Some(self.comment()?),
            "elements" => {
                self.take();
                self.need("=", "'='")?;
                let at = self.here();
                if !self.is("{") && !self.is("$") {
                    return self.fail("'{' or '$'");
                }
                let mut elems = if self.is("$") {
                    match self.variable()?.node {
                        Node::Set(elems) => elems,
                        _ => return Err(Trouble::new(at, "variable does not hold a set")),
                    }
                } else if self.is("{") && *self.ahead(1) == Tok::Sign("}") {
                    self.take();
                    self.take();
                    Vec::new()
                } else {
                    self.set_elements()?
                };
                set.elems.get_or_insert_with(Vec::new).append(&mut elems);
                set.elems_at = at.to(self.last);
                self.is_loose = true;
            }
            "counter" | "limit" | "quota" | "last" | "ct" => {
                while let Some(stmt) = self.counting()? {
                    set.with.push(stmt);
                }
            }
            _ => return self.fail(""),
        }
        Ok(())
    }

    /// The names of types with periods between them.
    fn types(&mut self) -> Result<Ty> {
        let mut parts = Vec::new();
        loop {
            let word = match self.tok() {
                Tok::Word(w) if !is_keyword(w) || matches!(&w[..], "mark" | "ecn" | "time" | "dscp") => w.clone(),
                _ => return self.fail(""),
            };
            let at = self.take().at;
            let Some(ty) = crate::types::named(&word) else {
                return Err(Trouble::new(at, format!("unknown datatype {word}")));
            };
            parts.push(Part::of(ty));
            if !self.eat(".") {
                return Ok(Ty(parts));
            }
        }
    }

    /// The body of an object with a name.
    fn object(&mut self, kind: u32, name: &Name) -> Result<Object> {
        let mut thing = match kind {
            COUNTER => Thing::Counter { packets: 0, bytes: 0 },
            QUOTA => Thing::Quota(Default::default()),
            LIMIT => Thing::Limit(Default::default()),
            HELPER => Thing::Helper { kind: String::new(), protocol: 0, family: 0 },
            CT_TIMEOUT => Thing::Timeout { protocol: 0, family: 0, policy: Vec::new() },
            SECMARK => Thing::Secmark(String::new()),
            EXPECTATION => Thing::Expectation { protocol: 0, family: 0, port: 0, timeout: 0, size: 0 },
            _ => Thing::Synproxy { mss: 0, wscale: 0, flags: 0 },
        };
        let mut comment = None;
        if self.is("{") {
            // The settings may stand on one line without an end before the brace.
            self.take();
            loop {
                match self.tok() {
                    Tok::Newline | Tok::Sign(";") => {
                        self.take();
                    }
                    Tok::Sign("}") => {
                        self.take();
                        break;
                    }
                    Tok::Word(w) if w == "comment" => comment = Some(self.comment()?),
                    _ => {
                        let done = self.object_line(&mut thing);
                        let done = done.and_then(|()| match self.tok() {
                            Tok::Newline | Tok::Sign(";") => Ok(()),
                            _ if !matches!(kind, HELPER | CT_TIMEOUT | EXPECTATION) => Ok(()),
                            _ => self.fail(SEPARATOR),
                        });
                        match done {
                            Err(trouble) if *self.tok() != Tok::End => self.recover(trouble),
                            other => other?,
                        }
                    }
                }
            }
        } else if matches!(kind, COUNTER | QUOTA | LIMIT | SYNPROXY | SECMARK)
            && !matches!(self.tok(), Tok::End | Tok::Newline | Tok::Sign(";"))
        {
            self.object_line(&mut thing)?;
            while kind == SYNPROXY && matches!(self.tok(), Tok::Word(_)) {
                self.object_line(&mut thing)?;
            }
        } else if matches!(kind, HELPER | CT_TIMEOUT | EXPECTATION) {
            return self.fail("'{'");
        }
        Ok(Object { name: name.text.clone(), at: name.at, thing, comment, handle: 0 })
    }

    fn object_line(&mut self, thing: &mut Thing) -> Result<()> {
        let layer = |p: &mut Self| -> Result<u16> {
            let known = [("ip", 2), ("ip6", 10), ("inet", 1), ("arp", 3), ("bridge", 7), ("netdev", 5)];
            match known.iter().find(|k| k.0 == p.word()) {
                Some(k) => {
                    p.take();
                    Ok(k.1)
                }
                None => p.fail(""),
            }
        };
        let protocol = |p: &mut Self| -> Result<u8> {
            let found = match p.word() {
                "tcp" => 6,
                "udp" => 17,
                _ => return p.fail("tcp or udp"),
            };
            p.take();
            Ok(found)
        };
        match thing {
            Thing::Counter { packets, bytes } => {
                self.need_word("packets")?;
                *packets = self.number()?.0;
                self.need_word("bytes")?;
                *bytes = self.number()?.0;
            }
            Thing::Quota(quota) => *quota = self.quota()?,
            Thing::Limit(limit) => {
                self.need_word("rate")?;
                *limit = self.rate()?;
            }
            Thing::Helper { kind, protocol: number, family } => match self.word() {
                "type" => {
                    self.take();
                    let Tok::Quoted(name) = self.tok().clone() else { return self.fail("quoted string") };
                    self.take();
                    *kind = name;
                    self.need_word("protocol")?;
                    *number = protocol(self)?;
                }
                "l3proto" => {
                    self.take();
                    *family = layer(self)?;
                }
                _ => return self.fail(""),
            },
            Thing::Timeout { protocol: number, family, policy } => match self.word() {
                "protocol" => {
                    self.take();
                    *number = protocol(self)?;
                }
                "l3proto" => {
                    self.take();
                    *family = layer(self)?;
                }
                "policy" => {
                    self.take();
                    self.need("=", "'='")?;
                    self.need("{", "'{'")?;
                    loop {
                        self.newlines();
                        let state = match self.tok().clone() {
                            Tok::Word(w) => Name { text: w, at: self.take().at },
                            _ => return self.fail("string"),
                        };
                        self.need(":", "colon")?;
                        let seconds = if let Tok::Number(_) = self.tok() {
                            self.number()?.0
                        } else {
                            self.span()? / 1000
                        };
                        let Some(at) = timeout_states(*number).iter().position(|s| s.0 == state.text) else {
                            return Err(Trouble::new(state.at, "invalid state for this protocol"));
                        };
                        policy.push((at as u16, seconds as u32));
                        self.newlines();
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.need("}", "comma or '}'")?;
                }
                _ => return self.fail(""),
            },
            Thing::Secmark(text) => *text = self.text()?.text,
            Thing::Expectation { protocol: number, family, port, timeout, size } => match self.word() {
                "protocol" => {
                    self.take();
                    *number = protocol(self)?;
                }
                "dport" => {
                    self.take();
                    *port = self.number()?.0 as u16;
                }
                "timeout" => {
                    self.take();
                    *timeout = self.span()? as u32;
                }
                "size" => {
                    self.take();
                    *size = self.number()?.0 as u8;
                }
                "l3proto" => {
                    self.take();
                    *family = layer(self)?;
                }
                _ => return self.fail(""),
            },
            Thing::Synproxy { mss, wscale, flags } => match self.word() {
                "mss" => {
                    self.take();
                    *mss = self.number()?.0 as u16;
                    *flags |= 1;
                }
                "wscale" => {
                    self.take();
                    *wscale = self.number()?.0 as u8;
                    *flags |= 2;
                }
                "timestamp" => {
                    self.take();
                    *flags |= 8;
                }
                "sack-perm" => {
                    self.take();
                    *flags |= 4;
                }
                _ => return self.fail(""),
            },
            Thing::Unknown(_) => return self.fail(""),
        }
        Ok(())
    }

    /// The statements of a rule, up to its end.
    pub fn rule(&mut self) -> Result<Rule> {
        let start = self.here();
        let mut rule = Rule::default();
        loop {
            match self.tok() {
                Tok::End | Tok::Newline | Tok::Sign(";" | "}") if !rule.stmts.is_empty() => break,
                Tok::Word(w) if w == "comment" && !rule.stmts.is_empty() => {
                    rule.at = start.to(self.last);
                    rule.comment = Some(self.comment()?);
                    return Ok(rule);
                }
                Tok::Word(_) | Tok::Number(_) | Tok::Quoted(_) | Tok::Wild(_) => {}
                Tok::Sign("@" | "(" | "$") => {}
                _ if !rule.stmts.is_empty() => break,
                _ => return self.fail(""),
            }
            let at = self.here();
            let second = self.place_ahead(1);
            let is_long = matches!(self.ahead(1), Tok::Word(w) if w == "to" || w == "flags");
            let act = self.statement()?;
            let end = match &act {
                Act::Queue { .. } if !is_long => at,
                Act::Limit(_) => second,
                Act::Log(..) | Act::Reject(_) | Act::Nat(..) => at,
                _ => self.last,
            };
            rule.stmts.push(Stmt { act, at: at.to(end) });
        }
        rule.at = start.to(self.last);
        Ok(rule)
    }

    /// A chain without a name.
    pub fn nameless(&mut self) -> Result<Expr> {
        let mut rules = Vec::new();
        let at = self.here();
        self.take();
        self.scopes.push(HashMap::new());
        let done = loop {
            match self.tok() {
                Tok::Newline | Tok::Sign(";") => {
                    self.take();
                }
                Tok::Sign("}") => {
                    self.take();
                    break Ok(());
                }
                Tok::End => break self.fail(""),
                _ => match self.within(Self::rule) {
                    Ok(rule) => rules.push(rule),
                    Err(trouble) => break Err(trouble),
                },
            }
        };
        self.scopes.pop();
        done?;
        Ok(Expr::new(Node::Block(rules), at.to(self.last)))
    }
}

/// The names that a variable holds, one or a set of them.
fn names_of(value: &Expr) -> Option<Vec<String>> {
    match &value.node {
        Node::Symbol(name) | Node::Text(name, _) => Some(vec![name.clone()]),
        Node::Set(elems) => {
            let names = elems.iter().map(|e| names_of(&e.key));
            Some(names.collect::<Option<Vec<_>>>()?.into_iter().flatten().collect())
        }
        _ => None,
    }
}

/// The states of a protocol that have a timeout, with the seconds that they have by themselves.
pub fn timeout_states(protocol: u8) -> &'static [(&'static str, u32)] {
    match protocol {
        6 => &[
            ("syn_sent", 120),
            ("syn_recv", 60),
            ("established", 432_000),
            ("fin_wait", 120),
            ("close_wait", 60),
            ("last_ack", 30),
            ("time_wait", 120),
            ("close", 10),
            ("syn_sent2", 120),
            ("retrans", 300),
            ("unack", 300),
        ],
        17 => &[("unreplied", 30), ("replied", 120)],
        _ => &[],
    }
}

/// The files that a pattern matches, in order.
fn matching(pattern: &str) -> Vec<String> {
    let mut found: Vec<String> = vec![if pattern.starts_with('/') { "/".into() } else { String::new() }];
    for part in pattern.split('/').filter(|p| !p.is_empty()) {
        let mut next = Vec::new();
        for folder in &found {
            if !part.contains(['*', '?', '[']) {
                next.push(format!("{folder}{part}/"));
                continue;
            }
            let place = if folder.is_empty() { "." } else { folder };
            let mut names: Vec<String> = std::fs::read_dir(place)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.starts_with('.') || part.starts_with('.'))
                .filter(|n| is_match(part, n))
                .collect();
            names.sort();
            next.extend(names.iter().map(|n| format!("{folder}{n}/")));
        }
        found = next;
    }
    found.iter().map(|p| p.trim_end_matches('/').to_string()).collect()
}

fn is_match(pattern: &str, name: &str) -> bool {
    bu_glob::Pattern::plain(pattern.as_bytes(), bu_glob::Charset::Utf8).matches(name.as_bytes())
}

/// How many letters it takes to turn one word into another.
pub fn distance(a: &str, b: &str) -> usize {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let changed = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = changed.min(row[j] + 1).min(corner + 1);
        }
    }
    row[b.len()]
}
