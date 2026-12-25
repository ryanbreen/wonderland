//! Adapted from libs/libbreenix-libc/src/regex/compile.rs. Each atom
//! occupies a contiguous Thompson program fragment. Inserting a branch
//! relocates local jumps, so bounded repeats can copy the whole fragment.
use super::{Error, Options};
use bu_bytes::{Charset, Unit};
use bu_locale::{places::OfLocale, Class};
use std::ops::Range;
type Result<T> = std::result::Result<T, Error>;

/// What an assertion requires of the position it is tested at.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Assert {
    LineStart,
    LineEnd,
    WordBoundary,
    NotWordBoundary,
    WordStart,
    WordEnd,
    TextStart,
    TextEnd,
    AfterNonWord,
    BeforeNonWord,
}

#[derive(Clone, Copy)]
pub(crate) enum Inst {
    Rune(Unit),
    Bracket(u32),
    Word(bool),
    Space(bool),
    Any,
    AnyButNewline,
    /// Try the first target, then the second.
    Split(u32, u32),
    Jmp(u32),
    Save(u32),
    Clear(u32, u32),
    Assert(Assert),
    Backref(u32),
    Match,
}

pub(crate) struct Prog {
    pub(crate) charset: Charset,
    pub(crate) insts: Vec<Inst>,
    pub(crate) brackets: Vec<Bracket>,
    pub(crate) backrefs: bool,
    pub(crate) fragments: bool,
    pub(crate) nsub: usize,
    pub(crate) word_edges: super::WordEdges,
    pub(crate) latin1_icase: bool,
    pub(crate) icase: bool,
    pub(crate) newline: bool,
    /// Whether a negated bracket excludes a line break.
    pub(crate) sets_stop: bool,
}

pub(crate) struct Bracket {
    pub negate: bool,
    pub items: Vec<Item>,
}

pub(crate) enum Item {
    Invalid(u8),
    Scalar(char),
    Range(char, char),
    /// What a range has in a locale, as runs in order.
    Runs(Vec<(char, char)>),
    Class(Class),
    Equivalent(char),
}

impl Item {
    // Where bytes are characters, those outside ASCII are endpoints as their
    // numbers. A malformed member has no matching scalar, but its byte value
    // still supplies a numeric endpoint in a GNU sed range.
    fn endpoint(self) -> Result<char> {
        match self {
            Self::Scalar(c) => Ok(c),
            Self::Invalid(b) => Ok(char::from(b)),
            _ => Err(Error::Range),
        }
    }
}

fn class(name: &[u8]) -> Result<Class> {
    use Class::*;
    Ok(match name {
        b"alnum" => Alnum,
        b"alpha" => Alpha,
        b"blank" => Blank,
        b"cntrl" => Cntrl,
        b"digit" => Digit,
        b"graph" => Graph,
        b"lower" => Lower,
        b"print" => Print,
        b"punct" => Punct,
        b"space" => Space,
        b"upper" => Upper,
        b"xdigit" => Xdigit,
        _ => return Err(Error::Class),
    })
}

const PENDING: u32 = u32::MAX;
const DUP_MAX: u32 = 32767;
const MAX_INSTS: usize = 1 << 18;

#[test]
fn ere_braces_require_a_complete_interval() {
    for pattern in ["a{1", "a{1,", "a{1,x}", "foo{1 bar", "a{99999x"] {
        let re = crate::Regex::new(pattern, Options::default()).unwrap();
        assert_eq!(
            re.find(&format!("x{pattern}")),
            Ok(Some(1..1 + pattern.len()))
        );
    }
    for (pattern, error) in [("a{2,1}", Error::Bounds), ("a{32768}", Error::Limit)] {
        assert_eq!(
            parse(pattern.as_bytes(), Options::default(), false).err(),
            Some(error)
        );
    }
}

#[test]
fn regcomp_refuses_a_repetition_of_nothing() {
    let strict = Options {
        sed: true,
        ..Options::default()
    };
    for pattern in ["*a", "+a", "?a", "{2}a", "(*a)", "z|*a", "(z|+a)", "^*a"] {
        let error = parse(pattern.as_bytes(), strict, false).err();
        assert_eq!(error, Some(Error::Repetition), "{pattern}");
    }
    for pattern in ["a**", "()a", "|a", "[*]a", "\\*a"] {
        assert!(parse(pattern.as_bytes(), strict, false).is_ok(), "{pattern}");
    }
}

