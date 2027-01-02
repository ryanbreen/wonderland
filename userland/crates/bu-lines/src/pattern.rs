//! Vim's regular expressions, as its reference manual describes them (pattern.txt). The
//! first alternative that matches is taken, not the longest, and a pattern can go across
//! lines. A match is looked for by going back over the choices. Each choice is made once at
//! a place, so the work grows with the text and not faster, except with a back reference,
//! which has a limit instead.
use crate::{classes::class, Columns};
use bu_bytes::{ByteSlice, Unit};
use bu_regex::{fold, Regex};
use std::{
    array::from_fn,
    cell::{Cell, RefCell},
    cmp::Ordering,
    collections::HashSet,
    ops::Range,
};

/// The text that a pattern looks at. Lines count from 1.
pub trait Source {
    fn line(&self, row: usize) -> Option<&[u8]>;
    /// Whether the text is one line, so that a newline is one of its characters, and nothing
    /// goes beyond its end.
    fn is_alone(&self) -> bool {
        false
    }
}

/// A line at some row without others around it, or a text that is no line of a file.
pub(crate) struct Alone<'a>(pub &'a [u8], pub usize);

impl Source for Alone<'_> {
    fn line(&self, row: usize) -> Option<&[u8]> {
        (row == self.1).then_some(self.0)
    }
    fn is_alone(&self) -> bool {
        true
    }
}

/// A line, and an offset in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Place {
    pub row: usize,
    pub col: usize,
}

/// A match, and its groups. The first group is all of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub groups: [Option<(Place, Place)>; 10],
    /// Where the pattern itself started, which `\zs` does not move.
    pub began: Place,
}

impl Found {
    pub fn from(&self) -> Place {
        self.groups[0].map_or(self.began, |span| span.0)
    }
    pub fn to(&self) -> Place {
        self.groups[0].map_or(self.began, |span| span.1)
    }
}

/// The text that a selection takes, for `\%V`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Chars(Place, Place),
    Lines(usize, usize),
    /// Lines, and columns on the screen.
    Block((usize, usize), (usize, usize)),
}

/// What a pattern means here and now.
pub struct Context<'a> {
    pub magic: bool,
    pub icase: bool,
    pub smartcase: bool,
    /// What `~` stands for.
    pub replacement: Option<&'a [u8]>,
    pub cursor: Place,
    pub mark: &'a dyn Fn(u8) -> Option<Place>,
    pub area: Option<Area>,
    pub tabstop: crate::Stops,
    pub outer: Outer,
}

type Result<T> = std::result::Result<T, &'static str>;
const OPEN: &str = "Unmatched \\(";
const CLOSE: &str = "Unmatched \\)";
const TOO_BIG: &str = "The pattern is too big";
const TOO_LONG: &str = "The pattern takes too long";
const NOTHING: &str = "A multi follows nothing";
/// Counts are written out, so a pattern has a limit.
const MOST: usize = 100_000;
/// Steps for a pattern with a back reference, on one line.
const MOST_STEPS: usize = 20_000_000;
/// How many steps there are from one look for an interrupt to the next.
const PERIOD: usize = 1 << 12;
/// Nested groups in a pattern.
const DEEPEST: usize = 200;
const START: usize = 20;
const END: usize = 21;
/// Where the groups of `\z(` are, from the first one on.
const OUTER: usize = 22;
const SLOTS: usize = 40;

/// What a pattern of a rule for the colors has to do with others: Vim's reference manual,
/// :syn-ext-match.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Outer {
    #[default]
    No,
    /// `\z(` marks what the other patterns of the rule want again.
    Start,
    /// `\z1` is what that was.
    End,
}

#[derive(Clone, Debug)]
struct Set {
    ranges: Vec<(char, char)>,
    classes: Vec<fn(char) -> bool>,
    bytes: Vec<u8>,
    negate: bool,
    /// Case counts in it, whatever the options say.
    exact: bool,
}

impl Set {
    fn of(ranges: &[(char, char)], negate: bool) -> Self {
        Self {
            ranges: ranges.to_vec(),
            classes: vec![],
            bytes: vec![],
            negate,
            exact: false,
        }
    }
    fn has(&self, unit: Unit, icase: bool) -> bool {
        let found = match unit {
            Unit::Invalid(b) => self.bytes.contains(&b),
            Unit::Scalar(c) => {
                let one = |c: char| self.ranges.iter().any(|&(a, b)| (a..=b).contains(&c));
                self.classes.iter().any(|class| class(c))
                    || one(c)
                    || icase
                        && !self.exact
                        && (one(fold(c))
                            || c.to_uppercase().next().is_some_and(|c| one(c))
                            || c.to_lowercase().next().is_some_and(|c| one(c)))
            }
        };
        found != self.negate
    }
}

#[derive(Clone, Copy, Debug)]
enum Here {
    LineStart,
    LineEnd,
    WordStart,
    WordEnd,
    TextStart,
    TextEnd,
    Area(Option<Area>),
    At(Ordering, Place),
    Row(Ordering, usize),
    Col(Ordering, usize),
    Column(Ordering, usize),
    Never,
}

#[derive(Clone, Debug)]
enum Node {
    Char(Unit),
    /// A set of characters, and whether the end of a line is one of them.
    Set(Set, bool),
    Newline,
    Cat(Vec<Node>),
    Alt(Vec<Node>),
    Group(usize, Box<Node>),
    Repeat(Box<Node>, usize, Option<usize>, bool),
    Here(Here),
    Ahead(Box<Node>, bool),
    /// With how many bytes at most.
    Behind(Box<Node>, bool, usize),
    Atomic(Box<Node>),
    Back(usize),
    /// What `\z(` of another pattern matched.
    Given(usize),
    Slot(usize),
}

#[derive(Debug)]
enum Inst {
    Char(Unit),
    Set(Set, bool),
    Newline,
    /// Try the first, then the second. The number is that of the choice.
    Split(usize, usize, usize),
    Jump(usize),
    Save(usize),
    Here(Here),
    /// The program between here and the place that it names has to match, or not.
    Ahead(bool, usize),
    Behind(bool, usize, usize),
    Atomic(usize),
    Back(usize),
    Given(usize),
    /// Remember where a repeated piece starts, and after an empty one go to the place where
    /// the repeat ends.
    Loop(usize),
    Moved(usize, usize),
    Match,
}

/// A pattern that is ready to look for.
pub struct Pattern {
    program: Vec<Inst>,
    choices: usize,
    loops: usize,
    icase: bool,
    /// A back reference makes what a choice leads to depend on more than the place.
    back: bool,
    moves_start: bool,
    /// It matches only at the start of a line.
    anchored: bool,
    lines: bool,
    /// A pattern that matches wherever this one does, and perhaps elsewhere.
    quick: Option<Regex>,
    tabstop: crate::Stops,
    /// How many steps are left for what the screen shows, which must not keep the keys
    /// waiting.
    left: Cell<usize>,
    /// What a search needs for its choices, for the next one.
    spare: RefCell<Vec<Saved>>,
    /// How many groups of `\z(` there are, and what the last match had in them, or what those
    /// of another pattern had.
    outers: usize,
    outer: RefCell<Vec<Vec<u8>>>,
}

// ----- Reading a pattern -----

