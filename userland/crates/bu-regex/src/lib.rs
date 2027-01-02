//! Regular expressions over UTF-8 text and other bytes, or over bytes alone as
//! in the C locale. Pass one record at a time. NUL is an ordinary scalar,
//! including in the pattern. All spans are byte offsets in the original
//! string, even after case folding.
#![forbid(unsafe_code)]
mod ascii;
mod candidates;
mod capture;
mod compile;
mod dfa;
pub mod literals;
mod needles;
mod prefix;
mod scanner;
mod separator;
pub mod tree;
mod union;
mod windows;
pub use prefix::{count_byte, find_byte};
pub use separator::Separator;
pub use union::Union;

use bu_bytes::{Charset, Unit};
use bu_locale::{places::OfLocale, Class};
use bu_messages::words;
use compile::{Assert, Inst, Item, Prog};
use std::{ops::Range, sync::Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WordEdges {
    /// Malformed bytes count as their Latin-1 letters for assertions only. This is
    /// gawk's rule too.
    Sed,
    /// Like sed for explicit assertions, but not for -w.
    Grep,
    /// Only ASCII forms words. Charset::Bytes always has this rule.
    Ascii,
    /// The characters that a syntax read elsewhere has in words. Malformed bytes are in none.
    Of(tree::Words),
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// The characters of the pattern and of the text. Where they are bytes,
    /// case folding, classes, and words know those of ASCII alone.
    pub charset: Charset,
    pub word_edges: WordEdges,
    /// Fold bytes that are characters of their own as the letters of Latin-1.
    pub latin1_icase: bool,
    /// ERE when true, BRE otherwise. Both recognize GNU escapes.
    pub extended: bool,
    pub icase: bool,
    /// REG_NEWLINE: line anchors also see internal line breaks, and
    /// dot and negated brackets exclude them. Text anchors never move.
    pub newline: bool,
    /// Under `newline`, let a negated bracket match a line break all the same,
    /// as the syntax of Emacs does.
    pub newline_in_sets: bool,
    /// Reject malformed ERE intervals and an ERE repetition with nothing before it, as
    /// regcomp(3) and GNU sed do. Otherwise they stand for themselves, as in GNU grep.
    pub sed: bool,
    /// What a repetition in an ERE is where nothing can repeat.
    pub lone: Lone,
    /// Where the places come from that say what is in a range of UTF-8.
    pub places: OfLocale,
    /// Leave ranges of ASCII digits as they are, unless the same set has other
    /// ranges too or is negated, as GNU grep and sed do.
    pub plain_digits: bool,
    /// Take a range whose end comes before its start for one with nothing in it,
    /// as GNU expr does and the syntax of Emacs. Otherwise it is an error.
    pub empty_ranges: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            charset: Charset::Utf8,
            extended: true,
            word_edges: WordEdges::Grep,
            latin1_icase: false,
            icase: false,
            newline: false,
            newline_in_sets: false,
            sed: false,
            lone: Lone::Start,
            places: || None,
            plain_digits: false,
            empty_ranges: false,
        }
    }
}

/// Where a repetition in an ERE can have nothing before it to repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lone {
    /// At the start of the pattern, a group, or a branch, where it is the character that it
    /// is. Behind an anchor it is an error.
    Start,
    /// There, and behind an anchor at the start. Behind any other anchor it repeats that, as
    /// GNU awk takes it.
    Anchors,
    /// Nowhere.
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Pattern,
    /// A group that does not end.
    Parenthesis,
    /// The end of a group that did not begin.
    Close,
    Escape,
    Reference,
    Repetition,
    Brace,
    Bounds,
    Bracket,
    Class,
    Collation,
    Range,
    Offset,
    Limit,
}

