use crate::options::Options;
use bu_bytes::{Charset, Unit};
use bu_messages::tr;
use std::{borrow::Cow, collections::HashMap, io, ops::Range};

/// Up to this many patterns are always in one expression.
const MANY: usize = 16;

enum Pattern {
    Posix(bu_regex::Union),
    Fragments(bu_regex::Union),
    Perl(bu_pcre::Regex),
}

/// What is wrong with an expression, in the language of the user.
fn said(words: &str) -> String {
    bu_messages::known_or(words).into_owned()
}

fn diagnostic(e: bu_regex::Error) -> String {
    said(e.regcomp(b""))
}

/// The length of the symbol at the start of an expression: an escape, a bracket
/// expression, or one byte.
fn symbol(rest: &[u8]) -> usize {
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

/// The bounds of the interval that REST starts with, and the text after it. A
/// number too large to hold becomes the largest.
fn interval(rest: &[u8]) -> Option<(u32, Option<u32>, &[u8])> {
    let number = |s: &[u8]| {
        s.iter().try_fold(0u32, |n, b| {
            let digit = b.is_ascii_digit().then(|| u32::from(b - b'0'))?;
            Some(n.saturating_mul(10).saturating_add(digit))
        })
    };
    let rest = rest.strip_prefix(b"{")?;
    let end = rest
        .iter()
        .position(|b| !b.is_ascii_digit() && *b != b',')?;
    let body = &rest[..end];
    let after = rest[end..].strip_prefix(b"}")?;
    let (low, high) = match body.iter().position(|b| *b == b',') {
        Some(comma) => (&body[..comma], &body[comma + 1..]),
        None if body.is_empty() => return None,
        None => (body, body),
    };
    let most = number(high)?;
    let most = (!high.is_empty()).then_some(most);
    Some((number(low)?, most, after))
}

/// What grep says of the repetitions that have nothing to repeat.
#[derive(Default)]
struct Notes {
    warnings: Vec<String>,
    /// An interval was too large, which ends the search for more.
    too_big: bool,
}
impl Notes {
    fn warn(&mut self, operator: u8) {
        let text = match operator {
            _ if self.too_big => return,
            b'*' => tr!("* at start of expression"),
            b'+' => tr!("+ at start of expression"),
            b'?' => tr!("? at start of expression"),
            _ => tr!("{...} at start of expression"),
        };
        self.warnings.push(format!("grep: {}", tr!("warning: %s", text)));
    }
    /// Drop the repetitions that a branch of an extended expression starts
    /// with, and those of an anchor. One that allows none drops the anchor. An
    /// interval that starts a branch and ends before it begins is text.
    fn extended(&mut self, raw: &[u8]) -> Result<Vec<u8>, String> {
        const REPEAT_MAX: u32 = 32767;
        let mut out = Vec::with_capacity(raw.len() + 1);
        // At the start of a branch, or after what no longer is but has
        // nothing to repeat: an interval that was dropped, or an anchor.
        let (mut start, mut dropped) = (true, false);
        // The length of an anchor just before.
        let mut anchor = 0;
        let mut rest = raw;
        while let Some(&byte) = rest.first() {
            if start || dropped {
                let found = match (byte, interval(rest)) {
                    (b'*' | b'?', _) => Some((0, None, &rest[1..])),
                    (b'+', _) => Some((1, None, &rest[1..])),
                    (_, found) => found,
                };
                match found {
                    Some((low, Some(high), _)) if low > high => {
                        if dropped {
                            return Err(said(bu_regex::Error::Bounds.regcomp(rest)));
                        }
                        out.push(b'\\');
                    }
                    Some((low, high, after)) => {
                        if start {
                            self.warn(byte);
                        }
                        self.too_big |= high.is_some_and(|n| n > REPEAT_MAX);
                        if low == 0 {
                            out.truncate(out.len() - std::mem::take(&mut anchor));
                        }
                        if byte == b'{' {
                            (start, dropped) = (false, true);
                        }
                        rest = after;
                        continue;
                    }
                    None => (),
                }
            }
            let (this, after) = rest.split_at(symbol(rest));
            let anchors = matches!(byte, b'^' | b'$')
                || matches!(this, [b'\\', b'b' | b'B' | b'<' | b'>' | b'`' | b'\'']);
            // The original holds a pattern to a \b or a \< whatever follows it.
            let word = matches!(this, [b'\\', b'b' | b'B' | b'<' | b'>']);
            anchor = if anchors && !word { this.len() } else { 0 };
            start = start && anchors || matches!(byte, b'(' | b'|');
            dropped = anchors && !start;
            out.extend_from_slice(this);
            rest = after;
        }
        Ok(out)
    }
}

/// A basic expression, with the operators that follow a leading `^` made text,
/// as they are where nothing comes before them.
fn anchored_operators(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 1);
    let mut start = true;
    let mut rest = raw;
    while !rest.is_empty() {
        let (this, after) = rest.split_at(symbol(rest));
        out.extend_from_slice(this);
        rest = after;
        if start && this == b"^" {
            match rest {
                [b'\\', b'{' | b'+' | b'?', ..] => {
                    out.push(rest[1]);
                    rest = &rest[2..];
                }
                [b'*', ..] => {
                    out.extend_from_slice(br"\*");
                    rest = &rest[1..];
                }
                _ => (),
            }
        }
        start = matches!(this, br"\(" | br"\|");
    }
    out
}