/// Where a delimiter ends the pattern that a text starts with, or the end of the text. One
/// in a set, or after a backslash, is a part of the pattern.
pub fn end(text: &[u8], delim: u8, magic: bool) -> usize {
    let mut magic = if magic { Magic::On } else { Magic::Off };
    let mut at = 0;
    while at < text.len() && text[at] != delim {
        let quoted = text[at] == b'\\' && at + 1 < text.len();
        at += usize::from(quoted);
        if quoted {
            magic = Magic::named(text[at]).unwrap_or(magic);
        }
        at += 1;
        if text[at - 1] == b'[' && quoted != matches!(magic, Magic::Very | Magic::On) {
            at += set_end(&text[at..]);
        }
    }
    at
}

/// How long a set is, after its `[`. One without an end goes on to the end of the text.
fn set_end(text: &[u8]) -> usize {
    let mut at = usize::from(text.starts_with(b"^"));
    at += usize::from(text[at..].starts_with(b"]"));
    while at < text.len() {
        at += match &text[at..] {
            [b']', ..] => return at + 1,
            [b'\\', _, ..] => 2,
            [b'[', kind @ (b':' | b'.' | b'='), rest @ ..] => {
                let end = rest.windows(2).position(|w| w == [*kind, b']']);
                end.map_or(1, |end| end + 4)
            }
            _ => 1,
        }
    }
    at
}

/// Where a backslash quotes a character.
pub(crate) fn quoted(text: &[u8], wanted: u8) -> Option<usize> {
    let mut at = 0;
    while at + 1 < text.len() {
        if text[at] == b'\\' {
            if text[at + 1] == wanted {
                return Some(at);
            }
            at += 1;
        }
        at += 1;
    }
    None
}

/// How much is special without a backslash.
#[derive(Clone, Copy, PartialEq)]
enum Magic {
    Very,
    On,
    Off,
    None,
}

