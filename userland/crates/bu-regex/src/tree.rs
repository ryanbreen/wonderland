//! Programs for syntaxes that are read elsewhere, where the first way to match is the one that
//! counts: the leftmost start, then the order of alternatives, and each repeat as long as it can
//! be, or as short if it is lazy.
use super::{
    compile::{Bracket, Inst, Item, Prog, MAX_INSTS},
    needles::Needles,
    Error, Regex, Union, WordEdges,
};
use bu_bytes::{Charset, Unit};

pub use super::compile::Assert;

/// Which characters are in words.
#[derive(Debug, Clone, Copy)]
pub struct Words(pub fn(char) -> bool);
// The contexts of a program differ in all but this.
impl PartialEq for Words {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for Words {}
impl std::hash::Hash for Words {
    fn hash<H: std::hash::Hasher>(&self, _: &mut H) {}
}

/// Which characters are cases of one letter.
#[derive(Clone, Copy)]
pub struct Cases {
    /// The one that stands for all of them, a small letter of ASCII if there is one.
    pub fold: fn(char) -> char,
    /// All of them, and the character itself.
    pub all: fn(char) -> Vec<char>,
}

/// An expression. Where bytes are characters, each is the character with its number.
#[derive(Debug, Clone, PartialEq)]
pub enum Tree {
    Empty,
    Char(char),
    /// A character in one of these ranges, which are in order and have places between them.
    /// Without a range, nothing matches.
    Set(Vec<(char, char)>),
    Assert(Assert),
    /// The group with this number, from 1.
    Group(u32, Box<Tree>),
    Concat(Vec<Tree>),
    Alternate(Vec<Tree>),
    Repeat {
        tree: Box<Tree>,
        min: u32,
        max: Option<u32>,
        greedy: bool,
    },
}

#[derive(Clone, Copy)]
pub struct Options {
    pub charset: Charset,
    pub words: WordEdges,
    /// Each character of the expression stands for all its cases. A set has them already.
    pub cases: Option<Cases>,
    /// The assertions about lines see those in the text.
    pub newline: bool,
}

struct Emitter {
    prog: Prog,
    sets: Vec<Vec<(char, char)>>,
}

const HIGH: char = '\u{80}';

impl Emitter {
    fn emit(&mut self, inst: Inst) -> Result<usize, Error> {
        if self.prog.insts.len() >= MAX_INSTS {
            return Err(Error::Limit);
        }
        self.prog.insts.push(inst);
        Ok(self.prog.insts.len() - 1)
    }
    fn here(&self) -> u32 {
        self.prog.insts.len() as u32
    }
    fn unit(&self, c: char) -> Unit {
        match u8::try_from(c) {
            Ok(b) if b >= 128 && self.prog.charset == Charset::Bytes => Unit::Invalid(b),
            _ => Unit::Scalar(c),
        }
    }

    fn set(&mut self, runs: &[(char, char)]) -> Result<(), Error> {
        let index = match self.sets.iter().position(|known| known == runs) {
            Some(index) => index,
            None => {
                self.sets.push(runs.to_vec());
                let bracket = bracket(runs, self.prog.charset);
                self.prog.brackets.push(bracket);
                self.sets.len() - 1
            }
        };
        self.emit(Inst::Bracket(index as u32)).map(|_| ())
    }

    /// A branch at AT to what follows it and to what comes next now.
    fn branch(&mut self, at: usize, greedy: bool) {
        let (on, out) = (at as u32 + 1, self.here());
        self.prog.insts[at] = match greedy {
            true => Inst::Split(on, out),
            false => Inst::Split(out, on),
        };
    }