impl Pattern {
    fn find(
        &self,
        charset: Charset,
        bytes: &[u8],
        mut from: usize,
    ) -> Result<Option<Range<usize>>, String> {
        // A preceding literal can end inside a valid scalar.
        while !matches!(self, Self::Fragments(_)) && !charset.is_boundary(bytes, from) {
            from += 1;
        }
        match self {
            Self::Posix(re) | Self::Fragments(re) => {
                re.find_at_bytes(bytes, from).map_err(diagnostic)
            }
            Self::Perl(re) => re.find_at_bytes(bytes, from).map_err(|e| e.to_string()),
        }
    }
}

impl Pattern {
    fn is_match(&self, bytes: &[u8]) -> Result<bool, String> {
        match self {
            Self::Posix(re) | Self::Fragments(re) => re.is_match_bytes(bytes).map_err(diagnostic),
            Self::Perl(re) => re.is_match_bytes(bytes).map_err(|e| e.to_string()),
        }
    }
}

/// A search in a block of whole lines.
#[derive(Clone, Copy)]
pub enum Lines<'a> {
    /// For any of many texts.
    Texts(&'a Search),
    /// For many patterns, some of them texts and the others in one expression. The
    /// starts are there if every match has one.
    Many(&'a Search, &'a bu_regex::Union, Option<&'a Starts>),
    Expression {
        rough: &'a bu_regex::Union,
        /// What decides if the rough expression finds more lines, and says where the
        /// match is.
        perl: Option<&'a bu_pcre::Regex>,
        exact: bool,
    },
}

/// The next match of the texts and that of the expression of `Lines::Many` in a line, once
/// each is known. The inner one is none if there are no more.
pub type Pending = [Option<Option<Range<usize>>>; 2];

impl Lines<'_> {
    /// The first line of BLOCK with a match, without its LF. FROM is where a line starts.
    pub fn line(&self, block: &[u8], from: usize) -> io::Result<Option<Range<usize>>> {
        let (rough, perl) = match *self {
            Self::Texts(s) => return Ok(s.literals.line(block, from, s.word, s.exact)),
            Self::Many(s, re, starts) => {
                return s.many(block, from, re, starts).map_err(io::Error::other);
            }
            Self::Expression { rough, perl, exact } => (rough, perl.filter(|_| !exact)),
        };
        let mut from = from;
        while let Some(line) = rough.line(block, from).map_err(io::Error::other)? {
            if perl
                .map_or(Ok(true), |re| re.is_match_bytes(&block[line.clone()]))
                .map_err(io::Error::other)?
            {
                return Ok(Some(line));
            }
            from = line.end + 1;
        }
        Ok(None)
    }

    /// How many lines of BLOCK have a match. It ends at an LF.
    pub fn count(&self, block: &[u8]) -> io::Result<usize> {
        if let Self::Expression { rough, perl, exact } = self {
            if perl.is_none() || *exact {
                return rough.count(block).map_err(io::Error::other);
            }
        }
        let (mut from, mut count) = (0, 0);
        while let Some(line) = self.line(block, from)? {
            from = line.end + 1;
            count += 1;
        }
        Ok(count)
    }

    /// The first line of BLOCK that may have a match, where asking for it is as good as
    /// being sure.
    pub fn candidate(&self, block: &[u8], from: usize) -> io::Result<Option<Range<usize>>> {
        match self {
            Self::Texts(_) | Self::Many(..) => self.line(block, from),
            Self::Expression { rough, .. } => {
                rough.candidate(block, from).map_err(io::Error::other)
            }
        }
    }

    /// The next match in LINE at FROM or later. PENDING is for the later calls for this line,
    /// so that a side without a match does not read the rest of it again for each of them.
    pub fn find(
        &self,
        line: &[u8],
        from: usize,
        pending: &mut Pending,
    ) -> io::Result<Option<Range<usize>>> {
        match self {
            Self::Texts(s) => Ok(s.literals.find(line, from, s.word, s.exact)),
            Self::Many(s, re, _) => {
                let [text, other] = pending;
                let over = |known: &Option<Option<Range<usize>>>| match known {
                    Some(found) => found.as_ref().is_some_and(|r| r.start < from),
                    None => true,
                };
                if over(text) {
                    *text = Some(s.literals.find(line, from, s.word, s.exact));
                }
                if over(other) {
                    // A text can end inside a character.
                    let places = from..=line.len();
                    let from = places.into_iter().find(|&i| s.charset.is_boundary(line, i));
                    let from = from.unwrap_or(line.len());
                    *other = Some(re.find_at_bytes(line, from).map_err(io::Error::other)?);
                }
                let both = [text, other].into_iter().flatten().flatten();
                Ok(both
                    .max_by_key(|r| (std::cmp::Reverse(r.start), r.end))
                    .cloned())
            }
            Self::Expression { perl: Some(re), .. } => {
                re.find_at_bytes(line, from).map_err(io::Error::other)
            }
            Self::Expression { rough, .. } => {
                rough.find_at_bytes(line, from).map_err(io::Error::other)
            }
        }
    }
}