impl Magic {
    /// The one that a letter after a backslash turns on.
    fn named(letter: u8) -> Option<Self> {
        Some(match letter {
            b'v' => Magic::Very,
            b'm' => Magic::On,
            b'M' => Magic::Off,
            b'V' => Magic::None,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token {
    Plain(Unit),
    Magic(char),
}

struct Parser<'a> {
    rest: &'a [u8],
    magic: Magic,
    icase: Option<bool>,
    groups: usize,
    outers: usize,
    /// How many groups are open.
    depth: usize,
    nested: usize,
    capital: bool,
    context: &'a Context<'a>,
}

fn alphabetic(c: char) -> bool {
    c.is_ascii_alphabetic()
}
fn identifier(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || ('\u{c0}'..='\u{ff}').contains(&c)
}
fn keyword(c: char) -> bool {
    class(c) > 1
}
fn file_name(c: char) -> bool {
    match u8::try_from(c) {
        Ok(b) if b.is_ascii() => crate::in_name(&b),
        _ => c >= '\u{a0}',
    }
}
fn printable(c: char) -> bool {
    !c.is_control()
}

/// What a backslash and a letter mean.
fn letter(c: char) -> Option<Set> {
    let set = |ranges: &[(char, char)]| Set {
        exact: true,
        ..Set::of(ranges, c.is_ascii_uppercase())
    };
    // With a capital these leave out the digits.
    let class = |class: fn(char) -> bool| {
        let mut set = Set::of(&[], false);
        set.classes.push(class);
        Some(set)
    };
    Some(match c {
        'd' | 'D' => set(&[('0', '9')]),
        'x' | 'X' => set(&[('0', '9'), ('a', 'f'), ('A', 'F')]),
        'o' | 'O' => set(&[('0', '7')]),
        'w' | 'W' => set(&[('0', '9'), ('a', 'z'), ('A', 'Z'), ('_', '_')]),
        'h' | 'H' => set(&[('a', 'z'), ('A', 'Z'), ('_', '_')]),
        'a' | 'A' => set(&[('a', 'z'), ('A', 'Z')]),
        'l' | 'L' => set(&[('a', 'z')]),
        'u' | 'U' => set(&[('A', 'Z')]),
        's' | 'S' => set(&[(' ', ' '), ('\t', '\t')]),
        'i' => return class(identifier),
        'I' => return class(|c| identifier(c) && !c.is_ascii_digit()),
        'k' => return class(keyword),
        'K' => return class(|c| keyword(c) && !c.is_ascii_digit()),
        'f' => return class(file_name),
        'F' => return class(|c| file_name(c) && !c.is_ascii_digit()),
        'p' => return class(printable),
        'P' => return class(|c| printable(c) && !c.is_ascii_digit()),
        _ => return None,
    })
}

fn named(name: &[u8]) -> Option<fn(char) -> bool> {
    Some(match name {
        b"alpha" => alphabetic,
        b"digit" => |c| c.is_ascii_digit(),
        b"alnum" => |c| c.is_ascii_alphanumeric(),
        b"lower" => char::is_lowercase,
        b"upper" => char::is_uppercase,
        b"punct" => |c| c.is_ascii_punctuation(),
        b"space" => |c| matches!(c, ' ' | '\t'..='\r'),
        b"blank" => |c| matches!(c, ' ' | '\t'),
        b"xdigit" => |c| c.is_ascii_hexdigit(),
        b"cntrl" => |c| c.is_ascii_control(),
        b"print" => printable,
        b"graph" => |c| c.is_ascii_graphic(),
        b"return" => |c| c == '\r',
        b"tab" => |c| c == '\t',
        b"escape" => |c| c == '\x1b',
        b"backspace" => |c| c == '\x08',
        b"ident" => identifier,
        b"keyword" => keyword,
        b"fname" => file_name,
        _ => return None,
    })
}

/// Read a number of at most some digits.
fn digits(rest: &mut &[u8], radix: u32, most: usize) -> Option<u32> {
    let is_digit = |b: &&u8| char::from(**b).is_digit(radix);
    let n = rest.iter().take(most).take_while(is_digit).count();
    let text = std::str::from_utf8(&rest[..n]).ok()?;
    let value = u32::from_str_radix(text, radix).ok()?;
    *rest = &rest[n..];
    Some(value)
}

/// A character by its number, after the letter that says how it is written.
fn numbered(kind: u8, rest: &mut &[u8]) -> Option<char> {
    let value = match kind {
        b'd' => digits(rest, 10, 10),
        b'o' => digits(rest, 8, 4),
        b'x' => digits(rest, 16, 2),
        b'u' => digits(rest, 16, 4),
        _ => digits(rest, 16, 8),
    }?;
    char::from_u32(value)
}

impl Parser<'_> {
    fn unit(&mut self) -> Option<Unit> {
        let unit = self.rest.units().next()?;
        self.rest = &self.rest[unit.width()..];
        Some(unit)
    }

    /// The next token. `start` says that a pattern could start here.
    fn token(&mut self, start: bool) -> Option<Token> {
        let unit = self.unit()?;
        let Unit::Scalar(c) = unit else {
            return Some(Token::Plain(unit));
        };
        if c == '\\' {
            let Some(next) = self.unit() else {
                return Some(Token::Plain(unit));
            };
            let Unit::Scalar(c) = next else {
                return Some(Token::Plain(next));
            };
            let special = match self.magic {
                Magic::Very => c.is_ascii_alphanumeric() || c == '_',
                Magic::On => !"^$.*[~".contains(c),
                Magic::Off => !"^$".contains(c),
                // Measured: the backslash makes ^ and $ the ends of a line at every place.
                Magic::None => true,
            };
            return Some(if special {
                Token::Magic(c)
            } else {
                Token::Plain(next)
            });
        }
        let special = match (self.magic, c) {
            (Magic::Very, _) => c.is_ascii() && !c.is_ascii_alphanumeric() && c != '_',
            (Magic::None, _) => false,
            (_, '^') => start,
            (_, '$') => self.at_end(),
            (Magic::On, _) => ".*[~".contains(c),
            (Magic::Off, _) => false,
        };
        Some(if special {
            Token::Magic(c)
        } else {
            Token::Plain(unit)
        })
    }

    /// Whether a branch ends here, which makes `$` the end of a line.
    fn at_end(&self) -> bool {
        matches!(
            self.rest,
            [] | [b'\\', b'|' | b')' | b'&' | b'n', ..] | [b'\\', b'c' | b'C']
        )
    }

    fn peek(&mut self, start: bool) -> Option<Token> {
        let rest = self.rest;
        let token = self.token(start);
        self.rest = rest;
        token
    }

    /// Alternatives, up to the end or a closing parenthesis.
    fn alternatives(&mut self) -> Result<Node> {
        let mut found = vec![self.concats()?];
        while self.peek(false) == Some(Token::Magic('|')) {
            self.token(false);
            found.push(self.concats()?);
        }
        Ok(if found.len() == 1 {
            found.remove(0)
        } else {
            Node::Alt(found)
        })
    }

    /// Pieces with `\&` between them: all have to match at one place, and the last counts.
    fn concats(&mut self) -> Result<Node> {
        let mut all = vec![self.pieces()?];
        while self.peek(false) == Some(Token::Magic('&')) {
            self.token(false);
            let last = all.pop().unwrap_or(Node::Cat(vec![]));
            all.push(Node::Ahead(Box::new(last), true));
            all.push(self.pieces()?);
        }
        Ok(if all.len() == 1 {
            all.remove(0)
        } else {
            Node::Cat(all)
        })
    }

    fn pieces(&mut self) -> Result<Node> {
        let mut pieces = Vec::new();
        let mut start = true;
        loop {
            match self.peek(start) {
                None | Some(Token::Magic('|' | '&')) => break,
                Some(Token::Magic(')')) => {
                    if self.depth == 0 {
                        return Err(CLOSE);
                    }
                    break;
                }
                _ => {}
            }
            let caret = self.peek(start) == Some(Token::Magic('^')) && self.magic != Magic::Very;
            let Some(atom) = self.atom(start)? else {
                // A switch, such as \v or \c.
                continue;
            };
            start = matches!(atom, Node::Newline) || start && matches!(atom, Node::Slot(_));
            // After ^ a star is a star.
            if caret && self.peek(false) == Some(Token::Magic('*')) {
                self.token(false);
                pieces.push(atom);
                let star = self.multi(Node::Char(Unit::Scalar('*')))?;
                pieces.push(star);
                continue;
            }
            let piece = self.multi(atom)?;
            pieces.push(piece);
        }
        Ok(if pieces.len() == 1 {
            pieces.remove(0)
        } else {
            Node::Cat(pieces)
        })
    }

    /// What follows an atom and says how often it comes.
    fn multi(&mut self, atom: Node) -> Result<Node> {
        let rest = self.rest;
        let Some(Token::Magic(c)) = self.token(false) else {
            self.rest = rest;
            return Ok(atom);
        };
        let atom = Box::new(atom);
        let piece = match c {
            '*' => Node::Repeat(atom, 0, None, false),
            '+' => Node::Repeat(atom, 1, None, false),
            '=' | '?' => Node::Repeat(atom, 0, Some(1), false),
            '{' => {
                let lazy = self.eat(b"-");
                let low = self.count()?;
                let comma = self.eat(b",");
                let high = self.count()?;
                if !self.eat(b"}") && !self.eat(b"\\}") {
                    return Err("Syntax error in \\{...}");
                }
                let (low, high) = match (low, high) {
                    (Some(n), None) if !comma => (n, Some(n)),
                    (low, high) => (low.unwrap_or(0), high),
                };
                let (low, high) = match high {
                    Some(high) if high < low => (high, Some(low)),
                    _ => (low, high),
                };
                Node::Repeat(atom, low, high, lazy)
            }
            '@' => {
                let most = self.count()?;
                if self.eat_quoted(b">") {
                    Node::Atomic(atom)
                } else if self.eat_quoted(b"=") {
                    Node::Ahead(atom, true)
                } else if self.eat_quoted(b"!") {
                    Node::Ahead(atom, false)
                } else if self.eat_quoted(b"<=") {
                    Node::Behind(atom, true, most.unwrap_or(usize::MAX))
                } else if self.eat_quoted(b"<!") {
                    Node::Behind(atom, false, most.unwrap_or(usize::MAX))
                } else {
                    return Err("Invalid character after \\@");
                }
            }
            _ => {
                self.rest = rest;
                return Ok(*atom);
            }
        };
        if let Some(Token::Magic('*' | '+' | '=' | '?' | '{' | '@')) = self.peek(false) {
            return Err("Nested multis");
        }
        Ok(piece)
    }

    /// The same where each of the characters can have a backslash. Measured: after \@.
    fn eat_quoted(&mut self, wanted: &[u8]) -> bool {
        let before = self.rest;
        for b in wanted {
            self.eat(b"\\");
            if !self.eat(&[*b]) {
                self.rest = before;
                return false;
            }
        }
        true
    }

    fn eat(&mut self, wanted: &[u8]) -> bool {
        let tail = self.rest.strip_prefix(wanted);
        self.rest = tail.unwrap_or(self.rest);
        tail.is_some()
    }

    fn count(&mut self) -> Result<Option<usize>> {
        if !self.rest.first().is_some_and(u8::is_ascii_digit) {
            return Ok(None);
        }
        let n = digits(&mut self.rest, 10, 10).ok_or(TOO_BIG)?;
        Ok(Some(n as usize))
    }

    fn character(&mut self, unit: Unit) -> Node {
        if let Unit::Scalar(c) = unit {
            self.capital |= c.is_uppercase();
        }
        Node::Char(unit)
    }

    /// The next atom, or nothing for a switch.
    fn atom(&mut self, start: bool) -> Result<Option<Node>> {
        let before = self.rest;
        let Some(token) = self.token(start) else {
            return Ok(None);
        };
        let c = match token {
            Token::Plain(unit) => return Ok(Some(self.character(unit))),
            Token::Magic(c) => c,
        };
        let plain = |c| Node::Char(Unit::Scalar(c));
        Ok(Some(match c {
            '^' => Node::Here(Here::LineStart),
            '$' => Node::Here(Here::LineEnd),
            '<' => Node::Here(Here::WordStart),
            '>' => Node::Here(Here::WordEnd),
            '.' => Node::Set(Set::of(&[], true), false),
            'n' => Node::Newline,
            't' => plain('\t'),
            'e' => plain('\x1b'),
            'r' => plain('\r'),
            'b' => plain('\x08'),
            '[' => match self.set()? {
                Some(set) => set,
                None => plain('['),
            },
            '~' => {
                let text = self.context.replacement.ok_or("No previous substitution")?;
                let mut units = text.units();
                let mut literal = Vec::new();
                while let Some(unit) = units.next() {
                    let quoted = unit == Unit::Scalar('\\');
                    let unit = if quoted { units.next() } else { None }.unwrap_or(unit);
                    literal.push(self.character(unit));
                }
                Node::Cat(literal)
            }
            '(' => {
                self.groups += 1;
                let number = self.groups;
                if number > 9 {
                    return Err("Too many \\(");
                }
                Node::Group(number, Box::new(self.group()?))
            }
            '1'..='9' => {
                let number = c as usize - '0' as usize;
                if number > self.groups {
                    return Err("Illegal back reference");
                }
                Node::Back(number)
            }
            '%' => return self.percent(),
            'z' => match self.unit() {
                Some(Unit::Scalar('s')) => Node::Slot(START),
                Some(Unit::Scalar('e')) => Node::Slot(END),
                Some(Unit::Scalar('(')) => {
                    if self.context.outer != Outer::Start {
                        return Err("E66: \\z( not allowed here");
                    }
                    if self.outers == 9 {
                        return Err("E50: Too many \\z(");
                    }
                    let slot = OUTER + 2 * self.outers;
                    self.outers += 1;
                    let inside = self.group()?;
                    Node::Cat(vec![Node::Slot(slot), inside, Node::Slot(slot + 1)])
                }
                Some(Unit::Scalar(c @ '1'..='9')) => {
                    if self.context.outer != Outer::End {
                        return Err("E67: \\z1 - \\z9 not allowed here");
                    }
                    Node::Given(c as usize - '1' as usize)
                }
                _ => return Err("E68: Invalid character after \\z"),
            },
            '_' => return self.with_newline().map(Some),
            'c' | 'C' => {
                self.icase = Some(c == 'c');
                return Ok(None);
            }
            'v' | 'm' | 'M' | 'V' => {
                self.magic = Magic::named(c as u8).unwrap_or(self.magic);
                return Ok(None);
            }
            'Z' => return Err("\\Z is not supported"),
            '*' if start => plain('*'),
            '*' | '+' | '=' | '?' | '{' | '@' => {
                let _ = before;
                return Err(NOTHING);
            }
            c => match letter(c) {
                Some(set) => Node::Set(set, false),
                None => self.character(Unit::Scalar(c)),
            },
        }))
    }

    fn group(&mut self) -> Result<Node> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return Err(TOO_BIG);
        }
        let inside = self.alternatives()?;
        if self.token(false) != Some(Token::Magic(')')) {
            return Err(OPEN);
        }
        self.depth -= 1;
        Ok(inside)
    }