    fn tree(&mut self, tree: &Tree) -> Result<(), Error> {
        match tree {
            Tree::Empty => {}
            Tree::Char(c) => {
                self.emit(Inst::Rune(self.unit(*c)))?;
            }
            Tree::Set(runs) => match runs[..] {
                [(lo, hi)] if lo == hi && self.prog.cases.is_none() => {
                    self.emit(Inst::Rune(self.unit(lo)))?;
                }
                [('\0', char::MAX)] => {
                    self.emit(Inst::Any)?;
                }
                [('\0', '\t'), ('\u{b}', char::MAX)] => {
                    self.emit(Inst::AnyButNewline)?;
                }
                _ => self.set(runs)?,
            },
            Tree::Assert(assert) => {
                self.emit(Inst::Assert(*assert))?;
            }
            Tree::Group(number, tree) => {
                self.emit(Inst::Save(2 * number))?;
                self.tree(tree)?;
                self.emit(Inst::Save(2 * number + 1))?;
            }
            Tree::Concat(trees) => {
                for tree in trees {
                    self.tree(tree)?;
                }
            }
            Tree::Alternate(trees) => {
                let mut exits = Vec::new();
                for (i, tree) in trees.iter().enumerate() {
                    if i + 1 == trees.len() {
                        self.tree(tree)?;
                        break;
                    }
                    let at = self.emit(Inst::Match)?;
                    self.tree(tree)?;
                    exits.push(self.emit(Inst::Match)?);
                    self.branch(at, true);
                }
                let end = self.here();
                for exit in exits {
                    self.prog.insts[exit] = Inst::Jmp(end);
                }
            }
            Tree::Repeat {
                tree,
                min,
                max,
                greedy,
            } => self.repeat(tree, *min, *max, *greedy)?,
        }
        Ok(())
    }

    fn repeat(
        &mut self,
        mut tree: &Tree,
        mut min: u32,
        max: Option<u32>,
        greedy: bool,
    ) -> Result<(), Error> {
        // A star of a star is one star. Thousands of them in a row would take long otherwise.
        while let Tree::Repeat {
            tree: inside,
            min: least @ 0..=1,
            max: most,
            greedy: same,
        } = tree
        {
            if max.is_some() || min > 1 || *most == Some(0) || *same != greedy {
                break;
            }
            (tree, min) = (inside, min * least);
        }
        let start = self.prog.insts.len();
        for _ in 1..min {
            self.tree(tree)?;
            // Many rounds of nothing are one.
            if self.prog.insts.len() == start {
                return Ok(());
            }
        }
        let Some(max) = max else {
            let empty = tree.can_be_empty();
            if empty {
                self.prog.rounds = 1;
            }
            if min == 0 && !empty {
                let at = self.emit(Inst::Match)?;
                self.tree(tree)?;
                self.emit(Inst::Jmp(at as u32))?;
                self.branch(at, greedy);
                return Ok(());
            }
            // Rounds without text would end the loop before the way out of it has its turn.
            let skip = if min == 0 {
                Some(self.emit(Inst::Match)?)
            } else {
                None
            };
            let round = self.here();
            self.tree(tree)?;
            let out = self.here() + 1;
            self.emit(match greedy {
                true => Inst::Split(round, out),
                false => Inst::Split(out, round),
            })?;
            if let Some(at) = skip {
                self.branch(at, greedy);
            }
            return Ok(());
        };
        if min > 0 {
            self.tree(tree)?;
        }
        let mut exits = Vec::new();
        for _ in min..max {
            exits.push(self.emit(Inst::Match)?);
            let before = self.prog.insts.len();
            self.tree(tree)?;
            if self.prog.insts.len() == before {
                break;
            }
        }
        for at in exits {
            self.branch(at, greedy);
        }
        Ok(())
    }
}

/// The set with these ranges.
fn bracket(runs: &[(char, char)], charset: Charset) -> Bracket {
    // Say of one that has all characters outside ASCII what it has not.
    let rest = match runs.last() {
        Some(&(lo, char::MAX)) if lo <= HIGH && charset == Charset::Utf8 => complement(runs),
        _ => Vec::new(),
    };
    let negate = !rest.is_empty();
    let runs = if negate { &rest[..] } else { runs };
    let items = if runs.len() > 8 {
        vec![Item::Runs(runs.to_vec())]
    } else {
        let one = |&(lo, hi): &(char, char)| match lo == hi && charset == Charset::Utf8 {
            true => Item::Scalar(lo),
            false => Item::Range(lo, hi),
        };
        runs.iter().map(one).collect()
    };
    Bracket { negate, items }
}

/// The ranges between RUNS, which are in order.
pub fn complement(runs: &[(char, char)]) -> Vec<(char, char)> {
    let mut rest = Vec::new();
    let mut next = Some('\0');
    for &(lo, hi) in runs {
        if let Some(start) = next.filter(|&start| start < lo) {
            rest.extend(before(lo).map(|end| (start, end)));
        }
        next = after(hi);
    }
    rest.extend(next.map(|start| (start, char::MAX)));
    rest
}
fn before(c: char) -> Option<char> {
    match c {
        '\0' => None,
        '\u{e000}' => Some('\u{d7ff}'),
        _ => char::from_u32(c as u32 - 1),
    }
}
/// The character that comes next.
pub fn after(c: char) -> Option<char> {
    match c {
        '\u{d7ff}' => Some('\u{e000}'),
        _ => char::from_u32(c as u32 + 1),
    }
}

impl Tree {
    /// Whether it can match without any text.
    pub fn can_be_empty(&self) -> bool {
        match self {
            Self::Empty | Self::Assert(_) => true,
            Self::Char(_) | Self::Set(_) => false,
            Self::Group(_, tree) => tree.can_be_empty(),
            Self::Concat(trees) => trees.iter().all(Self::can_be_empty),
            Self::Alternate(trees) => trees.iter().any(Self::can_be_empty),
            Self::Repeat { tree, min, .. } => *min == 0 || tree.can_be_empty(),
        }
    }