#[test]
fn a_quantifier_after_an_interval_applies_to_all_of_it() {
    for (pattern, text, span) in [
        ("a{1,2}?", "aaa", 0..2),
        ("a{2}?", "ab", 0..0),
        ("a{1,2}?b", "aaab", 1..4),
        ("a{2}?*", "aaaaa", 0..4),
        ("a{1,2}?|abc", "abc", 0..3),
    ] {
        let re = crate::Regex::new(pattern, Options::default()).unwrap();
        assert_eq!(re.find(text), Ok(Some(span)), "{pattern}");
    }
}

// As Debian's grep -E has them.
#[test]
fn a_reference_sees_no_group_of_another_branch() {
    for (pattern, valid) in [
        (r"(a)|b\1", false),
        (r"(a)(b|\1)", true),
        (r"((a)|b\2)", false),
        (r"((a)|b)\2", true),
        (r"(a)((b)|\1\3)", false),
        (r"(a)((b)|\1)\3", true),
        (r"(a)|(b)|(c)\3", true),
        (r"(a)|(b)|(c)\1", false),
        (r"(a)((b)|(b(c|\1)))\5", true),
        (r"(a)((b)|(b(c|\3)))", false),
        (r"(a)(b|(a|b)\3)\3", true),
        (r"(a|\1)", false),
    ] {
        let parsed = parse(pattern.as_bytes(), Options::default(), false);
        assert_eq!(parsed.is_ok(), valid, "{pattern}");
    }
}

pub(super) fn targets(inst: &mut Inst, f: impl Fn(u32) -> u32) {
    match inst {
        Inst::Split(a, b) => {
            *a = f(*a);
            *b = f(*b);
        }
        Inst::Jmp(a) => *a = f(*a),
        _ => {}
    }
}