    /// `\_`: a class or a set that takes the end of a line too.
    fn with_newline(&mut self) -> Result<Node> {
        let Some(Unit::Scalar(c)) = self.unit() else {
            return Err("Invalid use of \\_");
        };
        Ok(match c {
            '^' => Node::Here(Here::LineStart),
            '$' => Node::Here(Here::LineEnd),
            '.' => Node::Set(Set::of(&[], true), true),
            '[' => match self.set()? {
                Some(Node::Set(set, _)) => Node::Set(set, true),
                _ => return Err("Missing ] after \\_["),
            },
            c => Node::Set(letter(c).ok_or("Invalid use of \\_")?, true),
        })
    }

    /// What follows `\%`.
    fn percent(&mut self) -> Result<Option<Node>> {
        const INVALID: &str = "Invalid character after \\%";
        let order = match self.rest.first() {
            Some(b'<') => Ordering::Less,
            Some(b'>') => Ordering::Greater,
            _ => Ordering::Equal,
        };
        if order != Ordering::Equal {
            self.rest = &self.rest[1..];
        }
        let number = match self.rest {
            [b'.', b'l' | b'c' | b'v', ..] => {
                self.rest = &self.rest[1..];
                let cursor = self.context.cursor;
                Some(match self.rest[0] {
                    b'l' => cursor.row,
                    _ => cursor.col + 1,
                })
            }
            _ => self.count()?,
        };
        let Some((&c, rest)) = self.rest.split_first() else {
            return Err(INVALID);
        };
        self.rest = rest;
        if let Some(n) = number {
            return Ok(Some(Node::Here(match c {
                b'l' => Here::Row(order, n),
                b'c' => Here::Col(order, n),
                b'v' => Here::Column(order, n),
                _ => return Err(INVALID),
            })));
        }
        if c == b'\'' {
            let (&name, rest) = self.rest.split_first().ok_or(INVALID)?;
            self.rest = rest;
            let there = (self.context.mark)(name);
            return Ok(Some(Node::Here(match there {
                Some(place) => Here::At(order, place),
                None => Here::Never,
            })));
        }
        if order != Ordering::Equal {
            return Err(INVALID);
        }
        Ok(Some(match c {
            b'(' => {
                self.nested += 1;
                self.group()?
            }
            b'^' => Node::Here(Here::TextStart),
            b'$' => Node::Here(Here::TextEnd),
            b'V' => Node::Here(Here::Area(self.context.area)),
            b'#' => {
                if self.eat(b"=") {
                    // The way that Vim looks for the pattern. The result is the same.
                    self.count()?;
                    return Ok(None);
                }
                Node::Here(Here::At(order, self.context.cursor))
            }
            b'd' | b'o' | b'x' | b'u' | b'U' => {
                let c = numbered(c, &mut self.rest).ok_or(INVALID)?;
                if c == '\n' {
                    return Ok(Some(Node::Newline));
                }
                self.character(Unit::Scalar(c))
            }
            b'[' => {
                let mut atoms = Vec::new();
                loop {
                    if self.eat(b"]") {
                        break;
                    }
                    if self.rest.is_empty() {
                        return Err("Missing ] after \\%[");
                    }
                    atoms.extend(self.atom(false)?);
                }
                if atoms.is_empty() {
                    return Err("Empty \\%[]");
                }
                let optional = |rest: Option<Node>, atom: Node| {
                    let inside = Node::Cat([atom].into_iter().chain(rest).collect());
                    Some(Node::Repeat(Box::new(inside), 0, Some(1), false))
                };
                return Ok(atoms.into_iter().rev().fold(None, optional));
            }
            _ => return Err(INVALID),
        }))
    }

    /// A set, after its `[`. Without an end it is a bracket.
    fn set(&mut self) -> Result<Option<Node>> {
        let mut s = self.rest;
        let mut set = Set::of(&[], false);
        let mut newline = false;
        if let Some(rest) = s.strip_prefix(b"^") {
            set.negate = true;
            s = rest;
        }
        let mut last: Option<char> = None;
        let mut first = true;
        loop {
            let Some(unit) = s.units().next() else {
                return Ok(None);
            };
            let whole = s;
            s = &s[unit.width()..];
            if unit == Unit::Scalar(']') && !std::mem::take(&mut first) {
                break;
            }
            first = false;
            let c = match unit {
                Unit::Invalid(b) => {
                    set.bytes.push(b);
                    last = None;
                    continue;
                }
                Unit::Scalar('-') if last.is_some() && !s.starts_with(b"]") && !s.is_empty() => {
                    let low = last.take().unwrap_or('-');
                    let high = match set_character(&mut s) {
                        Some(SetItem::Char(c)) => c,
                        _ => return Err("Invalid range in a character class"),
                    };
                    if high < low {
                        return Err("Reverse range in a character class");
                    }
                    set.ranges.pop();
                    set.ranges.push((low, high));
                    continue;
                }
                Unit::Scalar('[') if matches!(s.first(), Some(b':' | b'=' | b'.')) => {
                    let kind = s[0];
                    let end = s[1..].windows(2).position(|w| w == [kind, b']']);
                    let name = end.map(|end| &s[1..=end]);
                    let class = name.filter(|_| kind == b':').and_then(named);
                    let one = name.filter(|name| kind != b':' && name.units().count() == 1);
                    if let Some(class) = class {
                        set.classes.push(class);
                        s = &s[name.map_or(0, <[u8]>::len) + 3..];
                        last = None;
                        continue;
                    }
                    match one.and_then(|name| name.units().next()) {
                        Some(Unit::Scalar(c)) => {
                            s = &s[c.len_utf8() + 3..];
                            c
                        }
                        _ => '[',
                    }
                }
                Unit::Scalar('\\') => {
                    s = whole;
                    match set_character(&mut s) {
                        Some(SetItem::Char(c)) => c,
                        Some(SetItem::Newline) => {
                            // Measured: a set of all others does not go on to the next line.
                            match set.negate {
                                true => set.ranges.push(('\n', '\n')),
                                false => newline = true,
                            }
                            last = None;
                            continue;
                        }
                        None => return Ok(None),
                    }
                }
                Unit::Scalar(c) => c,
            };
            self.capital |= c.is_uppercase();
            set.ranges.push((c, c));
            last = Some(c);
        }
        self.rest = s;
        Ok(Some(Node::Set(set, newline)))
    }
}