/// The texts that the matches of many patterns start with.
pub struct Starts {
    set: bu_regex::literals::Set,
    /// Each pattern that is not a text itself.
    patterns: Vec<bu_regex::Union>,
    /// Those that start with the text of a state, or none for a pattern that is it.
    owners: HashMap<u32, Vec<Option<usize>>>,
}

impl Starts {
    fn new(set: bu_regex::literals::Set) -> Self {
        Self {
            set,
            patterns: Vec::new(),
            owners: HashMap::new(),
        }
    }
    fn insert(&mut self, key: &[u8], pattern: Option<usize>) {
        let number = self.set.insert(key);
        self.owners.entry(number).or_default().push(pattern);
    }
    fn finish(&mut self) {
        let numbers = self.set.finish();
        let owners = std::mem::take(&mut self.owners).into_iter();
        self.owners = owners
            .map(|(number, list)| (numbers[number as usize], list))
            .collect();
    }
}

pub struct Search {
    charset: Charset,
    literals: bu_regex::literals::Set,
    regex: Vec<Pattern>,
    /// What finds the lines that a Perl pattern may match, and whether it matches them all.
    outline: Option<(bu_regex::Union, bool)>,
    /// The texts that the matches of all patterns in expressions start with, if all have
    /// one. Where there are many patterns, those of the literals are there too.
    prefixes: Option<Starts>,
    /// There are so many patterns that their starts are worth a search.
    many: bool,
    word: bool,
    exact: bool,
}

fn word(unit: Unit) -> bool {
    let class = bu_locale::Class::Alnum;
    unit.scalar().is_some_and(|c| c == '_' || class.matches(c))
}

pub(super) fn advance(charset: Charset, s: &[u8], pos: usize) -> Option<usize> {
    charset.units(&s[pos..]).next().map(|c| pos + c.width())
}