impl Error {
    /// The message that regcomp(3) has for `pattern`, as GNU's programs print it.
    pub fn regcomp(self, pattern: &[u8]) -> &'static str {
        match self {
            Self::Close => words!(r"Unmatched ) or \)"),
            Self::Parenthesis => words!(r"Unmatched ( or \("),
            Self::Bracket if pattern.ends_with(b"[") => words!("Invalid regular expression"),
            Self::Bracket => words!("Unmatched [, [^, [:, [., or [="),
            Self::Escape => words!("Trailing backslash"),
            Self::Repetition => words!("Invalid preceding regular expression"),
            Self::Brace => words!(r"Unmatched \{"),
            Self::Bounds if !pattern.contains(&b'}') => words!(r"Unmatched \{"),
            Self::Bounds => words!(r"Invalid content of \{\}"),
            Self::Class => words!("Invalid character class name"),
            Self::Range => words!("Invalid range end"),
            Self::Reference => words!("Invalid back reference"),
            Self::Collation => words!("Invalid collation character"),
            Self::Limit => words!("Regular expression too big"),
            Self::Pattern | Self::Offset => words!("Invalid regular expression"),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Pattern => "invalid expression",
            Self::Parenthesis | Self::Close => "unmatched parenthesis",
            Self::Escape => "unfinished escape",
            Self::Reference => "invalid back-reference",
            Self::Repetition => "invalid repetition",
            Self::Brace => "unclosed interval",
            Self::Bounds => "invalid repetition bounds",
            Self::Bracket => "unclosed bracket expression",
            Self::Class => "unknown character class",
            Self::Collation => "invalid collating element",
            Self::Range => "invalid bracket range",
            Self::Offset => "search offset outside text or inside a character",
            Self::Limit => "regular expression resource limit exceeded",
        })
    }
}
impl std::error::Error for Error {}

/// Group zero spans the match. An absent group differs from an empty one.
pub type Captures = Vec<Option<Range<usize>>>;

pub struct Regex(Prog, Box<Search>);

struct Search {
    cache: Mutex<dfa::Cache>,
    prefix: Option<prefix::Prefix>,
    ascii: Option<ascii::Scan>,
    /// The program is this anchor alone.
    anchor: Option<Assert>,
    /// Made for the first search that asks for it. None if there is none.
    scanner: Mutex<Option<Option<scanner::Scanner>>>,
}

#[test]
fn a_prefix_that_fails_does_not_hide_a_later_match() {
    let patterns = [
        "ab.c", "ab*c$", "ab(c|a)b", r"a\bb", r"ab\b", "a[^b]*$", "aab?b?c", "^", "$", "a",
    ];
    for icase in [false, true] {
        for pattern in patterns {
            let options = Options {
                icase,
                ..Default::default()
            };
            let re = Regex::new(pattern, options).unwrap();
            let mut text = String::new();
            for number in 0..4_usize.pow(7) {
                text.clear();
                text.extend((0..7).map(|i| ['a', 'b', 'c', 'é'][number >> (2 * i) & 3]));
                let found = re.find(&text).unwrap();
                assert_eq!(
                    re.is_match(&text).unwrap(),
                    found.is_some(),
                    "{pattern} in {text}"
                );
                let all = dfa::find(&re.0, text.as_bytes(), 0, (true, true));
                assert_eq!(found, all, "{pattern} in {text}");
            }
        }
    }
}

#[test]
fn a_run_of_a_set_is_as_long_as_it_can_be() {
    let options = Options {
        extended: true,
        ..Default::default()
    };
    for pattern in ["[0-9]+", "[a5]+", "[[:digit:]]+", "[^a]+"] {
        let re = Regex::new(pattern, options).unwrap();
        for number in 0..4_usize.pow(7) {
            let text: String = (0..7)
                .map(|i| ['a', '5', ' ', 'é'][number >> (2 * i) & 3])
                .collect();
            for from in [0, 1] {
                if text.is_char_boundary(from) {
                    let all = dfa::find(&re.0, text.as_bytes(), from, (true, true));
                    assert_eq!(re.find_at(&text, from).unwrap(), all, "{pattern} in {text}");
                }
            }
        }
    }
}

#[test]
fn separator_retains_only_live_prefixes() {
    for (pattern, text, live) in [
        ("^$", "abc", 3),
        ("Z+", "éé", 4),
        ("abcde|b", "éabc", 2),
        (r"(ab)\1", "éaba", 2),
        ("a*", "xyzaa", 3),
    ] {
        let re = Regex::new(pattern, Options::default()).unwrap();
        assert_eq!(re.separator_at(text, 0).unwrap().1, live, "{pattern}");
    }
}

impl Regex {
    pub fn new(pattern: &str, options: Options) -> Result<Self, Error> {
        Self::new_bytes(pattern.as_bytes(), options)
    }
    pub fn new_bytes(pattern: &[u8], options: Options) -> Result<Self, Error> {
        compile::parse(pattern, options, false).map(Self::from_prog)
    }

    fn from_prog(p: Prog) -> Self {
        let prefix = prefix::Prefix::new(&p);
        let ascii = ascii::Scan::new(&p);
        let anchor = ascii::anchor(&p);
        Self(
            p,
            Box::new(Search {
                cache: Mutex::default(),
                prefix,
                ascii,
                anchor,
                scanner: Mutex::default(),
            }),
        )
    }

