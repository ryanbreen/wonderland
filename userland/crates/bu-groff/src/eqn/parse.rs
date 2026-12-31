//! The words of an equation, the macros among them, and the tree that they make.
use super::{Macro, State};
use std::rc::Rc;

/// What a part of an equation is, for the space around it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    Ordinary,
    Operator,
    Binary,
    Relation,
    Opening,
    Closing,
    Punctuation,
    Inner,
    Suppress,
}

impl Kind {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "ordinary" => Self::Ordinary,

            "operator" => Self::Operator,
            "binary" => Self::Binary,
            "relation" => Self::Relation,
            "opening" => Self::Opening,
            "closing" => Self::Closing,
            "punctuation" => Self::Punctuation,
            "inner" => Self::Inner,
            "suppress" => Self::Suppress,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// One column, whose rows are set above one another.
#[derive(Clone, Debug)]
pub struct Column {
    pub align: Align,
    /// More room between the rows.
    pub more: i64,
    pub rows: Vec<Tree>,
}

/// A piece of an equation.
#[derive(Clone, Debug)]
pub enum Tree {
    List(Vec<Tree>),
    /// A character, or the name of a special one with its escape, and whether it is set
    /// as a letter.
    Glyph(Rc<str>, Kind, bool),
    /// Text that is set as it is.
    Text(String),
    /// `~`, `^`, or a tab.
    Gap(char),
    Typed(Kind, Box<Tree>),
    Sqrt(Box<Tree>),
    Over(Box<Tree>, Box<Tree>, bool),
    Script {
        base: Box<Tree>,
        sub: Option<Box<Tree>>,
        sup: Option<Box<Tree>>,
    },
    Limits {
        base: Box<Tree>,
        from: Option<Box<Tree>>,
        to: Option<Box<Tree>>,
    },
    Delimited {
        left: Option<String>,
        right: Option<String>,
        inner: Box<Tree>,
    },
    Pile(Column),
    Matrix(Vec<Column>),
    Bar(Box<Tree>),
    Under(Box<Tree>),
    Accent(Box<Tree>, Box<Tree>),
    Below(Box<Tree>, Box<Tree>),
    Prime(Box<Tree>),
    Fat(Box<Tree>),
    Big(Box<Tree>),
    /// Letters and the rest in these fonts.
    Font([Option<String>; 2], Box<Tree>),
    Size(String, Box<Tree>),
    /// To the right and up, in hundredths of an em.
    Moved([i64; 2], Box<Tree>),
    Centered(Box<Tree>),
    Special(String, Box<Tree>),
    Mark(Box<Tree>),
    Lineup(Box<Tree>),
    /// `space`, which belongs to the whole equation.
    Room(i64),
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Word(String),
    Quoted(String),
    Open,
    Close,
    Gap(char),
    End,
}

/// Input that is read: the equation's own, or what a macro stands for.
struct Source {
    text: Vec<char>,
    at: usize,
    /// `$1` means nothing without them.
    arguments: Option<Vec<Rc<str>>>,
    own: bool,
}

/// The words that mean something in their order, except for the names of macros.
const KEYWORDS: &[&str] = &[
    "above",
    "accent",
    "back",
    "bar",
    "big",
    "bold",
    "ccol",
    "chartype",
    "col",
    "copy",
    "cpile",
    "define",
    "delim",
    "down",
    "fat",
    "font",
    "from",
    "fwd",
    "gbfont",
    "gfont",
    "grfont",
    "gsize",
    "ifdef",
    "include",
    "italic",
    "lcol",
    "left",
    "lineup",
    "lpile",
    "mark",
    "matrix",
    "ndefine",
    "nosplit",
    "opprime",
    "over",
    "pile",
    "rcol",
    "right",
    "roman",
    "rpile",
    "sdefine",
    "set",
    "size",
    "smallover",
    "space",
    "special",
    "split",
    "sqrt",
    "sub",
    "sup",
    "tdefine",
    "to",
    "type",
    "uaccent",
    "undef",
    "under",
    "up",
    "vcenter",
];

/// Bounds for input that would never end.
const EXPANSIONS: usize = 20_000;
const SOURCES: usize = 200;
const DEPTH: usize = 200;

type Parsed<T> = Result<T, String>;

pub struct Parser<'a> {
    state: &'a mut State,
    sources: Vec<Source>,
    ahead: Option<Token>,
    expansions: usize,
    depth: usize,
    pub notes: Vec<String>,
}

