//! Pattern matching for grep -P in UTF-8, or in bytes as in the C locale,
//! where a byte is the character with its number. Syntax follows pcre2pattern
//! and pcre2syntax. The classes and word boundaries know ASCII alone, unless the pattern
//! starts with (*UCP).
//! Match offsets are bytes. Reuse a compiled pattern across records.
#![forbid(unsafe_code)]
use bu_bytes::Charset;
use std::{cell::Cell, fmt, ops::Range, sync::OnceLock};

mod behind;
pub mod class;
mod folds;
mod outline;
mod parse;
mod properties;
mod run;
mod straight;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Syntax(&'static str),
    InvalidOffset,
    Limit,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Syntax(s) => s,
            Self::InvalidOffset => "invalid UTF-8 start offset",
            Self::Limit => "exceeded PCRE's backtracking limit",
        })
    }
}
impl std::error::Error for Error {}

type Result<T> = std::result::Result<T, Error>;
#[derive(Clone, Copy, Default)]
struct Flags {
    i: bool,
    m: bool,
    s: bool,
    x: bool,
    /// Spaces and tabs in a class count for nothing either.
    xx: bool,
    /// Only a group with a name captures.
    named: bool,
    /// A name can have two groups.
    twice: bool,
    ungreedy: bool,
    /// ASCII letters have no other case outside ASCII.
    restrict: bool,
    /// Whether \d, \s, \w, the POSIX classes, and those of digits hold ASCII alone.
    ascii: [bool; 5],
}

type Branches = Vec<Vec<Piece>>;
struct Piece {
    atom: Atom,
    min: usize,
    max: usize,
    lazy: bool,
    memo: Option<usize>,
}
enum Atom {
    Char(class::Set),
    Invalid(u8),
    /// Any single byte.
    Byte,
    /// The end of a line, which may be one of ASCII alone.
    Newline(bool),
    Cluster(class::Clusters),
    Anchor(char, bool),
    /// Whether a word starts or ends here, or not, for these characters of a word.
    Edge(bool, class::Set),
    /// Whether a character cluster starts or ends here, or not.
    Seam(bool, class::Clusters),
    Reset,
    /// What the first of these groups that matched has.
    Ref(Vec<usize>, class::Fold),
    Group(Branches, Option<usize>),
    Atomic(Branches),
    Look(Look),
    /// The first branch where the condition holds, and otherwise the second, if there is one.
    Cond(Condition, Branches),
    /// The pattern of a group, or the whole one for 0.
    Call(usize),
    Verb(Verb),
}
struct Look {
    positive: bool,
    branches: Branches,
    /// How far to go back for each branch, which is known once all groups are.
    behind: Option<OnceLock<Vec<Behind>>>,
    /// Whether nothing goes back into it once it matched.
    settled: bool,
}
/// How far a branch of a lookbehind goes back: over a least and a greatest number of characters,
/// or, without a limit, to the nearest place where its text can start.
enum Behind {
    Within(usize, usize),
    Nearest(run::Way),
}
enum Condition {
    Group(Vec<usize>),
    /// Whether a call of one of these groups, or any call, is going on.
    Called(Option<Vec<usize>>),
    Always(bool),
    Define,
    Look(Box<Look>),
}
/// What controls the way back after a failure, as in pcre2pattern(3).
enum Verb {
    Accept,
    Fail,
    Commit,
    Prune,
    Then,
    Skip(Option<Box<[u8]>>),
    Mark(Box<[u8]>),
}

/// The character that a unit of the text is, if it is one.
fn character(unit: bu_bytes::Unit, charset: Charset) -> Option<char> {
    match unit {
        bu_bytes::Unit::Invalid(b) if charset == Charset::Bytes => Some(char::from(b)),
        _ => unit.scalar(),
    }
}