    /// What the scanner says, if there is one and it can tell.
    #[inline]
    fn ask<T>(&self, f: impl FnOnce(&mut scanner::Scanner, &Prog) -> Option<T>) -> Option<T> {
        let mut slot = self.1.scanner.try_lock().ok()?;
        let scanner = slot.get_or_insert_with(|| scanner::Scanner::new(&self.0));
        let answer = f(scanner.as_mut()?, &self.0);
        if scanner.as_ref().is_some_and(|s| s.full) {
            *scanner = None;
        }
        answer
    }

    // Record edges affect anchor transitions. Only whole records share
    // this cache. Concurrent searches can still run independently.
    fn scan_record(
        &self,
        text: &[u8],
        from: usize,
        nonempty: bool,
    ) -> (Option<Range<usize>>, usize) {
        match self.1.cache.try_lock() {
            Ok(mut cache) => dfa::cached(&self.0, text, from, nonempty, (true, true), &mut cache),
            Err(_) => dfa::scan(&self.0, text, from, nonempty, (true, true)),
        }
    }

    pub fn group_count(&self) -> usize {
        self.0.nsub
    }

    pub fn is_match(&self, text: &str) -> Result<bool, Error> {
        self.is_match_bytes(text.as_bytes())
    }
    pub fn is_match_bytes(&self, text: &[u8]) -> Result<bool, Error> {
        if let Some(scan) = &self.1.ascii {
            return Ok(scan.find(text).is_some());
        }
        if self.1.anchor.is_some() {
            return Ok(true);
        }
        if !self.0.backrefs {
            if let Some(prefix) = &self.1.prefix {
                let Some(hit) = prefix.find(text) else {
                    return Ok(false);
                };
                return Ok(prefix.complete || self.matches_behind(prefix, text, hit));
            }
            return Ok(self.matches_from(text, 0));
        }
        capture::is_match(&self.0, text)
    }

    /// What `is_match_bytes` would look for first.
    fn leading(&self) -> Option<&prefix::Prefix> {
        let plain = !self.0.backrefs && !self.0.fragments && self.1.ascii.is_none();
        self.1.prefix.as_ref().filter(|_| plain)
    }
    /// What `is_match_bytes` says of a TEXT whose first PREFIX is at AT.
    fn follows(&self, prefix: &prefix::Prefix, text: &[u8], at: usize) -> bool {
        prefix.complete || self.matches_behind(prefix, text, at..at + prefix.len())
    }
    /// Whether there is a match at HIT, where PREFIX is, or later.
    fn matches_behind(&self, prefix: &prefix::Prefix, text: &[u8], mut hit: Range<usize>) -> bool {
        // As long as attempts fail soon, they cost less than a search that looks at all the rest.
        const MOST: usize = 64;
        let mut read = 0;
        while read < MOST {
            let begins = self.ask(|scanner, p| scanner.begins(p, text, &hit, prefix.bare));
            let Some((matches, end)) = begins else {
                break;
            };
            if matches {
                return true;
            }
            read += end - hit.start + 8;
            let from = hit.start + 1;
            match prefix.find(&text[from..]) {
                Some(next) => hit = from + next.start..from + next.end,
                None => return false,
            }
        }
        self.matches_from(text, hit.start)
    }

    #[inline]
    fn matches_from(&self, text: &[u8], from: usize) -> bool {
        self.ask(|scanner, p| scanner.is_match(p, text, from))
            .unwrap_or_else(|| self.scan_record(text, from, false).0.is_some())
    }

    pub fn find(&self, text: &str) -> Result<Option<Range<usize>>, Error> {
        self.find_bytes(text.as_bytes())
    }
    pub fn find_bytes(&self, text: &[u8]) -> Result<Option<Range<usize>>, Error> {
        self.find_at_bytes(text, 0)
    }

    /// Leftmost nonempty separator and earliest start still live at the
    /// buffer boundary (text.len() if none). A match starting at or after
    /// that offset is provisional until more input arrives or EOF is known.
    pub fn separator_at(
        &self,
        text: &str,
        from: usize,
    ) -> Result<(Option<Range<usize>>, usize), Error> {
        self.separator_at_bytes(text.as_bytes(), from)
    }