impl<'a> Parser<'a> {
    pub fn new(state: &'a mut State, text: &str) -> Self {
        Self {
            state,
            sources: vec![Source {
                text: text.chars().collect(),
                at: 0,
                arguments: None,
                own: true,
            }],
            ahead: None,
            expansions: 0,
            depth: 0,
            notes: Vec::new(),
        }
    }

    /// The lines before the place that was reached.
    pub fn line(&self) -> usize {
        let own = self.sources.iter().find(|s| s.own);
        own.map_or(0, |s| {
            let read = &s.text[..s.at.min(s.text.len())];
            read.iter().filter(|c| **c == '\n').count()
        })
    }

    fn push(&mut self, text: &str, arguments: Option<Vec<Rc<str>>>) -> Parsed<()> {
        self.expansions += 1;
        if self.expansions > EXPANSIONS || self.sources.len() > SOURCES {
            return Err("a macro calls itself without an end".into());
        }
        if !self.state.reach.pay(1 + text.len() / 4) {
            return Err("the macros of this page make too much text".into());
        }
        self.sources.push(Source {
            text: text.chars().collect(),
            at: 0,
            arguments,
            own: false,
        });
        Ok(())
    }

    /// The next character. `$1` in a macro is its argument.
    fn peek(&mut self) -> Parsed<Option<char>> {
        loop {
            let Some(source) = self.sources.last_mut() else {
                return Ok(None);
            };
            let Some(&c) = source.text.get(source.at) else {
                if source.own {
                    return Ok(None);
                }
                self.sources.pop();
                continue;
            };
            let next = source.text.get(source.at + 1).and_then(|c| c.to_digit(10));
            match (next.filter(|n| c == '$' && *n > 0), &source.arguments) {
                (Some(n), Some(arguments)) => {
                    source.at += 2;
                    let text = arguments.get(n as usize - 1).cloned();
                    self.push(&text.unwrap_or_default(), None)?;
                }
                _ => return Ok(Some(c)),
            }
        }
    }

    fn take(&mut self) -> Parsed<Option<char>> {
        let c = self.peek()?;
        if c.is_some() {
            if let Some(source) = self.sources.last_mut() {
                source.at += 1;
            }
        }
        Ok(c)
    }

    fn skip_blanks(&mut self) -> Parsed<()> {
        while matches!(self.peek()?, Some(' ' | '\n' | '\r')) {
            self.take()?;
        }
        Ok(())
    }

    /// A word without looking whether it means something.
    fn plain_word(&mut self) -> Parsed<Token> {
        self.skip_blanks()?;
        let depth = self.sources.len();
        Ok(match self.take()? {
            None => Token::End,
            Some('{') => Token::Open,
            Some('}') => Token::Close,
            Some(c @ ('~' | '^' | '\t')) => Token::Gap(c),
            Some('"') => {
                let mut text = String::new();
                loop {
                    match self.take()? {
                        None => return Err("a quotation mark has no other after it".into()),
                        Some('"') => return Ok(Token::Quoted(text)),
                        Some('\\') if self.peek()? == Some('"') => {
                            self.take()?;
                            text.push('"');
                        }
                        Some(c) => text.push(c),
                    }
                }
            }
            Some(c) => {
                let mut text = String::from(c);
                self.escape(c, &mut text)?;
                // A word ends with the macro that it stands in.
                while let Some(c) = self.peek()? {
                    let ends = matches!(c, ' ' | '\n' | '\r' | '{' | '}' | '~' | '^' | '\t' | '"');
                    let called = c == '(' && self.called(&text);
                    if ends || called || self.sources.len() < depth {
                        break;
                    }
                    self.take()?;
                    text.push(c);
                    self.escape(c, &mut text)?;
                }
                Token::Word(text)
            }
        })
    }