struct Parser<'a> {
    p: &'a [u8],
    i: usize,
    ere: bool,
    sed: bool,
    separator: bool,
    places: OfLocale,
    plain_digits: bool,
    empty_ranges: bool,
    prog: Prog,
    /// Groups opened so far, and which of them are closed (for back-references).
    groups: u32,
    closed: Vec<bool>,
    /// The groups of the other branches of each alternation around this place.
    hidden: Vec<Range<u32>>,
    depth: u32,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.p.get(self.i).copied()
    }

    fn peek2(&self) -> Option<u8> {
        self.p.get(self.i + 1).copied()
    }

    fn len(&self) -> u32 {
        self.prog.insts.len() as u32
    }

    fn emit(&mut self, inst: Inst) -> Result<()> {
        if self.prog.insts.len() >= MAX_INSTS {
            return Err(Error::Limit);
        }
        self.prog.insts.push(inst);
        Ok(())
    }

    /// Insert `inst` at `at`. Targets past `at` move up by one; a target equal to `at` moves
    /// only when its instruction moved too, so code before `at` that jumps to `at` now
    /// reaches the inserted instruction.
    fn insert(&mut self, at: u32, inst: Inst) -> Result<()> {
        if self.prog.insts.len() >= MAX_INSTS {
            return Err(Error::Limit);
        }
        // Earlier code can only target the beginning of this atom.
        for ins in &mut self.prog.insts[at as usize..] {
            targets(ins, |t| if t != PENDING && t >= at { t + 1 } else { t });
        }
        self.prog.insts.insert(at as usize, inst);
        Ok(())
    }

    fn set_inst(&mut self, at: u32, inst: Inst) {
        self.prog.insts[at as usize] = inst;
    }

    fn unit(&self, at: usize) -> Option<Unit> {
        self.prog.charset.units(&self.p[at..]).next()
    }
    fn literal(&mut self, c: u8) -> Result<()> {
        let u = if c.is_ascii() {
            Unit::Scalar(c as char)
        } else {
            self.unit(self.i - 1).ok_or(Error::Pattern)?
        };
        self.i += u.width() - 1;
        self.emit(Inst::Rune(u))
    }
    /// Is the parser at an alternation operator?
    fn at_alt(&self) -> bool {
        if self.ere {
            self.peek() == Some(b'|')
        } else {
            self.peek() == Some(b'\\') && self.peek2() == Some(b'|')
        }
    }

    /// Is the parser at the end of a group?
    fn at_close(&self) -> bool {
        if self.ere {
            self.depth > 0 && self.peek() == Some(b')')
        } else {
            self.peek() == Some(b'\\') && self.peek2() == Some(b')')
        }
    }

    fn alternation(&mut self) -> Result<()> {
        let mut start = self.len();
        let mut jumps: Vec<u32> = Vec::new();
        // A back-reference sees the groups before it in its own branch, and
        // those before the alternation. What follows sees those of all.
        let (first, level) = (self.groups, self.hidden.len());
        self.hidden.push(first..first);
        self.branch()?;
        while self.at_alt() {
            self.hidden[level].end = self.groups;
            self.i += if self.ere { 1 } else { 2 };
            self.insert(start, Inst::Split(start + 1, PENDING))?;
            self.emit(Inst::Jmp(PENDING))?;
            jumps.push(self.len() - 1);
            let next = self.len();
            self.set_inst(start, Inst::Split(start + 1, next));
            start = next;
            self.branch()?;
        }
        self.hidden.truncate(level);
        let end = self.len();
        for &j in jumps.as_slice() {
            self.set_inst(j, Inst::Jmp(end));
        }
        Ok(())
    }

    fn branch(&mut self) -> Result<()> {
        let mut first = true;
        while self.peek().is_some() && !self.at_alt() && !self.at_close() {
            self.piece(first)?;
            first = false;
        }
        Ok(())
    }

    fn piece(&mut self, first: bool) -> Result<()> {
        let start = self.len();
        let quantifiable = self.atom(first)?;
        if self.separator && !quantifiable {
            // After a tac assertion, parse the next symbol as its own atom.
            return Ok(());
        }
        if !quantifiable && !self.ere {
            // Measured: in basic syntax the first *, \+, or \? after \b and the like is an
            // ordinary character too.
            let rest = &self.p[self.i..];
            if [&b"*"[..], b"\\+", b"\\?"]
                .iter()
                .any(|mark| rest.starts_with(mark))
            {
                return Ok(());
            }
        }
        loop {
            let c = self.peek();
            let (min, max) = if c == Some(b'*') {
                self.i += 1;
                (0, None)
            } else if (self.ere || self.separator) && c == Some(b'+') {
                self.i += 1;
                (1, None)
            } else if (self.ere || self.separator) && c == Some(b'?') {
                self.i += 1;
                (0, Some(1))
            } else if self.ere && c == Some(b'{') && (self.sed || self.ere_interval()) {
                self.i += 1;
                self.interval()?
            } else if !self.ere && !self.separator && c == Some(b'\\') && self.peek2() == Some(b'{')
            {
                self.i += 2;
                self.interval()?
            } else if !self.ere && !self.separator && c == Some(b'\\') && self.peek2() == Some(b'+')
            {
                self.i += 2;
                (1, None)
            } else if !self.ere && !self.separator && c == Some(b'\\') && self.peek2() == Some(b'?')
            {
                self.i += 2;
                (0, Some(1))
            } else {
                return Ok(());
            };
            if !quantifiable {
                return Err(Error::Repetition);
            }
            // As in GNU's programs, a quantifier after another applies to
            // all before it. None asks for the shortest match.
            self.repeat(start, min, max)?;
        }
    }

    // GNU grep treats an incomplete ERE interval as literal text. Check
    // syntax before converting numbers so only complete forms can overflow.
    fn ere_interval(&self) -> bool {
        let mut bytes = self.p[self.i + 1..].iter().copied().peekable();
        let mut lower = false;
        while bytes.next_if(u8::is_ascii_digit).is_some() {
            lower = true
        }
        if bytes.next_if_eq(&b',').is_some() {
            while bytes.next_if(u8::is_ascii_digit).is_some() {}
        } else if !lower {
            return false;
        }
        bytes.next() == Some(b'}')
    }

    /// `{m}`, `{m,}`, `{m,n}` (or `\{...\}`), after the opening brace.
    fn interval(&mut self) -> Result<(u32, Option<u32>)> {
        let number = |s: &mut Self| -> Result<Option<u32>> {
            let mut v: Option<u32> = None;
            while let Some(d) = s.peek().filter(|d| d.is_ascii_digit()) {
                let n = v.unwrap_or(0) * 10 + (d - b'0') as u32;
                if n > DUP_MAX {
                    return Err(Error::Limit);
                }
                v = Some(n);
                s.i += 1;
            }
            Ok(v)
        };
        let lo = number(self)?;
        let hi = if self.peek() == Some(b',') {
            self.i += 1;
            number(self)?
        } else {
            Some(lo.ok_or(Error::Bounds)?)
        };
        let closed = if self.ere {
            self.peek() == Some(b'}')
        } else {
            self.peek() == Some(b'\\') && self.peek2() == Some(b'}')
        };
        if !closed {
            return Err(if self.peek().is_none() {
                Error::Brace
            } else {
                Error::Bounds
            });
        }
        self.i += if self.ere { 1 } else { 2 };
        let lo = lo.unwrap_or(0);
        if hi.is_some_and(|h| h < lo) {
            return Err(Error::Bounds);
        }
        Ok((lo, hi))
    }

    /// Copy the code in [s, e) to the end of the program.
    fn copy(&mut self, s: u32, e: u32) -> Result<()> {
        let base = self.len();
        for k in s..e {
            let mut inst = self.prog.insts[k as usize];
            targets(&mut inst, |t| {
                if t != PENDING && t >= s && t <= e {
                    t - s + base
                } else {
                    t
                }
            });
            self.emit(inst)?;
        }
        Ok(())
    }

    fn star(&mut self, s: u32) -> Result<()> {
        self.insert(s, Inst::Split(s + 1, PENDING))?;
        self.emit(Inst::Jmp(s))?;
        let end = self.len();
        self.set_inst(s, Inst::Split(s + 1, end));
        Ok(())
    }

    fn optional(&mut self, s: u32) -> Result<()> {
        self.insert(s, Inst::Split(s + 1, PENDING))?;
        let end = self.len();
        self.set_inst(s, Inst::Split(s + 1, end));
        Ok(())
    }

    /// Apply {min,max} to the code in [s, end).
    fn repeat(&mut self, s: u32, min: u32, max: Option<u32>) -> Result<()> {
        let e = self.len();
        if max == Some(0) {
            self.prog.insts.truncate(s as usize);
            return Ok(());
        }
        if min == 0 {
            match max {
                None => return self.star(s),
                Some(n) => {
                    // The first copy, then n-1 more, each optional.
                    let len = e - s;
                    for _ in 1..n {
                        let at = self.len();
                        self.copy(s, s + len)?;
                        self.optional(at)?;
                    }
                    return self.optional(s);
                }
            }
        }
        let len = e - s;
        for _ in 1..min {
            self.copy(s, s + len)?;
        }
        match max {
            None => {
                let at = self.len();
                self.copy(s, s + len)?;
                self.star(at)
            }
            Some(n) => {
                for _ in min..n {
                    let at = self.len();
                    self.copy(s, s + len)?;
                    self.optional(at)?;
                }
                Ok(())
            }
        }
    }

    /// Emit one atom; false when it is an assertion, which takes no quantifier.
    fn atom(&mut self, first: bool) -> Result<bool> {
        let c = self.peek().ok_or(Error::Pattern)?;
        self.i += 1;
        match c {
            b'(' if self.ere => self.group(),
            b'.' => {
                // tac excludes newline from dot alone, unlike REG_NEWLINE.
                let inst = if self.separator || self.prog.newline {
                    Inst::AnyButNewline
                } else {
                    Inst::Any
                };
                self.emit(inst)?;
                Ok(true)
            }
            b'[' => {
                self.bracket()?;
                Ok(true)
            }
            b'^' if self.ere || first => {
                self.emit(Inst::Assert(Assert::LineStart))?;
                if !self.ere && !self.separator && self.peek() == Some(b'*') {
                    // `^*` in basic syntax: the star is an ordinary character.
                    self.i += 1;
                    self.literal(b'*')?;
                }
                Ok(false)
            }
            b'$' if self.ere || self.peek().is_none() || self.at_alt() || self.at_close() => {
                self.emit(Inst::Assert(Assert::LineEnd))?;
                Ok(false)
            }
            b'*' if !self.ere || first && !self.sed => {
                self.literal(b'*')?;
                Ok(true)
            }
            b'{' if self.ere && self.sed => Err(Error::Repetition),
            b'+' | b'?' | b'{' if self.ere && first && !self.sed => {
                self.literal(c)?;
                Ok(true)
            }
            b'*' | b'+' | b'?' if self.ere => Err(Error::Repetition),
            b'\\' => self.escape(first),
            _ => {
                self.literal(c)?;
                Ok(true)
            }
        }
    }

    fn group(&mut self) -> Result<bool> {
        self.groups += 1;
        let n = self.groups;
        if self.depth >= 128 {
            return Err(Error::Limit);
        }
        self.closed.push(false);
        let clear = self.len();
        self.emit(Inst::Clear(n, n + 1))?;
        self.emit(Inst::Save(2 * n))?;
        self.depth += 1;
        self.alternation()?;
        self.depth -= 1;
        let closed = if self.ere {
            self.peek() == Some(b')')
        } else {
            self.peek() == Some(b'\\') && self.peek2() == Some(b')')
        };
        if !closed {
            return Err(Error::Parenthesis);
        }
        self.i += if self.ere { 1 } else { 2 };
        self.set_inst(clear, Inst::Clear(n, self.groups + 1));
        self.emit(Inst::Save(2 * n + 1))?;
        self.closed[(n - 1) as usize] = true;
        Ok(true)
    }

    fn escape(&mut self, first: bool) -> Result<bool> {
        let c = self.peek().ok_or(Error::Escape)?;
        self.i += 1;
        let assert = |s: &mut Self, a: Assert| -> Result<bool> {
            s.emit(Inst::Assert(a))?;
            Ok(false)
        };
        match c {
            b'(' if !self.ere => self.group(),
            b')' if !self.ere => Err(Error::Parenthesis),
            b'{' if !self.ere && !self.separator => {
                if first {
                    self.literal(b'{')?;
                    Ok(true)
                } else {
                    Err(Error::Repetition)
                }
            }
            b'1'..=b'9' => {
                let n = (c - b'0') as u32;
                let hidden = self.hidden.iter().any(|groups| groups.contains(&(n - 1)));
                if n > self.groups || !self.closed[(n - 1) as usize] || hidden {
                    return Err(Error::Reference);
                }

                self.emit(Inst::Backref(n))?;
                Ok(true)
            }
            b'w' | b'W' | b's' | b'S' => {
                let negate = c.is_ascii_uppercase();
                self.emit(if c.eq_ignore_ascii_case(&b'w') {
                    Inst::Word(negate)
                } else {
                    Inst::Space(negate)
                })?;
                Ok(true)
            }
            b'b' => assert(self, Assert::WordBoundary),
            b'B' => assert(self, Assert::NotWordBoundary),
            b'<' => assert(self, Assert::WordStart),
            b'>' => assert(self, Assert::WordEnd),
            b'`' => assert(self, Assert::TextStart),
            b'\'' => assert(self, Assert::TextEnd),
            _ => {
                self.literal(c)?;
                Ok(true)
            }
        }
    }

    fn item(&mut self) -> Result<Item> {
        if !self.separator && self.peek() == Some(b'[') {
            if let Some(kind @ (b'.' | b'=' | b':')) = self.peek2() {
                let body = self.i + 2;
                let close = self.p[body..]
                    .windows(2)
                    .position(|w| w == [kind, b']'])
                    .ok_or(Error::Bracket)?
                    + body;
                self.i = close + 2;
                if kind == b':' {
                    return class(&self.p[body..close]).map(Item::Class);
                }
                let unit = self.unit(body).ok_or(Error::Bracket)?;
                if unit.scalar().is_none() && self.prog.charset == Charset::Utf8 {
                    return Err(Error::Bracket);
                }
                if close != body + unit.width() {
                    return Err(Error::Collation);
                }
                // This locale has one character per collating element.
                return Ok(match unit {
                    Unit::Scalar(c) if kind == b'=' => Item::Equivalent(c),
                    Unit::Scalar(c) => Item::Scalar(c),
                    Unit::Invalid(b) => Item::Invalid(b),
                });
            }
        }
        let unit = self.unit(self.i).ok_or(Error::Bracket)?;
        self.i += unit.width();
        Ok(match unit {
            Unit::Scalar(c) => Item::Scalar(c),
            Unit::Invalid(b) => Item::Invalid(b),
        })
    }

    /// Look at the ends of each range, and at what the locale has between them.
    fn ranges(&self, items: &mut [Item], negate: bool) -> Result<()> {
        let plain_digits = self.plain_digits && !negate;
        let is_plain = |item: &Item| match item {
            Item::Range(lo, hi) => plain_digits && lo.is_ascii_digit() && hi.is_ascii_digit(),
            _ => true,
        };
        let is_plain = self.prog.charset == Charset::Bytes || items.iter().all(is_plain);
        let places = if is_plain { None } else { (self.places)() };
        for item in items {
            let Item::Range(lo, hi) = *item else { continue };
            let Some(places) = &places else {
                if lo > hi {
                    *item = self.nothing()?;
                }
                continue;
            };
            let place = |c| {
                let c = if self.prog.icase { super::upper(c) } else { c };
                places.place(c).ok_or(Error::Collation)
            };
            let (first, last) = (place(lo)?, place(hi)?);
            *item = match first > last {
                true => self.nothing()?,
                false => Item::Runs(places.between(first, last)),
            };
        }
        Ok(())
    }

    /// A range whose end comes before its start.
    fn nothing(&self) -> Result<Item> {
        match self.empty_ranges {
            true => Ok(Item::Runs(Vec::new())),
            false => Err(Error::Range),
        }
    }

    fn bracket(&mut self) -> Result<()> {
        let negate = self.peek() == Some(b'^');
        if negate {
            self.i += 1;
        }
        let mut items = Vec::new();
        loop {
            let c = self.peek().ok_or(Error::Bracket)?;
            if c == b']' && !items.is_empty() {
                self.i += 1;
                break;
            }
            if c == b'-' && !items.is_empty() && self.peek2() != Some(b']') {
                return Err(Error::Range);
            }
            let mut item = self.item()?;
            if self.peek() == Some(b'-') && self.peek2().is_some_and(|d| d != b']') {
                self.i += 1;
                let lo = item.endpoint()?;
                let hi = self.item()?.endpoint()?;
                item = Item::Range(lo, hi);
            }
            items.push(item);
        }
        if !self.separator {
            self.ranges(&mut items, negate)?;
        }
        let index = self.prog.brackets.len() as u32;
        self.prog.brackets.push(Bracket { negate, items });
        self.emit(Inst::Bracket(index))
    }
}