    /// As in separator_at, with byte offsets and malformed units preserved.
    pub fn separator_at_bytes(
        &self,
        text: &[u8],
        from: usize,
    ) -> Result<(Option<Range<usize>>, usize), Error> {
        if !self.0.charset.is_boundary(text, from) {
            return Err(Error::Offset);
        }
        if self.0.backrefs {
            return capture::separator(&self.0, text, from);
        }
        Ok(self.scan_record(text, from, true))
    }

    /// Skip earlier starts without creating a new anchor or word boundary.
    pub fn find_at(&self, text: &str, from: usize) -> Result<Option<Range<usize>>, Error> {
        self.find_at_bytes(text.as_bytes(), from)
    }
    pub fn find_at_bytes(&self, text: &[u8], from: usize) -> Result<Option<Range<usize>>, Error> {
        self.find_chunk_bytes(text, from, (true, true))
    }
    /// Where the next search in a text goes on after a match: behind it, or behind the character
    /// where it matched nothing.
    pub fn after(&self, text: &[u8], found: &Range<usize>) -> usize {
        let rest = text.get(found.end..).unwrap_or_default();
        match found.is_empty() {
            true => found.end + self.0.charset.first(rest).max(1),
            false => found.end,
        }
    }
    /// Search valid UTF-8 within a record. Only real record edges admit anchors.
    /// The pair indicates whether the chunk includes the start and end respectively.
    pub fn find_in_chunk(
        &self,
        text: &str,
        from: usize,
        edges: (bool, bool),
    ) -> Result<Option<Range<usize>>, Error> {
        self.find_chunk_bytes(text.as_bytes(), from, edges)
    }
    fn find_chunk_bytes(
        &self,
        text: &[u8],
        from: usize,
        edges: (bool, bool),
    ) -> Result<Option<Range<usize>>, Error> {
        if from != 0 && !self.0.charset.is_boundary(text, from) {
            return Err(Error::Offset);
        }
        if !self.0.backrefs {
            if let Some(scan) = &self.1.ascii {
                return Ok(scan
                    .find(&text[from..])
                    .map(|m| from + m.start..from + m.end));
            }
            if let Some(anchor) = self.1.anchor {
                let (at, edge) = match anchor {
                    Assert::LineStart | Assert::TextStart => (0, edges.0),
                    _ => (text.len(), edges.1),
                };
                return Ok((edge && at >= from).then_some(at..at));
            }
            // Keep the original text for assertions.
            let mut from = from;
            if let Some(prefix) = &self.1.prefix {
                let start = from;
                let mut read = 0;
                loop {
                    let Some(hit) = prefix.find(&text[from..]) else {
                        return Ok(None);
                    };
                    if prefix.complete {
                        return Ok(Some(from + hit.start..from + hit.end));
                    }
                    let hit = from + hit.start..from + hit.end;
                    from = hit.start;
                    // A search for the prefix is much faster than one for a match, as long as
                    // no more is read again than lies between them.
                    if edges != (true, true) || read > 64 + (from - start) {
                        break;
                    }
                    match self.ask(|scanner, p| scanner.match_at(p, text, &hit, prefix.bare)) {
                        Some((Some(end), _)) => return Ok(Some(from..end)),
                        Some((None, more)) => read += more + 8,
                        None => break,
                    }
                    from += 1;
                }
            }
            if edges == (true, true) {
                return Ok(self
                    .ask(|scanner, p| scanner.find_at(p, text, from))
                    .unwrap_or_else(|| self.scan_record(text, from, false).0));
            }
            return Ok(dfa::find(&self.0, text, from, edges));
        }
        Ok(capture::search(&self.0, text, from, edges)?.and_then(|mut v| v[0].take()))
    }

    pub fn captures(&self, text: &str) -> Result<Option<Captures>, Error> {
        self.captures_bytes(text.as_bytes())
    }
    pub fn captures_bytes(&self, text: &[u8]) -> Result<Option<Captures>, Error> {
        self.captures_at_bytes(text, 0)
    }

    /// Where more than one way gives the leftmost longest match, the groups are those of
    /// the first, by the order of the alternatives and with each repeat as long as it can
    /// be. A group in a repeat keeps what it matched last, in whichever round that was.
    pub fn captures_at(&self, text: &str, from: usize) -> Result<Option<Captures>, Error> {
        self.captures_at_bytes(text.as_bytes(), from)
    }
    pub fn captures_at_bytes(
        &self,
        text: &[u8],
        mut from: usize,
    ) -> Result<Option<Captures>, Error> {
        if !self.0.backrefs && !self.0.fragments {
            // Find the match first, and then the groups in it.
            let Some(span) = self.find_at_bytes(text, from)? else {
                return Ok(None);
            };
            if self.0.nsub == 0 {
                return Ok(Some(vec![Some(span)]));
            }
            from = span.start;
            if let Some(groups) = self.ask(|scanner, p| scanner.captures(p, text, span)) {
                return Ok(Some(groups));
            }
        }
        capture::search(&self.0, text, from, (true, true))
    }
}