enum SetItem {
    Char(char),
    Newline,
}

/// A character of a set, which a backslash can stand before.
fn set_character(s: &mut &[u8]) -> Option<SetItem> {
    let unit = s.units().next()?;
    *s = &s[unit.width()..];
    let Unit::Scalar(c) = unit else { return None };
    if c != '\\' {
        return Some(SetItem::Char(c));
    }
    let Some(&next) = s.first() else {
        return Some(SetItem::Char('\\'));
    };
    let tail = &s[1..];
    let c = match next {
        b'n' => {
            *s = tail;
            return Some(SetItem::Newline);
        }
        b'e' => '\x1b',
        b't' => '\t',
        b'r' => '\r',
        b'b' => '\x08',
        b'\\' | b']' | b'^' | b'-' => char::from(next),
        b'd' | b'o' | b'x' | b'u' | b'U' => {
            let mut rest = tail;
            return Some(SetItem::Char(match numbered(next, &mut rest) {
                Some(c) => {
                    *s = rest;
                    c
                }
                None => '\\',
            }));
        }
        _ => return Some(SetItem::Char('\\')),
    };
    *s = tail;
    Some(SetItem::Char(c))
}

// ----- Making a program -----

#[derive(Default)]
struct Compiler {
    program: Vec<Inst>,
    choices: usize,
    loops: usize,
    back: bool,
}

/// Whether a node can match without taking a character.
fn empty(node: &Node) -> bool {
    match node {
        Node::Char(_) | Node::Set(..) | Node::Newline => false,
        Node::Cat(all) => all.iter().all(empty),
        Node::Alt(all) => all.iter().any(empty),
        Node::Group(_, node) | Node::Atomic(node) => empty(node),
        Node::Repeat(node, low, ..) => *low == 0 || empty(node),
        _ => true,
    }
}

/// The most bytes that a node takes, if there is a limit.
fn longest(node: &Node) -> Option<usize> {
    match node {
        // A character has up to 4 bytes in UTF-8.
        Node::Char(_) | Node::Set(..) => Some(4),
        // In a text that is no line of a file it is a character.
        Node::Newline => Some(1),
        Node::Here(_) | Node::Slot(_) => Some(0),
        Node::Ahead(..) | Node::Behind(..) => Some(0),
        Node::Cat(all) => all
            .iter()
            .try_fold(0usize, |sum, node| sum.checked_add(longest(node)?)),
        Node::Alt(all) => all
            .iter()
            .try_fold(0usize, |most, node| Some(most.max(longest(node)?))),
        Node::Group(_, node) | Node::Atomic(node) => longest(node),
        Node::Repeat(node, _, high, _) => longest(node)?.checked_mul((*high)?),
        Node::Back(_) | Node::Given(_) => None,
    }
}

impl Compiler {
    fn add(&mut self, inst: Inst) -> Result<usize> {
        if self.program.len() >= MOST {
            return Err(TOO_BIG);
        }
        self.program.push(inst);
        Ok(self.program.len() - 1)
    }

    fn split(&mut self) -> Result<usize> {
        self.choices += 1;
        self.add(Inst::Split(0, 0, self.choices - 1))
    }

    /// Set where a choice goes: on to the next instruction, and to `other`, which comes
    /// first with `lazy`.
    fn choose(&mut self, at: usize, other: usize, lazy: bool) {
        if let Inst::Split(a, b, _) = &mut self.program[at] {
            (*a, *b) = if lazy {
                (other, at + 1)
            } else {
                (at + 1, other)
            };
        }
    }

    fn enclosed(&mut self, node: &Node, start: Inst) -> Result<()> {
        let at = self.add(start)?;
        self.node(node)?;
        self.add(Inst::Match)?;
        let end = self.program.len();
        match &mut self.program[at] {
            Inst::Ahead(_, next) | Inst::Behind(_, _, next) | Inst::Atomic(next) => *next = end,
            _ => {}
        }
        Ok(())
    }

    fn node(&mut self, node: &Node) -> Result<()> {
        match node {
            Node::Char(unit) => {
                self.add(Inst::Char(*unit))?;
            }
            Node::Set(set, newline) => {
                self.add(Inst::Set(set.clone(), *newline))?;
            }
            Node::Newline => {
                self.add(Inst::Newline)?;
            }
            Node::Cat(all) => all.iter().try_for_each(|node| self.node(node))?,
            Node::Alt(all) => {
                let mut ends = Vec::new();
                for (i, node) in all.iter().enumerate() {
                    if i + 1 == all.len() {
                        self.node(node)?;
                        continue;
                    }
                    let split = self.split()?;
                    self.node(node)?;
                    ends.push(self.add(Inst::Jump(0))?);
                    let next = self.program.len();
                    self.choose(split, next, false);
                }
                let end = self.program.len();
                for at in ends {
                    self.program[at] = Inst::Jump(end);
                }
            }
            Node::Group(number, node) => {
                self.add(Inst::Save(number * 2))?;
                self.node(node)?;
                self.add(Inst::Save(number * 2 + 1))?;
            }
            Node::Repeat(node, low, high, lazy) => {
                for _ in 0..*low {
                    self.node(node)?;
                    if self.program.len() >= MOST {
                        return Err(TOO_BIG);
                    }
                }
                match high {
                    Some(high) => {
                        let mut splits = Vec::new();
                        for _ in *low..*high {
                            splits.push(self.split()?);
                            self.node(node)?;
                        }
                        let end = self.program.len();
                        for at in splits {
                            self.choose(at, end, *lazy);
                        }
                    }
                    None => {
                        let split = self.split()?;
                        let guard = empty(node).then(|| {
                            self.loops += 1;
                            self.loops - 1
                        });
                        if let Some(n) = guard {
                            self.add(Inst::Loop(n))?;
                        }
                        self.node(node)?;
                        let end = self.program.len() + 1 + usize::from(guard.is_some());
                        if let Some(n) = guard {
                            self.add(Inst::Moved(n, end))?;
                        }
                        self.add(Inst::Jump(split))?;
                        self.choose(split, end, *lazy);
                    }
                }
            }
            Node::Here(here) => {
                self.add(Inst::Here(*here))?;
            }
            Node::Ahead(node, wanted) => self.enclosed(node, Inst::Ahead(*wanted, 0))?,
            Node::Behind(node, wanted, most) => {
                // No start that is farther away can lead to the end.
                let most = longest(node).map_or(*most, |longest| longest.min(*most));
                self.enclosed(node, Inst::Behind(*wanted, most, 0))?;
            }
            Node::Atomic(node) => self.enclosed(node, Inst::Atomic(0))?,
            Node::Back(number) => {
                self.back = true;
                self.add(Inst::Back(*number))?;
            }
            Node::Given(number) => {
                self.add(Inst::Given(*number))?;
            }
            Node::Slot(slot) => {
                self.add(Inst::Save(*slot))?;
            }
        }
        Ok(())
    }
}