impl Search {
    pub fn new(o: &Options) -> Result<Self, String> {
        if o.mode == 'P' && o.patterns.len() > 1 {
            return Err(tr!("the -P option only supports a single pattern").into());
        }
        let mut literals = bu_regex::literals::Set::new(o.fold, o.charset, word);
        let mut outline = None;
        let mut regex = Vec::new();
        let mut arms = Vec::new();
        let mut fragments = Vec::new();
        let mut prefixes = Some(Starts::new(bu_regex::literals::Set::new(o.fold, o.charset, word)));
        let many = o.patterns.len() > MANY;
        let mut texts: Vec<Cow<[u8]>> = Vec::new();
        let mut anchored = true;
        let mut notes = Notes::default();
        let compile = |raw: &[u8]| {
            let options = bu_regex::Options {
                charset: o.charset,
                extended: o.mode == 'E',
                word_edges: bu_regex::WordEdges::Grep,
                icase: o.fold,
                places: bu_nls::own_places,
                plain_digits: true,
                ..Default::default()
            };
            bu_regex::Regex::new_bytes(raw, options).map_err(|err| said(err.regcomp(raw)))
        };
        for raw in &o.patterns {
            let plain = !raw.iter().any(|b| br"\.^$[](){}*+?|".contains(b));
            // Text that can start or end inside a character is searched for
            // among the literals, and so is a large set.
            let safe = o.charset == Charset::Bytes || std::str::from_utf8(raw).is_ok();
            if o.mode != 'P' && (plain || o.mode == 'F') && safe && raw.len() <= 64 && !many {
                let mut key = Vec::new();
                for &b in raw {
                    if br"\.^$[*".contains(&b) {
                        key.push(b'\\');
                    }
                    key.push(b);
                }
                arms.push(
                    bu_regex::Regex::new_bytes(
                        &key,
                        bu_regex::Options {
                            charset: o.charset,
                            extended: false,
                            word_edges: bu_regex::WordEdges::Grep,
                            icase: o.fold,
                            ..Default::default()
                        },
                    )
                    .map_err(diagnostic)?,
                );
                prefixes = None;
                continue;
            }
            if o.mode == 'F' || (o.mode != 'P' && plain) {
                literals.insert(raw);
                texts.push(Cow::Borrowed(raw));
                continue;
            }
            if o.mode == 'P' {
                let (left, right): (&[u8], &[u8]) = if o.word && !o.exact {
                    (br"(?<!\w)(?:", br")(?!\w)")
                } else {
                    (b"", b"")
                };
                let options = bu_pcre::Options {
                    charset: o.charset,
                    icase: o.fold,
                    whole: o.exact,
                };
                let expr = [left, raw, right].concat();
                let re = bu_pcre::Regex::with_options(&expr, options).map_err(|e| e.to_string())?;
                // The original tries an empty line first, before it reads a file.
                re.is_match_bytes(b"")
                    .map_err(|e| format!("{}: {e}", tr!("(standard input)")))?;
                prefixes = None;
                // The lines are taken apart by the locale, so the pattern has to go by it too.
                let same = re.outline().filter(|outline| outline.charset == o.charset);
                outline = same.and_then(|outline| {
                    let options = bu_regex::Options {
                        charset: o.charset,
                        ..Default::default()
                    };
                    let rough = bu_regex::Regex::new_bytes(&outline.extended, options).ok()?;
                    let rough = bu_regex::Regex::union(vec![rough], false, false).ok()?;
                    Some((rough, outline.exact))
                });
                regex.push(Pattern::Perl(re));
                continue;
            }
            if let Some(name) = raw.strip_prefix(b"[:").and_then(|r| r.strip_suffix(b":]")) {
                if !name.is_empty() && name.iter().all(u8::is_ascii_alphabetic) {
                    return Err(tr!("character class syntax is [[:space:]], not [:space:]").into());
                }
            }
            let raw = &*if o.mode == 'E' {
                notes.extended(raw)?
            } else {
                anchored_operators(raw)
            };
            let arm = compile(raw)?;
            let (key, literal) = arm.literal_prefix();
            let literal = literal && many;
            anchored &= arm.is_anchored();
            if literal {
                literals.insert(key.as_bytes());
                texts.push(Cow::Owned(key.into_bytes()));
            } else if key.is_empty() {
                prefixes = None;
            } else if let Some(starts) = &mut prefixes {
                let single = many && !arm.has_backrefs();
                starts.insert(key.as_bytes(), single.then_some(starts.patterns.len()));
                if single {
                    let again = compile(raw)?;
                    let again = bu_regex::Regex::union(vec![again], o.word, o.exact);
                    starts.patterns.push(again.map_err(diagnostic)?);
                }
            }
            let fragment = o.charset == Charset::Utf8 && std::str::from_utf8(raw).is_err();
            if arm.has_backrefs() {
                // Keep the backtracking budget local to this pattern. A
                // singleton union applies the same -w/-x assertions.
                let union =
                    bu_regex::Regex::union(vec![arm], o.word, o.exact).map_err(diagnostic)?;
                regex.push(if fragment {
                    Pattern::Fragments(union)
                } else {
                    Pattern::Posix(union)
                });
            } else if fragment {
                fragments.push(arm);
            } else if !literal {
                arms.push(arm);
            }
        }
        // An error in any pattern comes before these.
        for warning in &notes.warnings {
            bu_sys::eprintln!("{warning}");
        }
        if notes.too_big {
            return Err(tr!("regular expression too big").into());
        }
        literals.finish();
        if !fragments.is_empty() {
            regex.push(Pattern::Fragments(
                bu_regex::Regex::union(fragments, o.word, o.exact).map_err(diagnostic)?,
            ));
        }
        // One expression passes the rest of a line where no pattern can start any more.
        let many = many && !(anchored && texts.is_empty());
        if let Some(starts) = &mut prefixes {
            if many && !arms.is_empty() {
                for text in &texts {
                    starts.insert(text, None);
                }
            }
            starts.finish();
        }
        // An empty text is everywhere, also after the last line of a block.
        if texts.iter().any(|text| text.is_empty()) {
            prefixes = None;
        }
        if !arms.is_empty() {
            regex.push(Pattern::Posix(
                bu_regex::Regex::union(arms, o.word, o.exact).map_err(diagnostic)?,
            ));
        }
        Ok(Self {
            charset: o.charset,
            literals,
            outline,
            prefixes,
            many,
            regex,
            word: o.word && !o.exact,
            exact: o.exact,
        })
    }