fn word(c: char) -> bool {
    if c.is_ascii() {
        return c == '_' || c.is_ascii_alphanumeric();
    }
    Class::Alnum.matches(c)
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Context {
    start: bool,
    after_lf: bool,
    after_word: bool,
    after_invalid: bool,
    policy: WordEdges,
    next: Option<Unit>,
}

impl WordEdges {
    fn boundary_word(self, unit: Unit) -> bool {
        match unit {
            Unit::Scalar(c) => match self {
                Self::Of(words) => words.0(c),
                _ => word(c),
            },
            Unit::Invalid(b) => matches!(self, Self::Sed | Self::Grep) && word(char::from(b)),
        }
    }
}

impl Context {
    fn at(text: &[u8], pos: usize, p: &Prog) -> Self {
        let policy = p.word_edges;
        let ascii = |b: &u8| b.is_ascii().then_some(Unit::Scalar(char::from(*b)));
        let prev = text[..pos].last().and_then(ascii);
        let prev = prev.or_else(|| p.charset.units(&text[..pos]).next_back());
        let next = text.get(pos).and_then(ascii);
        Self {
            start: pos == 0,
            after_lf: prev == Some(Unit::Scalar('\n')),
            policy,
            after_invalid: matches!(prev, Some(Unit::Invalid(_))),
            after_word: prev.is_some_and(|u| policy.boundary_word(u)),
            next: next.or_else(|| p.charset.units(&text[pos..]).next()),
        }
    }

    fn holds(self, a: Assert, newline: bool, edges: (bool, bool)) -> bool {
        let right = self.next.is_some_and(|u| self.policy.boundary_word(u));
        match a {
            Assert::LineStart => edges.0 && self.start || newline && self.after_lf,
            Assert::LineEnd => {
                edges.1 && self.next.is_none() || newline && self.next == Some(Unit::Scalar('\n'))
            }
            Assert::WordBoundary => self.after_word != right,
            Assert::NotWordBoundary => self.after_word == right,
            Assert::WordStart => !self.after_word && right,
            Assert::WordEnd => self.after_word && !right,
            Assert::TextStart => edges.0 && self.start,
            Assert::TextEnd => edges.1 && self.next.is_none(),
            Assert::AfterNonWord => {
                !self.after_word || self.policy == WordEdges::Grep && self.after_invalid
            }
            Assert::BeforeNonWord => {
                !right
                    || self.policy == WordEdges::Grep && matches!(self.next, Some(Unit::Invalid(_)))
            }
        }
    }
}

/// Whether C is in one of RUNS, which are in order.
fn within(runs: &[(char, char)], c: char) -> bool {
    let after = runs.partition_point(|&(_, end)| end < c);
    runs.get(after).is_some_and(|&(start, _)| start <= c)
}

// Keep one input scalar per transition. Expanding mappings such as ß
// to two letters would change both dot width and back-reference lengths.
fn single(mut chars: impl Iterator<Item = char>, original: char) -> char {
    let first = chars.next().unwrap_or(original);
    if chars.next().is_some() {
        original
    } else {
        first
    }
}

/// One-scalar case mapping used by case-insensitive literal transitions.
pub fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    // These have a small letter whose capital is another, or none. The rest are
    // old shapes of Cyrillic letters. To the original they have no case.
    if matches!(
        c,
        'ẞ' | 'ϴ' | '\u{2126}' | '\u{212a}' | '\u{212b}' | '\u{1c80}'..='\u{1c88}'
    ) {
        return c;
    }
    let lower = single(c.to_lowercase(), c);
    let upper = single(lower.to_uppercase(), lower);
    single(upper.to_lowercase(), lower)
}

pub(crate) fn upper(c: char) -> char {
    single(c.to_uppercase(), c)
}