/// Write an extended regular expression that matches in every line where the node starts a
/// match, no later than the match. Returns false once nothing after it can be said.
fn outline(node: &Node, out: &mut String) -> bool {
    match node {
        Node::Char(Unit::Scalar(c)) => {
            if "\\^$.[]|()*+?{}".contains(*c) {
                out.push('\\');
            }
            out.push(*c);
            // Some terminators do not go into a pattern.
            !matches!(c, '\0' | '\n')
        }
        Node::Char(_) | Node::Back(_) | Node::Given(_) => {
            // Nothing is known, so anything can stand here.
            out.push_str(".*");
            true
        }
        Node::Set(_, true) => {
            out.push_str("()");
            false
        }
        Node::Set(set, false) => {
            let safe = |c: &char| c.is_ascii() && !"]^-[\\\n\0".contains(*c);
            let plain = !set.negate && !set.exact && set.classes.is_empty() && set.bytes.is_empty();
            if plain && set.ranges.iter().all(|(a, b)| safe(a) && safe(b)) {
                out.push('[');
                for (a, b) in &set.ranges {
                    out.push(*a);
                    if a != b {
                        out.push('-');
                        out.push(*b);
                    }
                }
                out.push(']');
            } else {
                // A byte that is no character is not a dot everywhere.
                out.push_str(".?");
            }
            true
        }
        Node::Newline => {
            out.push('$');
            false
        }
        Node::Cat(all) => all.iter().all(|node| outline(node, out)),
        Node::Alt(all) => {
            out.push('(');
            let mut known = true;
            for (i, node) in all.iter().enumerate() {
                if i > 0 {
                    out.push('|');
                }
                out.push_str("()");
                known &= outline(node, out);
            }
            out.push(')');
            known
        }
        Node::Group(_, node) | Node::Atomic(node) => {
            out.push_str("(()");
            let known = outline(node, out);
            out.push(')');
            known
        }
        Node::Repeat(node, low, high, _) => {
            let mut inside = String::new();
            if !outline(node, &mut inside) {
                if *low > 0 {
                    out.push_str(&inside);
                }
                return false;
            }
            out.push_str("(()");
            out.push_str(&inside);
            out.push_str(match (low, high) {
                (0, Some(1)) => ")?",
                (0, _) => ")*",
                (1, Some(1)) => ")",
                _ => ")+",
            });
            true
        }
        Node::Here(Here::LineStart) => {
            out.push('^');
            true
        }
        Node::Here(Here::LineEnd) => {
            out.push('$');
            true
        }
        Node::Here(_) | Node::Ahead(..) | Node::Behind(..) | Node::Slot(_) => true,
    }
}

// ----- Looking for a match -----

enum Saved {
    /// Go on from here if the last choice fails.
    Choice(usize, Place),
    Slot(usize, Option<Place>),
    Loop(usize, Option<Place>),
}

struct Machine<'a> {
    pattern: &'a Pattern,
    text: &'a dyn Source,
    slots: [Option<Place>; SLOTS],
    loops: Vec<Option<Place>>,
    steps: usize,
    /// What `Source::is_alone` says of the text.
    alone: bool,
}

/// Whether a character goes on top of the one before it.
pub(crate) fn is_mark(unit: Unit) -> bool {
    matches!(unit, Unit::Scalar(c) if !c.is_ascii() && !c.is_control() && bu_locale::wcwidth(c) == 0)
}

/// The choices that failed at a place. The first line's are bits, as most patterns stay
/// on one line.
#[derive(Default)]
struct Failed {
    steps: usize,
    row: usize,
    width: usize,
    bits: Vec<u64>,
    others: HashSet<(usize, Place)>,
}

impl Failed {
    /// Take note of a choice, and say whether it was made at this place before. A short
    /// search does not need this.
    fn again(&mut self, choice: usize, place: Place, machine: &Machine<'_>) -> bool {
        self.steps += 1;
        if self.steps < 128 {
            return false;
        }
        if self.bits.is_empty() {
            self.row = place.row;
            self.width = machine.line(place.row).len() + 1;
            let bits = self.width.saturating_mul(machine.pattern.choices);
            self.bits = vec![0; bits / 64 + 1];
            machine.pattern.pay(bits / 64);
        }
        if place.row != self.row {
            return !self.others.insert((choice, place));
        }
        let at = choice * self.width + place.col;
        let (word, bit) = (at / 64, 1 << (at % 64));
        let before = self.bits[word] & bit != 0;
        self.bits[word] |= bit;
        before
    }
}