    /// Take the name of a special character after its backslash.
    fn escape(&mut self, c: char, text: &mut String) -> Parsed<()> {
        if c != '\\' {
            return Ok(());
        }
        let Some(kind) = self.peek()?.filter(|c| !matches!(c, ' ' | '\n')) else {
            return Ok(());
        };
        self.take()?;
        text.push(kind);
        let count = match kind {
            '(' => 2,
            '[' => usize::MAX,
            _ => 0,
        };
        for _ in 0..count {
            let Some(c) = self.peek()?.filter(|c| *c != '\n') else {
                break;
            };
            self.take()?;
            text.push(c);
            if kind == '[' && c == ']' {
                break;
            }
        }
        Ok(())
    }

    fn called(&self, name: &str) -> bool {
        self.state.macros.get(name).is_some_and(|m| m.called)
    }

    /// The arguments of a macro after its name, up to the parenthesis that closes them.
    fn arguments(&mut self) -> Parsed<Vec<Rc<str>>> {
        self.take()?;
        let mut list = Vec::new();
        let mut text = String::new();
        let mut open = 0;
        loop {
            match self.take()? {
                None => return Err("the arguments of a macro have no ')' after them".into()),
                Some(')') if open == 0 => {
                    list.push(text.as_str().into());
                    return Ok(list);
                }
                Some(',') if open == 0 => {
                    list.push(text.as_str().into());
                    text.clear();
                }
                Some(c) => {
                    match c {
                        '(' => open += 1,
                        ')' => open -= 1,
                        _ => (),
                    }
                    text.push(c);
                }
            }
        }
    }

    /// The next word, after the macros among them have become what they stand for and
    /// commands have been followed.
    fn token(&mut self) -> Parsed<Token> {
        if let Some(token) = self.ahead.take() {
            return Ok(token);
        }
        loop {
            let token = self.plain_word()?;
            let Token::Word(word) = &token else {
                return Ok(token);
            };
            if let Some(Macro { body, called }) = self.state.macros.get(word).cloned() {
                let arguments = if called && self.peek()? == Some('(') {
                    Some(self.arguments()?)
                } else {
                    None
                };
                self.push(&body, arguments)?;
                continue;
            }
            if !self.keyword(word) || !self.command(&word.clone())? {
                return Ok(token);
            }
        }
    }

    fn keyword(&self, word: &str) -> bool {
        KEYWORDS.binary_search(&word).is_ok()
            && !self.state.undefined.iter().any(|name| name == word)
    }

    fn look(&mut self) -> Parsed<Token> {
        let token = self.token()?;
        self.ahead = Some(token.clone());
        Ok(token)
    }

    /// Whether the next word is this keyword, which is then taken.
    fn accept(&mut self, word: &str) -> Parsed<bool> {
        let token = self.token()?;
        let found = matches!(&token, Token::Word(it) if it == word) && self.keyword(word);
        if !found {
            self.ahead = Some(token);
        }
        Ok(found)
    }

    /// A word that is an argument of a command, without its quotation marks.
    fn name(&mut self, of: &str) -> Parsed<String> {
        match self.plain_word()? {
            Token::Word(text) | Token::Quoted(text) => Ok(text),
            _ => Err(format!("'{of}' needs an argument")),
        }
    }

    fn number(&mut self, of: &str) -> Parsed<i64> {
        let text = self.name(of)?;
        let number = text.parse::<i64>().ok().filter(|n| n.abs() <= 1_000_000);
        number.ok_or_else(|| format!("'{of}' needs a number and not '{text}'"))
    }