    /// The one search that decides about a line, if there is one. With
    /// back-references a line can fail, and must not before those ahead of it
    /// are selected and printed.
    pub fn lines(&self) -> Option<Lines<'_>> {
        let (rough, perl, exact) = match (&self.regex[..], &self.outline) {
            ([], _) => return Some(Lines::Texts(self)),
            ([Pattern::Posix(re)], _) if !re.has_backrefs() => {
                if self.many || !self.literals.is_empty() {
                    let starts = self.prefixes.as_ref().filter(|_| self.many);
                    return Some(Lines::Many(self, re, starts));
                }
                (re, None, true)
            }
            ([Pattern::Perl(perl)], Some((rough, exact))) => (rough, Some(perl), *exact),
            _ => return None,
        };
        Some(Lines::Expression { rough, perl, exact })
    }

    /// The first line of BLOCK with a text or a match of RE, as `Lines` says.
    fn many(
        &self,
        block: &[u8],
        mut from: usize,
        re: &bu_regex::Union,
        starts: Option<&Starts>,
    ) -> Result<Option<Range<usize>>, bu_regex::Error> {
        if let Some(starts) = starts {
            // The bytes read to answer questions. Where they are many, one search for all
            // is faster.
            let (mut read, mut over) = (0, false);
            let first = from;
            let mut line = from..from;
            let found = starts.set.visit(block, from, |at, state| {
                if at >= line.end {
                    let start = block[from..at].iter().rposition(|&b| b == b'\n');
                    from = start.map_or(from, |i| from + i + 1);
                    let end = bu_regex::find_byte(&block[at..], b'\n').unwrap_or(0);
                    line = from..at + end;
                }
                let text = &block[line.clone()];
                let owners = &starts.owners[&state];
                for owner in owners {
                    over = read > 1000 + 4 * (at - first);
                    if over {
                        return Ok(true);
                    }
                    let (hit, count) = match owner {
                        Some(i) => starts.patterns[*i].starts_at(text, at - line.start)?,
                        None if !self.word && !self.exact => (true, 0),
                        None => {
                            let all = &self.literals;
                            let found = all.find(text, 0, self.word, self.exact);
                            (found.is_some(), text.len())
                        }
                    };
                    read += 1 + count;
                    if hit {
                        return Ok(true);
                    }
                }
                Ok(false)
            })?;
            if !over {
                return Ok(found.then_some(line));
            }
        }
        // Neither search goes far past what the other finds.
        while from < block.len() {
            let near = block.len().min(from + 1024) - 1;
            let end =
                bu_regex::find_byte(&block[near..], b'\n').map_or(block.len(), |i| near + i + 1);
            let part = &block[..end];
            let text = self.literals.line(part, from, self.word, self.exact);
            let found = [text, re.line(part, from)?];
            if let Some(line) = found.into_iter().flatten().min_by_key(|line| line.start) {
                return Ok(Some(line));
            }
            from = end;
        }
        Ok(None)
    }

    // An empty vector inside Some can represent a
    // zero-width match. It counts but emits no -o row.
    pub fn spans(&self, bytes: &[u8], all: bool) -> Result<Option<Vec<Range<usize>>>, String> {
        let mut spans = None;
        let mut pos = 0;
        // A failed search stays exhausted. A later hit remains valid until
        // another arm consumes its start. Reconsider overlaps at the new cursor.
        let regex = if self
            .prefixes
            .as_ref()
            .is_some_and(|starts| starts.set.find(bytes, 0, false, false).is_none())
        {
            &[][..]
        } else {
            &self.regex[..]
        };
        if !all {
            let literal = self.literals.find(bytes, 0, self.word, self.exact);
            let mut hit = literal.is_some();
            for re in regex {
                hit = hit || re.is_match(bytes)?;
            }
            return Ok(hit.then(Vec::new));
        }
        let mut pending: Vec<Option<Range<usize>>> = vec![None; 1 + regex.len()];
        let mut first = true;
        loop {
            for (i, slot) in pending.iter_mut().enumerate() {
                if first || slot.as_ref().is_some_and(|r| r.start < pos) {
                    *slot = if i == 0 {
                        self.literals.find(bytes, pos, self.word, self.exact)
                    } else {
                        regex[i - 1].find(self.charset, bytes, pos)?
                    };
                }
            }
            first = false;
            let Some(r) = pending
                .iter()
                .flatten()
                .max_by_key(|r| (std::cmp::Reverse(r.start), r.end))
                .cloned()
            else {
                break;
            };
            let hits = spans.get_or_insert_with(Vec::new);
            if !r.is_empty() {
                pos = r.end;
                hits.push(r);
            } else if let Some(next) = advance(self.charset, bytes, r.end) {
                pos = next;
            } else {
                break;
            }
        }
        Ok(spans)
    }
}