    /// Whether some text that it matches has C.
    pub fn can_have(&self, c: char) -> bool {
        match self {
            Self::Empty | Self::Assert(_) => false,
            Self::Char(own) => *own == c,
            Self::Set(runs) => runs.iter().any(|run| (run.0..=run.1).contains(&c)),
            Self::Group(_, tree) => tree.can_have(c),
            Self::Concat(trees) | Self::Alternate(trees) => trees.iter().any(|t| t.can_have(c)),
            Self::Repeat { tree, max, .. } => *max != Some(0) && tree.can_have(c),
        }
    }

    fn groups(&self) -> u32 {
        match self {
            Self::Group(number, tree) => tree.groups().max(*number),
            Self::Concat(trees) | Self::Alternate(trees) => {
                trees.iter().map(Self::groups).max().unwrap_or(0)
            }
            Self::Repeat { tree, .. } => tree.groups(),
            _ => 0,
        }
    }

    /// The program for this expression.
    pub fn compile(&self, options: Options) -> Result<Union, Error> {
        let prog = Prog {
            charset: options.charset,
            insts: Vec::new(),
            brackets: Vec::new(),
            backrefs: false,
            fragments: false,
            nsub: self.groups() as usize,
            rounds: 0,
            resets: false,
            word_edges: options.words,
            latin1_icase: false,
            icase: options.cases.is_some(),
            newline: options.newline,
            sets_stop: false,
            first: true,
            cases: options.cases,
            closed: true,
            masks: Default::default(),
        };
        let mut emitter = Emitter {
            prog,
            sets: Vec::new(),
        };
        emitter.emit(Inst::Save(0))?;
        emitter.tree(self)?;
        emitter.emit(Inst::Save(1))?;
        emitter.emit(Inst::Match)?;
        let p = emitter.prog;
        Ok(Union {
            needles: Needles::new(&p),
            regex: Regex::from_prog(p),
        })
    }
}

impl Union {
    /// The groups of the first match at FROM or later, and its span before them.
    pub fn captures_at_bytes(
        &self,
        text: &[u8],
        from: usize,
    ) -> Result<Option<super::Captures>, Error> {
        self.regex.captures_at_bytes(text, from)
    }
}