impl<'a> Machine<'a> {
    fn line(&self, row: usize) -> &'a [u8] {
        self.text.line(row).unwrap_or_default()
    }

    fn next(&self, place: Place) -> Option<(Unit, Place)> {
        let unit = self.line(place.row)[place.col..].units().next()?;
        let col = place.col + unit.width();
        Some((unit, Place { col, ..place }))
    }

    /// A place after what goes on top of the character before it.
    fn past_marks(&self, mut place: Place) -> Place {
        if self.line(place.row).get(place.col).is_none_or(u8::is_ascii) {
            return place;
        }
        while let Some((_, after)) = self.next(place).filter(|(unit, _)| is_mark(*unit)) {
            place = after;
        }
        place
    }

    /// The start of the next line, from the end of one. The last line has an end too.
    fn below(&self, place: Place) -> Option<Place> {
        let line = self.text.line(place.row)?;
        (place.col == line.len() && !self.alone).then_some(Place {
            row: place.row + 1,
            col: 0,
        })
    }

    fn same(&self, a: Unit, b: Unit) -> bool {
        a == b || self.pattern.icase && a.equal(b, |a, b| fold(a) == fold(b))
    }

    fn holds(&self, here: Here, place: Place) -> bool {
        let line = self.line(place.row);
        let class_at = |col: usize| match line[col..].units().next() {
            Some(Unit::Scalar(c)) => class(c),
            Some(Unit::Invalid(_)) => 1,
            None => 0,
        };
        let before = || match line[..place.col].units().next_back() {
            Some(Unit::Scalar(c)) => class(c),
            Some(Unit::Invalid(_)) => 1,
            None => 0,
        };
        let columns = Columns {
            tabstop: self.pattern.tabstop,
            list: false,
        };
        let column = |place: Place| columns.width(&line[..place.col]);
        match here {
            Here::LineStart => place.col == 0,
            Here::LineEnd => place.col == line.len(),
            Here::WordStart => {
                let kind = class_at(place.col);
                kind > 1 && before() != kind
            }
            Here::WordEnd => {
                let kind = before();
                kind > 1 && class_at(place.col) != kind
            }
            Here::TextStart => place.row == 1 && place.col == 0,
            Here::TextEnd => place.col == line.len() && self.text.line(place.row + 1).is_none(),
            Here::Area(None) | Here::Never => false,
            Here::Area(Some(area)) => match area {
                Area::Chars(from, to) => (from..=to).contains(&place),
                Area::Lines(from, to) => (from..=to).contains(&place.row),
                Area::Block((top, bottom), (left, right)) => {
                    (top..=bottom).contains(&place.row) && (left..=right).contains(&column(place))
                }
            },
            Here::At(order, there) => place.cmp(&there) == order,
            Here::Row(order, n) => place.row.cmp(&n) == order,
            Here::Col(order, n) => (place.col + 1).cmp(&n) == order,
            Here::Column(order, n) => (column(place) + 1).cmp(&n) == order,
        }
    }

    /// Run the program from an instruction. With a target the match has to end there.
    /// Choices that failed before at a place are not made again.
    fn run(
        &mut self,
        start: usize,
        from: Place,
        target: Option<Place>,
        failed: &mut Failed,
    ) -> Result<Option<Place>> {
        let mut saved = self.pattern.spare.take();
        saved.clear();
        let result = self.run_with(start, from, target, failed, &mut saved);
        if saved.capacity() < 4096 {
            self.pattern.spare.replace(saved);
        }
        result
    }
    fn run_with(
        &mut self,
        start: usize,
        from: Place,
        target: Option<Place>,
        failed: &mut Failed,
        saved: &mut Vec<Saved>,
    ) -> Result<Option<Place>> {
        let pattern = self.pattern;
        let (mut pc, mut place) = (start, from);
        loop {
            self.steps += 1;
            if self.steps.is_multiple_of(PERIOD) {
                pattern.look_up()?;
                pattern.pay(PERIOD);
                if pattern.back && self.steps > MOST_STEPS {
                    return Err(TOO_LONG);
                }
            }
            let ok = match &pattern.program[pc] {
                // A mark alone stands for the character that has it.
                Inst::Char(wanted) if pc == start && is_mark(*wanted) => {
                    let mut at = place;
                    let mut has = false;
                    while let Some((unit, after)) = self.next(at) {
                        if at != place && !is_mark(unit) {
                            break;
                        }
                        has |= self.same(*wanted, unit);
                        at = after;
                    }
                    place = at;
                    has
                }
                Inst::Char(wanted) => match self.next(place) {
                    Some((unit, after)) if self.same(*wanted, unit) => {
                        place = after;
                        // Measured: a character with a mark on it is another one.
                        self.past_marks(after) == after
                            || matches!(pattern.program[pc + 1], Inst::Char(unit) if is_mark(unit))
                    }
                    _ => false,
                },
                Inst::Set(set, newline) => match self.next(place) {
                    Some((unit, after)) if set.has(unit, pattern.icase) => {
                        place = self.past_marks(after);
                        true
                    }
                    Some((Unit::Scalar('\n'), after)) if *newline && self.alone => {
                        place = after;
                        true
                    }
                    None if *newline => self.go_below(&mut place),
                    _ => false,
                },
                Inst::Newline if self.alone => match self.next(place) {
                    Some((Unit::Scalar('\n'), after)) => {
                        place = after;
                        true
                    }
                    _ => false,
                },
                Inst::Newline => self.go_below(&mut place),
                Inst::Split(first, second, choice) => {
                    if !pattern.back && failed.again(*choice, place, self) {
                        false
                    } else {
                        saved.push(Saved::Choice(*second, place));
                        pc = *first;
                        continue;
                    }
                }
                Inst::Jump(to) => {
                    pc = *to;
                    continue;
                }
                Inst::Save(slot) => {
                    saved.push(Saved::Slot(*slot, self.slots[*slot]));
                    self.slots[*slot] = Some(place);
                    true
                }
                Inst::Here(here) => self.holds(*here, place),
                Inst::Loop(n) => {
                    saved.push(Saved::Loop(*n, self.loops[*n]));
                    self.loops[*n] = Some(place);
                    true
                }
                Inst::Moved(n, end) => {
                    if self.loops[*n] == Some(place) {
                        pc = *end;
                        continue;
                    }
                    true
                }
                Inst::Ahead(wanted, next) => {
                    let slots = self.slots;
                    let found = self
                        .run(pc + 1, place, None, &mut Failed::default())?
                        .is_some();
                    self.keep(slots, found && *wanted, saved);
                    if found == *wanted {
                        pc = *next;
                        continue;
                    }
                    false
                }
                Inst::Behind(wanted, most, next) => {
                    let slots = self.slots;
                    let found = self.behind(pc + 1, place, *most)?;
                    self.keep(slots, found && *wanted, saved);
                    if found == *wanted {
                        pc = *next;
                        continue;
                    }
                    false
                }
                Inst::Atomic(next) => {
                    let slots = self.slots;
                    let found = self.run(pc + 1, place, None, &mut Failed::default())?;
                    self.keep(slots, found.is_some(), saved);
                    if let Some(end) = found {
                        place = end;
                        pc = *next;
                        continue;
                    }
                    false
                }
                Inst::Back(number) => self.go_over(*number, &mut place),
                Inst::Given(number) => self.go_over_given(*number, &mut place),
                Inst::Match => {
                    if target.is_none_or(|target| target == place) {
                        return Ok(Some(place));
                    }
                    false
                }
            };
            if ok {
                pc += 1;
                continue;
            }
            loop {
                match saved.pop() {
                    Some(Saved::Choice(at, there)) => {
                        (pc, place) = (at, there);
                        break;
                    }
                    Some(Saved::Slot(slot, old)) => self.slots[slot] = old,
                    Some(Saved::Loop(n, old)) => self.loops[n] = old,
                    None => return Ok(None),
                }
            }
        }
    }

    /// After a piece that ran by itself, keep its groups, or those from before it. If what
    /// follows fails, those from before it come back.
    fn keep(&mut self, before: [Option<Place>; SLOTS], keep: bool, saved: &mut Vec<Saved>) {
        if !keep {
            self.slots = before;
            return;
        }
        for (slot, old) in before.into_iter().enumerate() {
            if self.slots[slot] != old {
                saved.push(Saved::Slot(slot, old));
            }
        }
    }

    fn go_below(&self, place: &mut Place) -> bool {
        match self.below(*place) {
            Some(below) => {
                *place = below;
                true
            }
            None => false,
        }
    }

    /// Go over the text that a group matched, if it comes again here.
    fn go_over(&self, number: usize, place: &mut Place) -> bool {
        let (Some(mut at), Some(end)) = (self.slots[number * 2], self.slots[number * 2 + 1]) else {
            // A group that took no part matches nothing.
            return true;
        };
        while at < end {
            let (wanted, unit) = (self.next(at), self.next(*place));
            match (wanted, unit) {
                (Some((a, after)), Some((b, on))) if self.same(a, b) => (at, *place) = (after, on),
                (None, None) => {
                    let (Some(after), Some(on)) = (self.below(at), self.below(*place)) else {
                        return false;
                    };
                    (at, *place) = (after, on);
                }
                _ => return false,
            }
        }
        true
    }

    /// Go over what `\z(` of another pattern matched, if it is here.
    fn go_over_given(&self, number: usize, place: &mut Place) -> bool {
        let given = self.pattern.outer.borrow();
        let text = given.get(number).map_or(&[][..], Vec::as_slice);
        text.units().all(|wanted| match self.next(*place) {
            Some((unit, after)) if self.same(wanted, unit) => {
                *place = after;
                true
            }
            _ => false,
        })
    }

    /// Whether something that ends here matches, from the nearest start on back to the
    /// start of the line before.
    fn behind(&mut self, start: usize, place: Place, most: usize) -> Result<bool> {
        let mut from = place;
        let mut taken = 0;
        let mut failed = Failed::default();
        loop {
            let found = self.run(start, from, Some(place), &mut failed)?;
            if found.is_some() {
                return Ok(true);
            }
            let line = self.line(from.row);
            match line[..from.col].units().next_back() {
                Some(unit) => {
                    from.col -= unit.width();
                    taken += unit.width();
                }
                None if from.row == place.row
                    && from.row > 1
                    && self.pattern.lines
                    && !self.alone =>
                {
                    from.row -= 1;
                    from.col = self.line(from.row).len();
                }
                None => return Ok(false),
            }
            if taken > most {
                return Ok(false);
            }
        }
    }
}