    /// Text between two characters that are the same.
    fn enclosed(&mut self, of: &str) -> Parsed<String> {
        self.skip_blanks()?;
        let Some(mark) = self.take()? else {
            return Err(format!("'{of}' has nothing after it"));
        };
        let mut text = String::new();
        loop {
            // What `$1` means is settled when the text is used.
            let source = self.sources.last_mut();
            let c = source.and_then(|s| {
                let c = s.text.get(s.at).copied();
                s.at += 1;
                c
            });
            match c {
                None => return Err(format!("'{of}' has no '{mark}' after its text")),
                Some(c) if c == mark => return Ok(text),
                Some(c) => text.push(c),
            }
        }
    }

    /// Follow a command that changes the state. False when the word is none.
    fn command(&mut self, word: &str) -> Parsed<bool> {
        match word {
            "define" | "sdefine" | "tdefine" | "ndefine" => {
                let name = self.name(word)?;
                let body = self.enclosed(word)?;
                let tty = self.state.get("nroff") != 0;
                if (word == "tdefine" && tty) || (word == "ndefine" && !tty) {
                    return Ok(true);
                }
                self.state.undefined.retain(|n| *n != name);
                let called = word != "sdefine";
                let body = body.into();
                self.state.macros.insert(name, Macro { body, called });
            }
            "undef" => {
                let name = self.name(word)?;
                if self.state.macros.remove(&name).is_none() {
                    self.state.undefined.push(name);
                }
            }
            "ifdef" => {
                let name = self.name(word)?;
                let text = self.enclosed(word)?;
                if self.state.macros.contains_key(&name) {
                    let arguments = self.sources.last().and_then(|s| s.arguments.clone());
                    self.push(&text, arguments)?;
                }
            }
            "include" | "copy" => {
                let name = self.name(word)?;
                let text = self
                    .state
                    .reach
                    .read(name.as_ref(), &[])
                    .map_err(|e| format!("can't open '{name}': {}", bu_diag::file_error(&e)))?;
                let text = crate::source::characters(&text);
                let lines = text
                    .lines()
                    .filter(|l| !l.starts_with(".EQ") && !l.starts_with(".EN"));
                let text: Vec<&str> = lines.collect();
                self.push(&(text.join("\n") + "\n"), None)?;
            }
            "set" => {
                let name = self.name(word)?;
                let value = self.number(word)?;
                match super::PARAMETERS.iter().find(|(n, _)| *n == name) {
                    Some((known, _)) => {
                        self.state.parameters.insert(known, value);
                    }
                    None => self.notes.push(format!("there is no parameter '{name}'")),
                }
            }
            "delim" => {
                let text = self.name(word)?;
                let mut chars = text.chars();
                match (&*text, chars.next(), chars.next(), chars.next()) {
                    ("on", ..) => self.state.delimited = self.state.delimiters.is_some(),
                    ("off", ..) => self.state.delimited = false,
                    (_, Some(left), Some(right), None) => {
                        if !self.state.fixed {
                            self.state.delimiters = Some((left, right));
                            self.state.delimited = true;
                        }
                    }
                    _ => return Err("'delim' needs two characters".into()),
                }
            }
            "gfont" => self.state.fonts[0] = self.name(word)?,
            "grfont" => self.state.fonts[1] = self.name(word)?,
            "gbfont" => self.state.fonts[2] = self.name(word)?,
            "gsize" => {
                let size = self.size(word)?;
                self.state.size = Some(size);
            }
            "chartype" => {
                let kind = self.name(word)?;
                let text = self.name(word)?;
                // These two are about the font, and the others about the space around.
                if let "letter" | "digit" = &*kind {
                    for name in glyphs(&text) {
                        self.state.letters.insert(name, kind == "letter");
                    }
                    return Ok(true);
                }
                let kind = Kind::named(&kind).ok_or_else(|| format!("no type is '{kind}'"))?;
                for name in glyphs(&text) {
                    self.state.kinds.insert(name, kind);
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn size(&mut self, of: &str) -> Parsed<String> {
        let text = self.name(of)?;
        let digits = text.trim_start_matches(['+', '-']);
        let signs = text.len() - digits.len();
        let fine = signs <= 1 && digits.len() <= 4 && !digits.is_empty();
        if fine && digits.bytes().all(|b| b.is_ascii_digit()) {
            Ok(text)
        } else {
            Err(format!("'{of}' needs a size and not '{text}'"))
        }
    }

    /// The whole equation, if it has anything to set.
    pub fn parse(&mut self) -> Parsed<Option<Tree>> {
        let list = self.list()?;
        match self.token()? {
            Token::End => Ok((!list.is_empty()).then_some(Tree::List(list))),
            token => Err(format!("{} stands in no place for it", shown(&token))),
        }
    }

    fn list(&mut self) -> Parsed<Vec<Tree>> {
        self.depth += 1;
        if self.depth > DEPTH {
            return Err("the equation is nested too deeply".into());
        }
        let mut list = Vec::new();
        loop {
            match self.look()? {
                Token::End | Token::Close => break,
                Token::Word(word) if self.keyword(&word) && matches!(&*word, "above" | "right") => {
                    break
                }
                _ => list.push(self.item()?),
            }
        }
        self.depth -= 1;
        Ok(list)
    }

    /// `mark`, `lineup`, and then `from` and `to`.
    fn item(&mut self) -> Parsed<Tree> {
        if self.accept("mark")? {
            return Ok(Tree::Mark(Box::new(self.item()?)));
        }
        if self.accept("lineup")? {
            return Ok(Tree::Lineup(Box::new(self.item()?)));
        }
        let base = self.fraction()?;
        let from = if self.accept("from")? {
            Some(Box::new(self.fraction()?))
        } else {
            None
        };
        let to = if self.accept("to")? {
            Some(Box::new(self.fraction()?))
        } else {
            None
        };
        if from.is_none() && to.is_none() {
            return Ok(base);
        }
        let base = Box::new(base);
        Ok(Tree::Limits { base, from, to })
    }

    fn fraction(&mut self) -> Parsed<Tree> {
        let mut tree = self.root()?;
        loop {
            let small = if self.accept("over")? {
                false
            } else if self.accept("smallover")? {
                true
            } else {
                return Ok(tree);
            };
            tree = Tree::Over(Box::new(tree), Box::new(self.root()?), small);
        }
    }

    fn root(&mut self) -> Parsed<Tree> {
        if self.accept("sqrt")? {
            return self.nested(|p| Ok(Tree::Sqrt(Box::new(p.root()?))));
        }
        self.scripts(true)
    }

    /// Run a rule inside another, which may go on only so deep.
    fn nested(&mut self, rule: impl FnOnce(&mut Self) -> Parsed<Tree>) -> Parsed<Tree> {
        self.depth += 1;
        if self.depth > DEPTH {
            return Err("the equation is nested too deeply".into());
        }
        let tree = rule(self);
        self.depth -= 1;
        tree
    }

    /// A piece with its scripts. A subscript leaves a superscript after it to the piece
    /// before, unless `above` is set.
    fn scripts(&mut self, above: bool) -> Parsed<Tree> {
        let base = self.piece()?;
        let sub = if self.accept("sub")? {
            Some(Box::new(self.nested(|p| p.scripts(false))?))
        } else {
            None
        };
        let sup = if above && self.accept("sup")? {
            Some(Box::new(self.nested(|p| p.scripts(true))?))
        } else {
            None
        };
        if sub.is_none() && sup.is_none() {
            return Ok(base);
        }
        let base = Box::new(base);
        Ok(Tree::Script { base, sub, sup })
    }

    /// Something, and the accents after it.
    fn piece(&mut self) -> Parsed<Tree> {
        let mut tree = self.nested(|p| p.simple())?;
        loop {
            let base = Box::new(tree);
            tree = if self.accept("bar")? {
                Tree::Bar(base)
            } else if self.accept("under")? {
                Tree::Under(base)
            } else if self.accept("opprime")? {
                Tree::Prime(base)
            } else if self.accept("accent")? {
                Tree::Accent(base, Box::new(self.nested(|p| p.simple())?))
            } else if self.accept("uaccent")? {
                Tree::Below(base, Box::new(self.nested(|p| p.simple())?))
            } else {
                return Ok(*base);
            };
        }
    }

    fn simple(&mut self) -> Parsed<Tree> {
        let word = match self.token()? {
            Token::Quoted(text) => return Ok(Tree::Text(text)),
            Token::Gap(c) => return Ok(Tree::Gap(c)),
            Token::Open => {
                let list = self.list()?;
                return match self.token()? {
                    Token::Close => Ok(Tree::List(list)),
                    token => Err(format!("{} stands where a '}}' has to", shown(&token))),
                };
            }
            token @ (Token::Close | Token::End) => {
                return Err(format!("{} stands where a term has to", shown(&token)))
            }
            Token::Word(word) => word,
        };
        if !self.keyword(&word) {
            return Ok(self.letters(&word));
        }
        let moved = |of: &mut Self, h: i64, v: i64| -> Parsed<Tree> {
            let n = of.number(&word)?;
            Ok(Tree::Moved([h * n, v * n], Box::new(of.piece()?)))
        };
        Ok(match &*word {
            "fwd" => moved(self, 1, 0)?,
            "back" => moved(self, -1, 0)?,
            "up" => moved(self, 0, 1)?,
            "down" => moved(self, 0, -1)?,
            "fat" => Tree::Fat(Box::new(self.piece()?)),
            "big" => Tree::Big(Box::new(self.piece()?)),
            "vcenter" => Tree::Centered(Box::new(self.piece()?)),
            "roman" => {
                let font = Some(self.state.fonts[1].clone());
                Tree::Font([font.clone(), font], Box::new(self.piece()?))
            }
            "bold" => {
                let font = Some(self.state.fonts[2].clone());
                Tree::Font([font.clone(), font], Box::new(self.piece()?))
            }
            "italic" => {
                let font = Some(self.state.fonts[0].clone());
                Tree::Font([font.clone(), font], Box::new(self.piece()?))
            }
            "font" => {
                let font = Some(self.name(&word)?);
                Tree::Font([font.clone(), font], Box::new(self.piece()?))
            }
            "size" => {
                let size = self.size(&word)?;
                Tree::Size(size, Box::new(self.piece()?))
            }
            "type" => {
                let name = self.name(&word)?;
                let kind = Kind::named(&name).ok_or_else(|| format!("no type is '{name}'"))?;
                Tree::Typed(kind, Box::new(self.piece()?))
            }
            "special" => {
                let name = self.name(&word)?;
                Tree::Special(name, Box::new(self.piece()?))
            }
            "space" => Tree::Room(self.number(&word)?),
            "split" => match self.token()? {
                Token::Quoted(text) => self.letters(&text),
                _ => return Err("'split' needs quoted text".into()),
            },
            "nosplit" => match self.token()? {
                Token::Quoted(text) | Token::Word(text) => Tree::Text(text),
                _ => return Err("'nosplit' needs text".into()),
            },
            "left" => {
                let left = self.delimiter(&word)?;
                let inner = Box::new(Tree::List(self.list()?));
                let right = if self.accept("right")? {
                    self.delimiter("right")?
                } else {
                    None
                };
                Tree::Delimited { left, right, inner }
            }
            "pile" | "cpile" => Tree::Pile(self.column(Align::Center)?),
            "lpile" => Tree::Pile(self.column(Align::Left)?),
            "rpile" => Tree::Pile(self.column(Align::Right)?),
            "matrix" => {
                if self.token()? != Token::Open {
                    return Err("'matrix' needs its columns in braces".into());
                }
                let mut columns = Vec::new();
                loop {
                    let align = match self.token()? {
                        Token::Close => return Ok(Tree::Matrix(columns)),
                        Token::Word(word) => match &*word {
                            "col" | "ccol" => Align::Center,
                            "lcol" => Align::Left,
                            "rcol" => Align::Right,
                            _ => return Err(format!("'{word}' is no column of a matrix")),
                        },
                        token => return Err(format!("{} is no column of a matrix", shown(&token))),
                    };
                    columns.push(self.column(align)?);
                }
            }
            _ => return Err(format!("'{word}' stands in no place for it")),
        })
    }

    /// What stands after `left` or `right`: a character, or the name of one.
    fn delimiter(&mut self, of: &str) -> Parsed<Option<String>> {
        // A brace here is one to print.
        self.skip_blanks()?;
        let brace = self.peek()?.filter(|c| matches!(c, '{' | '}'));
        if let Some(c) = brace {
            self.take()?;
            return Ok(Some(c.into()));
        }
        let text = self.name(of)?;
        Ok(match &*text {
            "nothing" | "" => None,
            _ => Some(text),
        })
    }

    fn column(&mut self, align: Align) -> Parsed<Column> {
        let more = match self.look()? {
            Token::Word(text) => {
                self.ahead = None;
                let number = text.parse::<i64>().ok().filter(|n| n.abs() < 1_000_000);
                number.ok_or_else(|| format!("'{text}' stands where a '{{' has to"))?
            }
            _ => 0,
        };
        match self.token()? {
            Token::Open => (),
            token => return Err(format!("{} stands where a '{{' has to", shown(&token))),
        }
        let mut rows = vec![Tree::List(self.list()?)];
        while self.accept("above")? {
            rows.push(Tree::List(self.list()?));
        }
        match self.token()? {
            Token::Close => Ok(Column { align, more, rows }),
            token => Err(format!("{} stands where a '}}' has to", shown(&token))),
        }
    }

    /// A word that means nothing as its characters.
    fn letters(&self, word: &str) -> Tree {
        let mut list: Vec<Tree> = Vec::new();
        let names = glyphs(word);
        let mut names = names.iter().map(String::as_str).peekable();
        let first = names.peek().copied();
        while let Some(name) = names.next() {
            let name: &str = match name {
                "'" if !list.is_empty() && first != Some("'") => {
                    if let Some(base) = list.pop() {
                        list.push(Tree::Prime(Box::new(base)));
                    }
                    continue;
                }
                "+" => r"\[pl]",
                "-" => r"\[mi]",
                "=" => r"\[eq]",
                "'" => r"\[fm]",
                "<" if names.next_if_eq(&"=").is_some() => r"\[<=]",
                ">" if names.next_if_eq(&"=").is_some() => r"\[>=]",
                name => name,
            };
            let kind = self.state.kinds.get(name).copied().unwrap_or_default();
            let letter = self.state.letters.get(name).copied();
            let letter =
                letter.unwrap_or(name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic());
            list.push(Tree::Glyph(name.into(), kind, letter));
        }
        match list.pop() {
            Some(only) if list.is_empty() => only,
            Some(last) => {
                list.push(last);
                Tree::List(list)
            }
            None => Tree::List(list),
        }
    }
}

/// The characters of a word, with special ones as `\[NAME]`.
fn glyphs(word: &str) -> Vec<String> {
    let mut list = Vec::new();
    let mut rest = word;
    while let Some(c) = rest.chars().next() {
        let (name, length) = if let Some(after) = rest.strip_prefix("\\[") {
            match after.find(']') {
                Some(end) => (rest[..end + 3].to_owned(), end + 3),
                None => (c.to_string(), 1),
            }
        } else if let Some(after) = rest.strip_prefix("\\(") {
            let name: String = after.chars().take(2).collect();
            let length = 2 + name.len();
            (format!(r"\[{name}]"), length)
        } else if c == '\\' {
            let length = rest.chars().take(2).map(char::len_utf8).sum();
            (rest[..length].to_owned(), length)
        } else {
            (c.to_string(), c.len_utf8())
        };
        list.push(name);
        rest = &rest[length..];
    }
    list
}

fn shown(token: &Token) -> String {
    match token {
        Token::Word(text) | Token::Quoted(text) => format!("'{text}'"),
        Token::Open => "'{'".into(),
        Token::Close => "'}'".into(),
        Token::Gap('\t') => "a tab".into(),
        Token::Gap(c) => format!("'{c}'"),
        Token::End => "the end of the equation".into(),
    }
}