/// A compiled pattern. Matching uses a bounded backtracking stack.
pub struct Regex {
    charset: Charset,
    branches: Branches,
    /// The same, if a search never has to go back in it.
    straight: Option<straight::Straight>,
    groups: usize,
    /// How many repeats keep the places where their exit was tried.
    loops: usize,
    /// The groups that have names, by their numbers.
    names: Vec<(usize, String)>,
    // Mandatory literal, with its other cases, and maximum bytes before it.
    required: Option<(class::Set, usize)>,
    /// The bytes that a match can start with, if it cannot be empty.
    starts: Option<Box<[bool; 256]>>,
    /// The only one of them.
    lone: Option<u8>,
    /// Whether a search may start at the first character that can match.
    optimize: bool,
    /// Whether there is a call, a condition, or a verb, and whether there is a verb.
    special: bool,
    verbs: bool,
    /// Where an empty match does not count.
    not_empty: Empty,
    /// The room for the places of a match, from a search that needs them no more.
    spare: Cell<Captures>,
}
#[derive(Clone, Copy, PartialEq)]
enum Empty {
    Nowhere,
    AtStart,
    Anywhere,
}
/// How to read a pattern, beside what it says itself.
#[derive(Clone, Copy)]
pub struct Options {
    pub charset: Charset,
    pub icase: bool,
    /// Whether the pattern has to match the whole text.
    pub whole: bool,
}
/// The steps for a search, beside a few for each byte of the text.
pub const DEFAULT_LIMIT: usize = 10_000_000;
pub type Captures = Vec<Option<Range<usize>>>;
fn limit(text: &[u8]) -> usize {
    DEFAULT_LIMIT.saturating_add(text.len().saturating_mul(16))
}
impl Regex {
    pub fn new(pattern: &str) -> Result<Self> {
        Self::new_bytes(pattern.as_bytes())
    }
    pub fn new_bytes(pattern: &[u8]) -> Result<Self> {
        Self::in_charset(pattern, Charset::Utf8)
    }
    pub fn in_charset(pattern: &[u8], charset: Charset) -> Result<Self> {
        Self::with_options(
            pattern,
            Options {
                charset,
                icase: false,
                whole: false,
            },
        )
    }
    pub fn with_options(pattern: &[u8], options: Options) -> Result<Self> {
        parse::compile(pattern, options, false)
    }
    /// The same as Oniguruma reads it: a lookbehind can have any length, \y is a place between two
    /// character clusters, and after (*UCP) the classes have the properties of Unicode Technical
    /// Standard 18.
    pub fn with_any_lookbehind(pattern: &[u8], options: Options) -> Result<Self> {
        parse::compile(pattern, options, true)
    }
    pub fn group_count(&self) -> usize {
        self.groups
    }
    /// The groups that have names, by their numbers.
    pub fn named_groups(&self) -> &[(usize, String)] {
        &self.names
    }
    pub fn find(&self, text: &str) -> Result<Option<Range<usize>>> {
        self.find_bytes(text.as_bytes())
    }
    pub fn find_bytes(&self, text: &[u8]) -> Result<Option<Range<usize>>> {
        self.find_at_bytes(text, 0)
    }
    pub fn find_at(&self, text: &str, offset: usize) -> Result<Option<Range<usize>>> {
        self.find_at_bytes(text.as_bytes(), offset)
    }
    pub fn find_at_bytes(&self, text: &[u8], offset: usize) -> Result<Option<Range<usize>>> {
        self.search_bytes(text, offset, limit(text))
    }
    pub fn find_with_limit(&self, text: &str, steps: usize) -> Result<Option<Range<usize>>> {
        self.find_with_limit_bytes(text.as_bytes(), steps)
    }
    pub fn find_with_limit_bytes(&self, text: &[u8], steps: usize) -> Result<Option<Range<usize>>> {
        self.search_bytes(text, 0, steps)
    }
    pub fn search(&self, text: &str, offset: usize, steps: usize) -> Result<Option<Range<usize>>> {
        self.search_bytes(text.as_bytes(), offset, steps)
    }
    pub fn search_bytes(
        &self,
        text: &[u8],
        offset: usize,
        steps: usize,
    ) -> Result<Option<Range<usize>>> {
        Ok(self.execute(text, offset, steps)?.and_then(|mut v| {
            let whole = v[0].take();
            self.spare.set(v);
            whole
        }))
    }
    pub fn is_match(&self, text: &str) -> Result<bool> {
        self.is_match_bytes(text.as_bytes())
    }
    pub fn is_match_bytes(&self, text: &[u8]) -> Result<bool> {
        Ok(self.find_bytes(text)?.is_some())
    }
    pub fn captures(&self, text: &str) -> Result<Option<Captures>> {
        self.captures_bytes(text.as_bytes())
    }
    pub fn captures_bytes(&self, text: &[u8]) -> Result<Option<Captures>> {
        self.captures_at_bytes(text, 0)
    }
    pub fn captures_at(&self, text: &str, offset: usize) -> Result<Option<Captures>> {
        self.captures_at_bytes(text.as_bytes(), offset)
    }
    pub fn captures_at_bytes(&self, text: &[u8], offset: usize) -> Result<Option<Captures>> {
        self.execute(text, offset, limit(text))
    }
    fn execute(&self, text: &[u8], offset: usize, steps: usize) -> Result<Option<Captures>> {
        self.searches(text).execute(offset, steps)
    }
    /// A text to search more than once.
    pub fn searches<'a>(&'a self, text: &'a [u8]) -> Searches<'a> {
        Searches { regex: self, text, regions: Cell::default() }
    }
    /// The pair indicates whether this UTF-8 chunk includes the record start and end.
    pub fn find_in_chunk(
        &self,
        text: &str,
        offset: usize,
        edges: (bool, bool),
    ) -> Result<Option<Range<usize>>> {
        if !text.is_char_boundary(offset) {
            return Err(Error::InvalidOffset);
        }
        Ok(
            run::search(self, text.as_bytes(), offset, limit(text.as_bytes()), edges, &Cell::default())?
                .and_then(|mut v| v[0].take()),
        )
    }
}

/// One text, in which one search comes after another. What \y had to look at for one of them, the next ones know.
pub struct Searches<'a> {
    regex: &'a Regex,
    text: &'a [u8],
    regions: Cell<(usize, usize)>,
}
impl Searches<'_> {
    fn execute(&self, offset: usize, steps: usize) -> Result<Option<Captures>> {
        if !self.regex.charset.is_boundary(self.text, offset) {
            return Err(Error::InvalidOffset);
        }
        run::search(self.regex, self.text, offset, steps, (true, true), &self.regions)
    }
    /// The first match that starts at OFFSET or later.
    pub fn captures_at(&self, offset: usize) -> Result<Option<Captures>> {
        self.execute(offset, limit(self.text))
    }
    /// The longest match that starts at OFFSET or later, and the first of those that are as long.
    pub fn longest_at(&self, offset: usize) -> Result<Option<Captures>> {
        if !self.regex.charset.is_boundary(self.text, offset) {
            return Err(Error::InvalidOffset);
        }
        run::longest(self.regex, self.text, offset, limit(self.text), &self.regions)
    }
}