pub(super) fn parse(pattern: &[u8], options: Options, separator: bool) -> Result<Prog> {
    let mut parser = Parser {
        p: pattern,
        i: 0,
        ere: options.extended,
        sed: options.sed,
        separator,
        places: options.places,
        plain_digits: options.plain_digits,
        empty_ranges: options.empty_ranges,
        prog: Prog {
            charset: options.charset,
            insts: Vec::new(),
            brackets: Vec::new(),
            backrefs: false,
            fragments: false,
            nsub: 0,
            icase: options.icase,
            word_edges: match options.charset {
                Charset::Utf8 => options.word_edges,
                Charset::Bytes => super::WordEdges::Ascii,
            },
            latin1_icase: options.latin1_icase,
            newline: options.newline,
            sets_stop: options.newline && !options.newline_in_sets,
        },
        groups: 0,
        closed: Vec::new(),
        hidden: Vec::new(),
        depth: 0,
    };
    parser.emit(Inst::Save(0))?;
    parser.alternation()?;
    if parser.peek().is_some() {
        // Only an unmatched close of a group stops the top level.
        return Err(Error::Parenthesis);
    }
    parser.emit(Inst::Save(1))?;
    parser.emit(Inst::Match)?;
    // Count only live references after interval expansion and deletion.
    parser.prog.backrefs = parser
        .prog
        .insts
        .iter()
        .any(|i| matches!(i, Inst::Backref(_)));
    parser.prog.nsub = parser.groups as usize;
    Ok(parser.prog)
}