/// The letters with a case beside that of `fold` and its capital, after the letter
/// that they fold to.
const CASES: [(char, &str); 20] = [
    ('i', "ı"),
    ('s', "ſ"),
    ('ǆ', "ǅ"),
    ('ǉ', "ǈ"),
    ('ǌ', "ǋ"),
    ('ǳ', "ǲ"),
    ('β', "ϐ"),
    ('ε', "ϵ"),
    ('θ', "ϑ"),
    ('ι', "\u{345}\u{1fbe}"),
    ('κ', "ϰ"),
    ('μ', "\u{b5}"),
    ('π', "ϖ"),
    ('ρ', "ϱ"),
    ('σ', "ς"),
    ('φ', "ϕ"),
    ('ṡ', "ẛ"),
    ('ᾳ', "ᾼ"),
    ('ῃ', "ῌ"),
    ('ῳ', "ῼ"),
];

/// Every character that folds to what C folds to, C included.
pub fn cases(c: char) -> impl Iterator<Item = char> {
    let low = fold(c);
    let high = Some(upper(low)).filter(|&high| high != low && fold(high) == low);
    let rest = CASES.iter().find(|entry| entry.0 == low);
    // The Greek letters with an iota below have their capitals eight places on.
    let iota = matches!(low, '\u{1f80}'..='\u{1faf}').then(|| u32::from(low) + 8);
    let rest = rest.map_or("", |entry| entry.1).chars();
    let rest = rest.chain(iota.and_then(char::from_u32));
    [low].into_iter().chain(high).chain(rest)
}

#[test]
fn every_case_of_a_letter_is_known() {
    let mut all = std::collections::BTreeMap::<char, Vec<char>>::new();
    for c in '\0'..=char::MAX {
        all.entry(fold(c)).or_default().push(c);
    }
    for (low, expected) in all {
        let mut found: Vec<char> = cases(low).collect();
        found.sort();
        assert_eq!(found, expected, "{low:?}");
    }
}

impl Prog {
    fn same(&self, a: char, b: char) -> bool {
        a == b || self.icase && self.fold(a) == self.fold(b)
    }
    fn folding(&self) -> fn(char) -> char {
        self.cases.map_or(fold, |cases| cases.fold)
    }
    fn fold(&self, c: char) -> char {
        self.folding()(c)
    }
    /// Every character that stands for C without regard to case, C included.
    fn cases(&self, c: char) -> Vec<char> {
        match self.cases {
            Some(cases) => (cases.all)(c),
            None => cases(c).collect(),
        }
    }

    fn same_byte(&self, a: u8, b: u8) -> bool {
        a == b || self.latin1_icase && self.same(a.into(), b.into())
    }

    /// Whether the text has this byte of the pattern wherever it matches, and
    /// nowhere as a part of a character.
    fn exact(&self, b: u8) -> bool {
        self.charset == Charset::Bytes && (b.is_ascii() || !(self.icase && self.latin1_icase))
    }

    /// Whether INST takes all characters outside ASCII, or none. A no can be wrong.
    fn alike(&self, inst: Inst) -> bool {
        let plain =
            |c: char| c.is_ascii() && (!self.icase || self.cases(c).iter().all(char::is_ascii));
        match inst {
            Inst::Rune(unit) => unit.scalar().is_none_or(plain),
            Inst::Word(_) | Inst::Space(_) => false,
            Inst::Assert(a) => !matches!(
                a,
                Assert::WordBoundary
                    | Assert::NotWordBoundary
                    | Assert::WordStart
                    | Assert::WordEnd
                    | Assert::AfterNonWord
                    | Assert::BeforeNonWord
            ),
            Inst::Bracket(i) => {
                let mut items = self.brackets[i as usize].items.iter();
                items.all(|item| match *item {
                    Item::Scalar(c) => plain(c),
                    Item::Range(_, end) => end.is_ascii() && (!self.icase || self.closed),
                    _ => false,
                })
            }
            _ => true,
        }
    }

    /// The ASCII characters that the instruction at PC takes.
    fn takes_ascii(&self, pc: u32) -> u128 {
        let masks = self.masks.get_or_init(|| {
            let one = |inst: &Inst| scanner::ascii(self, *inst);
            self.insts.iter().map(one).collect()
        });
        masks[pc as usize]
    }