#[test]
fn a_long_line_is_not_read_again_from_each_place() {
    let words = |tail: &str, last: &str| {
        let words = (0..16).map(|i| format!("word{i}{tail}"));
        words.chain([last.to_owned()]).collect::<Vec<_>>()
    };
    let start = std::time::Instant::now();
    for (patterns, word, piece, matches) in [
        (words("", "a.*z"), false, "a", 0),
        (words(".*q", "a.*z"), false, "a", 0),
        (words(".*q", "ab"), true, "xab ", 0),
        (words("", "[0-9]+"), false, "1,", 45_000),
    ] {
        let options = Options {
            mode: 'E',
            charset: Charset::Utf8,
            patterns: patterns.into_iter().map(String::into_bytes).collect(),
            word,
            ..Default::default()
        };
        let search = Search::new(&options).unwrap();
        let lines = search.lines().unwrap();
        let block = piece.repeat(90_000 / piece.len()) + "\n";
        let line = lines.line(block.as_bytes(), 0).unwrap();
        assert_eq!(line.is_some(), matches != 0);
        let (mut from, mut count, mut pending) = (0, 0, Pending::default());
        while let Some(span) = lines.find(block.as_bytes(), from, &mut pending).unwrap() {
            from = span.end;
            count += 1;
        }
        assert_eq!(count, matches);
        assert!(start.elapsed().as_secs() < 10, "{piece}");
    }
}