impl Pattern {
    pub fn new(text: &[u8], icase: Option<bool>, context: &Context<'_>) -> Result<Self> {
        let mut parser = Parser {
            rest: text,
            magic: if context.magic { Magic::On } else { Magic::Off },
            icase: None,
            groups: 0,
            outers: 0,
            depth: 0,
            nested: 0,
            capital: false,
            context,
        };
        let node = parser.alternatives()?;
        if !parser.rest.is_empty() {
            return Err(CLOSE);
        }
        let smart = context.icase && !(context.smartcase && parser.capital);
        let icase = parser.icase.or(icase).unwrap_or(smart);
        let mut compiler = Compiler::default();
        compiler.node(&node)?;
        compiler.add(Inst::Match)?;
        let mut text = String::new();
        outline(&node, &mut text);
        let options = bu_regex::Options {
            icase,
            ..bu_regex::Options::default()
        };
        // One that matches nothing at all says nothing about a line.
        let quick = Regex::new(&text, options)
            .ok()
            .filter(|re| re.is_match_bytes(b"") == Ok(false));
        let has = |wanted: fn(&Inst) -> bool| compiler.program.iter().any(wanted);
        Ok(Self {
            moves_start: has(|inst| matches!(inst, Inst::Save(START))),
            lines: has(|inst| matches!(inst, Inst::Newline | Inst::Set(_, true))),
            anchored: matches!(compiler.program[0], Inst::Here(Here::LineStart)),
            program: compiler.program,
            choices: compiler.choices,
            loops: compiler.loops,
            back: compiler.back,
            icase,
            quick,
            tabstop: context.tabstop,
            left: Cell::new(usize::MAX),
            spare: RefCell::default(),
            outers: parser.outers,
            outer: RefCell::default(),
        })
    }

    /// Whether it has groups for others.
    pub(crate) fn has_outer(&self) -> bool {
        self.outers > 0
    }
    /// What the groups of `\z(` had in the last match.
    pub(crate) fn outer(&self) -> Vec<Vec<u8>> {
        self.outer.borrow().clone()
    }
    /// What `\z1` and its relatives are from now on.
    pub(crate) fn give_outer(&self, texts: &[Vec<u8>]) {
        self.outer.borrow_mut().clone_from(&texts.to_vec());
    }
    /// How many steps are left of a limit.
    pub(crate) fn left(&self) -> usize {
        self.left.get()
    }

    /// Stop with an error after some work, for a search whose result only shows.
    pub fn limit(&self, steps: usize) {
        self.left.set(steps);
    }

    fn pay(&self, steps: usize) {
        self.left.set(self.left.get().saturating_sub(steps));
    }

    /// Whether a search can go on.
    fn look_up(&self) -> Result<()> {
        if crate::interrupted() {
            return Err("Interrupted");
        }
        if self.left.get() == 0 {
            return Err(TOO_LONG);
        }
        Ok(())
    }

    /// Whether a match can go on to the next line.
    pub fn takes_lines(&self) -> bool {
        self.lines
    }

    /// The first match that starts in a line at an offset or after it. `\zs` can move
    /// where it starts, but not where it is looked for.
    pub fn find(&self, text: &dyn Source, row: usize, col: usize) -> Result<Option<Found>> {
        self.search(text, row, col)
    }

    /// The bytes of the first match in a line, which has no other lines around it.
    pub fn find_in(&self, line: &[u8], row: usize) -> Result<Option<Range<usize>>> {
        let found = self.search(&Alone(line, row), row, 0)?;
        Ok(found.map(|found| found.from().col..found.to().col))
    }

    /// The first match in a text from an offset on. The text can have newlines, and has no other
    /// lines around it.
    pub(crate) fn find_text(&self, text: &[u8], from: usize) -> Result<Option<Found>> {
        self.search(&Alone(text, 1), 1, from)
    }

    fn search(&self, text: &dyn Source, row: usize, col: usize) -> Result<Option<Found>> {
        self.look_up()?;
        let alone = text.is_alone();
        let Some(line) = text.line(row) else {
            return Ok(None);
        };
        self.pay(8 + (line.len() - col.min(line.len())) / 64);
        // Most lines have nothing, which this says at less cost than what follows.
        let quick = |col| match &self.quick {
            Some(_) if col > line.len() => Ok(None),
            // The line itself has the newlines.
            Some(_) if alone && self.lines => Ok(Some(col..col)),
            Some(quick) => {
                let hit = quick.find_at_bytes(line, col).map_err(|_| TOO_LONG)?;
                // A match has all of a character with its marks, which the quick look does not
                // know, and a byte that is no character fits a set of all others, which it does
                // not know either. It passed no more than what is before the end of its match
                // and the character there, so a text with many matches is looked at once.
                let passed = hit
                    .as_ref()
                    .map_or(line.len(), |hit| line.len().min(hit.end + 4));
                let passed = &line[col..passed];
                let no_text = |e: std::str::Utf8Error| e.error_len().is_some();
                let odd = || std::str::from_utf8(passed).is_err_and(no_text);
                let marks = !passed.is_ascii() && (odd() || passed.units().any(is_mark));
                Ok(if marks { Some(col..col) } else { hit })
            }
            None => Ok(Some(col..col)),
        };
        let Some(mut hit) = quick(col)? else {
            return Ok(None);
        };
        let mut machine = Machine {
            pattern: self,
            text,
            slots: [None; SLOTS],
            loops: vec![None; self.loops],
            steps: 0,
            alone,
        };
        let mut failed = Failed::default();
        while hit.start <= line.len() {
            let col = hit.start;
            let began = Place { row, col };
            if let Some(end) = machine.run(0, began, None, &mut failed)? {
                let from = machine.slots[START].unwrap_or(began);
                let to = machine.slots[END].unwrap_or(end).max(from);
                let slots = &machine.slots;
                let mut groups = from_fn(|n| slots[n * 2].zip(slots[n * 2 + 1]));
                groups[0] = Some((from, to));
                if self.outers > 0 {
                    // Only what is in one line counts.
                    let text = |n: usize| {
                        let (from, to) = slots[OUTER + 2 * n].zip(slots[OUTER + 2 * n + 1])?;
                        let line = text.line(from.row).filter(|_| from.row == to.row)?;
                        line.get(from.col..to.col).map(<[u8]>::to_vec)
                    };
                    let texts = (0..self.outers).map(|n| text(n).unwrap_or_default());
                    *self.outer.borrow_mut() = texts.collect();
                }
                return Ok(Some(Found { groups, began }));
            }
            if self.anchored {
                break;
            }
            machine.slots.fill(None);
            machine.loops.fill(None);
            let Some(unit) = line[col..].units().next() else {
                break;
            };
            let after = Place {
                row,
                col: col + unit.width(),
            };
            match quick(machine.past_marks(after).col)? {
                Some(next) => hit = next,
                None => break,
            }
        }
        Ok(None)
    }

    /// The first match that is at an offset of a line or after it, where `\zs` puts it.
    pub fn find_from(&self, text: &dyn Source, row: usize, col: usize) -> Result<Option<Found>> {
        if !self.moves_start {
            return self.find(text, row, col);
        }
        let mut at = 0;
        while let Some(found) = self.find(text, row, at)? {
            if found.from() >= (Place { row, col }) {
                return Ok(Some(found));
            }
            let line = text.line(row).unwrap_or_default();
            let Some(unit) = line[found.began.col..].units().next() else {
                break;
            };
            at = found.began.col + unit.width();
        }
        Ok(None)
    }
}