    fn takes(&self, inst: Inst, unit: Unit) -> bool {
        let c = match unit {
            Unit::Scalar(c) => c,
            Unit::Invalid(b) if self.charset == Charset::Bytes => {
                return match inst {
                    Inst::Rune(Unit::Invalid(own)) => self.same_byte(own, b),
                    // It is a character, but in no class.
                    Inst::Any | Inst::AnyButNewline => true,
                    Inst::Word(negate) | Inst::Space(negate) => negate,
                    Inst::Bracket(i) => {
                        let set = &self.brackets[i as usize];
                        let c = char::from(b);
                        let latin1 = self.icase && self.latin1_icase;
                        let hit = set.items.iter().any(|item| match *item {
                            Item::Invalid(own) => self.same_byte(own, b),
                            Item::Range(lo, hi) => {
                                let test = |c| (lo..=hi).contains(&c);
                                test(c)
                                    || latin1
                                        && (test(fold(c)) || test(single(c.to_uppercase(), c)))
                            }
                            Item::Runs(ref runs) => within(runs, c),
                            _ => false,
                        });
                        hit != set.negate
                    }
                    _ => false,
                };
            }
            Unit::Invalid(b) => {
                return matches!(inst, Inst::Rune(Unit::Invalid(a)) if self.same_byte(a, b));
            }
        };
        match inst {
            Inst::Rune(r) => r.scalar().is_some_and(|a| self.same(a, c)),
            Inst::Word(negate) => self.word_edges.boundary_word(unit) != negate,
            Inst::Space(negate) => Class::Space.matches(c) != negate,
            Inst::Any => true,
            Inst::AnyButNewline => c != '\n',
            Inst::Bracket(i) => {
                let b = &self.brackets[i as usize];
                if b.negate && self.sets_stop && c == '\n' {
                    return false;
                }
                let icase = self.icase && !self.closed;
                let hit = b.items.iter().any(|item| {
                    if let Item::Runs(runs) = item {
                        // The ends of the range were folded in the same way.
                        let c = if icase { upper(c) } else { c };
                        return within(runs, c);
                    }
                    let test = |ch: char| match *item {
                        Item::Invalid(_) | Item::Runs(_) => false,
                        Item::Class(class) => class.matches(ch),
                        Item::Scalar(s) | Item::Equivalent(s) => {
                            s == ch || icase && self.same(s, ch)
                        }
                        Item::Range(lo, hi) => (lo..=hi).contains(&ch),
                    };
                    test(c) || icase && (test(fold(c)) || test(single(c.to_uppercase(), c)))
                });
                hit != b.negate
            }
            _ => false,
        }
    }
}

/// The length of the symbol at the start of an expression: an escape, a bracket
/// expression, or one byte.
pub fn symbol(rest: &[u8]) -> usize {
    match rest[0] {
        b'\\' => rest.len().min(2),
        b'[' => {
            // A `]` that comes first, and those of `[:class:]`, close nothing.
            let mut at = 1 + usize::from(rest.get(1) == Some(&b'^'));
            at += usize::from(rest.get(at) == Some(&b']'));
            while at < rest.len() && rest[at] != b']' {
                if let Some(&kind @ (b':' | b'.' | b'=')) =
                    rest.get(at + 1).filter(|_| rest[at] == b'[')
                {
                    let close = rest[at + 2..].windows(2).position(|w| w == [kind, b']']);
                    at += close.map_or(0, |n| n + 3);
                }
                at += 1;
            }
            rest.len().min(at + 1)
        }
        _ => 1,
    }
}

/// Whether PATTERN has a class such as `[:space:]` without the brackets around it, which
/// GNU's grep and sed refuse: a bracket expression of single characters, the first and the
/// last of them colons.
pub fn bare_class(pattern: &[u8]) -> bool {
    let mut rest = pattern;
    while !rest.is_empty() {
        let (this, after) = rest.split_at(symbol(rest));
        rest = after;
        let Some(inner) = this.strip_prefix(b"[").and_then(|s| s.strip_suffix(b"]")) else {
            continue;
        };
        let inner = inner.strip_prefix(b"^").unwrap_or(inner);
        let Some(name) = inner.strip_prefix(b":").and_then(|s| s.strip_suffix(b":")) else {
            continue;
        };
        let nested = |w: &[u8]| matches!(w, [b'[', b':' | b'.' | b'=']);
        if !name.is_empty() && !name.contains(&b'-') && !name.windows(2).any(nested) {
            return true;
        }
    }
    false
}

/// Translate a pattern in the syntax of Emacs, which find, locate, updatedb,
/// and m4 share, to a basic expression. Grouping and alternation are the same,
/// + and ? repeat unless quoted, a brace is only a brace, and a bracket set has
/// no character classes.
pub fn emacs(pattern: &[u8]) -> Vec<u8> {
    emacs_with(pattern, b".")
}

