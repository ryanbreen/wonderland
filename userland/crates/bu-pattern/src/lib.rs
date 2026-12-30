//! Patterns in the syntax that the documentation of Rust's `regex` describes, for programs whose
//! originals take that syntax. The search is the one of `bu-regex`, by the first way to match.
#![forbid(unsafe_code)]
use bu_bytes::Charset;
use bu_pcre::class::others;
use bu_regex::{
    tree::{Cases, Options, Tree, Words},
    Union, WordEdges,
};
use std::ops::Range;

mod bytes;
mod parse;
mod sets;
#[cfg(test)]
mod tests;

pub use bu_regex::{
    tree::{Assert, Tree as Parts},
    Captures,
};
pub use sets::in_word;

/// What the flags of a pattern say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flags {
    /// `i`: letters stand for all their cases.
    pub icase: bool,
    /// `m`: `^` and `$` see the lines of the text.
    pub lines: bool,
    /// `s`: a dot takes an LF too.
    pub dot_all: bool,
    /// `U`: repeats are lazy, and those with a `?` are not.
    pub swap: bool,
    /// `u`: characters are those of Unicode, and not bytes.
    pub unicode: bool,
    /// `x`: spaces and comments count for nothing.
    pub verbose: bool,
    /// `R`: lines end at a CR and an LF.
    pub crlf: bool,
}
impl Default for Flags {
    fn default() -> Self {
        Self {
            icase: false,
            lines: false,
            dot_all: false,
            swap: false,
            unicode: true,
            verbose: false,
            crlf: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub message: &'static str,
    /// The characters of the pattern that it is about, by their numbers.
    pub spans: Vec<Range<usize>>,
    /// The syntax of Perl has this.
    pub perl: bool,
}

impl Error {
    /// The lines that say where in PATTERN it is.
    pub fn explain(&self, pattern: &str) -> String {
        let marks = |from: usize, line: &str| -> String {
            let width = line.chars().count();
            // An empty span is about the place where more should be.
            let has = |span: &Range<usize>, at| span.contains(&at) || *span == (at..at);
            let hit = |at: usize| self.spans.iter().any(|span| has(span, at));
            let row: String = (from..=from + width)
                .map(|at| if hit(at) { '^' } else { ' ' })
                .collect();
            row.trim_end().to_string()
        };
        let mut out = String::from("regex parse error:\n");
        if pattern.contains('\n') {
            let rule = "~".repeat(79);
            let (mut from, count) = (0, pattern.split('\n').count());
            let width = count.to_string().len();
            out += &format!("{rule}\n");
            for (i, line) in pattern.split('\n').enumerate() {
                out += &format!("{:>width$}: {line}\n", i + 1);
                let row = marks(from, line);
                if !row.is_empty() {
                    out += &format!("{}{row}\n", " ".repeat(width + 2));
                }
                from += line.chars().count() + 1;
            }
            out += &format!("{rule}\n");
        } else {
            out += &format!("    {pattern}\n    {}\n", marks(0, pattern));
        }
        out += &format!("error: {}", self.message);
        out
    }
}

/// A pattern that was read.
pub struct Parsed {
    pub tree: Tree,
    /// The names of groups, with their numbers.
    pub names: Vec<(u32, String)>,
    pub groups: u32,
    /// Some letter stands for itself, and one of them is a capital.
    pub literal: bool,
    pub capital: bool,
    /// A flag says that lines end at a CR and an LF.
    pub crlf: bool,
    options: Options,
}

const UNICODE: WordEdges = WordEdges::Of(Words(sets::in_word));
const ASCII: WordEdges = WordEdges::Of(Words(sets::in_ascii_word));

pub fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let all = others(c).chain([c]);
    let small = |c: &char| (!c.is_ascii_lowercase(), *c);
    all.min_by_key(small).unwrap_or(c)
}
pub fn cases(c: char) -> Vec<char> {
    [c].into_iter().chain(others(c)).collect()
}

/// What stands around a pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Around {
    Nothing,
    /// No part of a word is before it, and none after it.
    Words,
    /// It has a whole line.
    Lines,
}

impl Parsed {
    /// Read PATTERN, where FLAGS hold until it changes them.
    pub fn new(pattern: &str, flags: Flags) -> Result<Self, Error> {
        parse::read(pattern, flags)
    }

    /// Whether each letter of the tree stands for all its cases. Otherwise it stands for itself.
    pub fn folds(&self) -> bool {
        self.options.cases.is_some()
    }
    /// Whether it is about bytes and not about characters.
    pub fn is_bytes(&self) -> bool {
        self.options.charset == Charset::Bytes
    }

    /// A program for this, where LINES says that the text has more than one of them.
    pub fn compile(self, around: Around, lines: bool) -> Result<Matcher, bu_regex::Error> {
        let ends = match (around, lines) {
            (Around::Nothing, _) => None,
            (Around::Words, _) => Some((Assert::AfterNonWord, Assert::BeforeNonWord)),
            (Around::Lines, true) => Some((Assert::LineStart, Assert::LineEnd)),
            (Around::Lines, false) => Some((Assert::TextStart, Assert::TextEnd)),
        };
        let tree = match ends {
            Some((start, end)) => {
                Tree::Concat(vec![Tree::Assert(start), self.tree, Tree::Assert(end)])
            }
            None => self.tree,
        };
        let options = Options {
            newline: lines,
            ..self.options
        };
        Ok(Matcher {
            bytes: options.charset == Charset::Bytes,
            union: tree.compile(options)?,
            names: self.names,
            groups: self.groups as usize,
        })
    }
}

/// The options of a pattern with letters that stand for all their cases.
fn options(bytes: bool, icase: bool, unicode_words: bool) -> Options {
    Options {
        charset: if bytes {
            Charset::Bytes
        } else {
            Charset::Utf8
        },
        words: if unicode_words { UNICODE } else { ASCII },
        cases: icase.then_some(Cases { fold, all: cases }),
        newline: false,
    }
}

/// A compiled pattern.
pub struct Matcher {
    union: Union,
    names: Vec<(u32, String)>,
    groups: usize,
    bytes: bool,
}

impl Matcher {
    /// The search itself.
    pub fn union(&self) -> &Union {
        &self.union
    }
    /// Whether it is about bytes and not about characters.
    pub fn is_bytes(&self) -> bool {
        self.bytes
    }
    pub fn groups(&self) -> usize {
        self.groups
    }
    /// The number of the group with this name.
    pub fn group(&self, name: &str) -> Option<usize> {
        let entry = self.names.iter().find(|entry| entry.1 == name)?;
        Some(entry.0 as usize)
    }
}

/// PATTERN with a backslash before each character that has a meaning.
pub fn escape(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    for c in pattern.chars() {
        if r"\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