/// The same with what a period stands for.
fn emacs_with(pattern: &[u8], period: &[u8]) -> Vec<u8> {
    let mut result = Vec::new();
    let mut rest = pattern;
    while let Some((&c, after)) = rest.split_first() {
        rest = after;
        match (c, rest.first()) {
            (b'\\', Some(&next)) => {
                if !matches!(next, b'+' | b'?' | b'{' | b'}') {
                    result.push(c)
                }
                result.push(next);
                rest = &rest[1..];
            }
            (b'+' | b'?', _) => result.extend([b'\\', c]),
            (b'.', _) => result.extend(period),
            (b'[', _) => {
                result.push(c);
                rest = emacs_set(rest, &mut result);
            }
            _ => result.push(c),
        }
    }
    result
}

/// Copy a set after its opening bracket, and return what follows it.
fn emacs_set<'a>(mut rest: &'a [u8], result: &mut Vec<u8>) -> &'a [u8] {
    let opening = usize::from(rest.starts_with(b"^"));
    let opening = opening + usize::from(rest[opening..].starts_with(b"]"));
    result.extend(&rest[..opening]);
    rest = &rest[opening..];
    while let Some((&c, after)) = rest.split_first() {
        let named = match after.first() {
            Some(&kind @ (b'.' | b'=')) if c == b'[' => after[1..]
                .windows(2)
                .position(|end| end == [kind, b']'])
                .map(|n| n + 4),
            _ => None,
        };
        if let Some(n) = named {
            result.extend(&rest[..n]);
            rest = &rest[n..];
            continue;
        }
        rest = after;
        if c == b'[' && rest.starts_with(b":") {
            result.extend(b"[.[.]");
            continue;
        }
        result.push(c);
        if c == b']' {
            break;
        }
    }
    rest
}

/// The names of the syntaxes that find and locate know.
pub const SYNTAXES: [&str; 13] = [
    "findutils-default",
    "ed",
    "emacs",
    "gnu-awk",
    "grep",
    "posix-awk",
    "awk",
    "posix-basic",
    "posix-egrep",
    "egrep",
    "posix-extended",
    "posix-minimal-basic",
    "sed",
];

/// Whether SYNTAXES has `name`, or the message about it.
pub fn known_syntax(name: &str) -> Result<(), String> {
    if SYNTAXES.contains(&name) {
        return Ok(());
    }
    Err(format!(
        "Unknown regular expression type ‘{name}’; valid types are ‘{}’.",
        SYNTAXES.join("’, ‘")
    ))
}

/// Compile `pattern` in one of the SYNTAXES.
pub fn in_syntax(
    name: &str,
    pattern: &[u8],
    icase: bool,
    places: OfLocale,
) -> Result<Regex, Error> {
    let pattern = match name {
        // Measured: in the syntax of Emacs alone, a period is no newline.
        "emacs" => emacs_with(pattern, b"[^\n]"),
        "findutils-default" => emacs(pattern),
        "posix-minimal-basic" => {
            let mut result = Vec::new();
            let mut source = pattern.iter().copied();
            while let Some(c) = source.next() {
                match (c, source.clone().next()) {
                    (b'\\', Some(next)) => {
                        source.next();
                        if !matches!(next, b'+' | b'?' | b'|') {
                            result.push(c);
                        }
                        result.push(next);
                    }
                    _ => result.push(c),
                }
            }
            result
        }
        _ => pattern.to_vec(),
    };
    let extended = matches!(
        name,
        "gnu-awk" | "posix-awk" | "awk" | "posix-egrep" | "egrep" | "posix-extended"
    );
    let options = Options {
        extended,
        icase,
        sed: name == "sed",
        charset: Charset::of_locale(),
        places,
        empty_ranges: matches!(name, "emacs" | "findutils-default"),
        ..Default::default()
    };
    Regex::new_bytes(&pattern, options)
}

#[cfg(test)]
mod syntax_tests {
    use super::*;

    #[test]
    fn emacs_patterns() {
        for (typed, basic) in [
            (r"a+\+?\?", r"a\++\??"),
            (r"\(a\|b\{2\}\)", r"\(a\|b{2}\)"),
            (r"[]+?]+", r"[]+?]\+"),
            (r"[^]\]?", r"[^]\]\?"),
            (r"[[:alpha:]]", r"[[.[.]:alpha:]]"),
            (r"[[.].][=+=]]+", r"[[.].][=+=]]\+"),
            (r"[a", r"[a"),
            (r"a\", r"a\"),
        ] {
            assert_eq!(
                emacs(typed.as_bytes()),
                basic.as_bytes(),
                "{typed} {}",
                emacs(typed.as_bytes()).escape_ascii()
            );
        }
    }
}
