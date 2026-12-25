use crate::options::Options;
use bu_bytes::{Charset, Unit};
use std::{io, ops::Range};

enum Pattern {
    Posix(bu_regex::Union),
    Fragments(bu_regex::Union),
    Perl(bu_pcre::Regex),
}

fn diagnostic(e: bu_regex::Error) -> String {
    e.regcomp(b"").into()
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
    fn warn(&mut self, operator: &str) {
        if !self.too_big {
            let text = format!("grep: warning: {operator} at start of expression");
            self.warnings.push(text);
        }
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
                            return Err(bu_regex::Error::Bounds.regcomp(rest).into());
                        }
                        out.push(b'\\');
                    }
                    Some((low, high, after)) => {
                        if start && byte == b'{' {
                            self.warn("{...}");
                        } else if start {
                            self.warn(char::from(byte).encode_utf8(&mut [0; 4]));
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
pub struct Lines<'a> {
    rough: &'a bu_regex::Union,
    /// What decides if the rough expression finds more lines, and says where the match is.
    perl: Option<&'a bu_pcre::Regex>,
    exact: bool,
}

impl Lines<'_> {
    /// The first line of BLOCK with a match, without its LF. FROM is where a line starts.
    pub fn line(&self, block: &[u8], from: usize) -> io::Result<Option<Range<usize>>> {
        let mut from = from;
        while let Some(line) = self.rough.line(block, from).map_err(io::Error::other)? {
            let perl = self.perl.filter(|_| !self.exact);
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

    /// The first line of BLOCK that may have a match, where asking for it is as good as
    /// being sure.
    pub fn candidate(&self, block: &[u8], from: usize) -> io::Result<Option<Range<usize>>> {
        self.rough.candidate(block, from).map_err(io::Error::other)
    }

    pub fn find(&self, line: &[u8], from: usize) -> io::Result<Option<Range<usize>>> {
        match self.perl {
            Some(re) => re.find_at_bytes(line, from).map_err(io::Error::other),
            None => self
                .rough
                .find_at_bytes(line, from)
                .map_err(io::Error::other),
        }
    }
}

pub struct Search {
    charset: Charset,
    literals: crate::literals::Trie,
    regex: Vec<Pattern>,
    /// What finds the lines that a Perl pattern may match, and whether it matches them all.
    outline: Option<(bu_regex::Union, bool)>,
    prefixes: Option<crate::literals::Trie>,
    word: bool,
    exact: bool,
}

fn word(unit: Unit) -> bool {
    let class = bu_locale::Class::Alnum;
    unit.scalar().is_some_and(|c| c == '_' || class.matches(c))
}

pub(super) fn starts_word(charset: Charset, s: &[u8]) -> bool {
    charset.units(s).next().is_some_and(word)
}
pub(super) fn ends_word(charset: Charset, s: &[u8]) -> bool {
    charset.units(s).next_back().is_some_and(word)
}
pub(super) fn advance(charset: Charset, s: &[u8], pos: usize) -> Option<usize> {
    charset.units(&s[pos..]).next().map(|c| pos + c.width())
}

impl Search {
    pub fn new(o: &Options) -> Result<Self, String> {
        if o.mode == 'P' && o.patterns.len() > 1 {
            return Err("the -P option only supports a single pattern".into());
        }
        let mut literals = crate::literals::Trie::new(o.fold, o.charset);
        let mut outline = None;
        let mut regex = Vec::new();
        let mut arms = Vec::new();
        let mut fragments = Vec::new();
        let mut prefixes = Some(crate::literals::Trie::new(o.fold, o.charset));
        let mut notes = Notes::default();
        for raw in &o.patterns {
            let plain = !raw.iter().any(|b| br"\.^$[](){}*+?|".contains(b));
            // Text that folding or splitting can turn into something else
            // needs the literal trie, and so does a large set.
            let safe = raw.is_ascii()
                || o.charset == Charset::Bytes
                || !o.fold && std::str::from_utf8(raw).is_ok();
            if o.mode != 'P'
                && (plain || o.mode == 'F')
                && safe
                && raw.len() <= 64
                && o.patterns.len() <= 16
            {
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
                    .map_err(|e| format!("(standard input): {e}"))?;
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
                    return Err("character class syntax is [[:space:]], not [:space:]".into());
                }
            }
            let raw = &*if o.mode == 'E' {
                notes.extended(raw)?
            } else {
                anchored_operators(raw)
            };
            let arm = bu_regex::Regex::new_bytes(
                raw,
                bu_regex::Options {
                    charset: o.charset,
                    extended: o.mode == 'E',
                    word_edges: bu_regex::WordEdges::Grep,
                    icase: o.fold,
                    places: bu_nls::own_places,
                    plain_digits: true,
                    ..Default::default()
                },
            )
            .map_err(|err| err.regcomp(raw).to_string())?;
            let (key, literal) = arm.literal_prefix();
            if literal {
                literals.insert(key.as_bytes());
            } else if key.is_empty() {
                prefixes = None;
            } else if let Some(trie) = &mut prefixes {
                trie.insert(key.as_bytes());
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
            return Err("regular expression too big".into());
        }
        literals.finish();
        if !fragments.is_empty() {
            regex.push(Pattern::Fragments(
                bu_regex::Regex::union(fragments, o.word, o.exact).map_err(diagnostic)?,
            ));
        }
        if let Some(trie) = &mut prefixes {
            trie.finish();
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
            regex,
            word: o.word && !o.exact,
            exact: o.exact,
        })
    }

    /// The one expression that decides about a line, if there is one. With
    /// back-references a line can fail, and must not before those ahead of it
    /// are selected and printed.
    pub fn lines(&self) -> Option<Lines<'_>> {
        let (rough, perl, exact) = match (&self.regex[..], &self.outline) {
            ([Pattern::Posix(re)], _) if self.literals.is_empty() && !re.has_backrefs() => {
                (re, None, true)
            }
            ([Pattern::Perl(perl)], Some((rough, exact))) => (rough, Some(perl), *exact),
            _ => return None,
        };
        Some(Lines { rough, perl, exact })
    }

    // An empty vector inside Some can represent a
    // zero-width match. It counts but emits no -o row.
    pub fn spans(&self, bytes: &[u8], all: bool) -> Result<Option<Vec<Range<usize>>>, String> {
        let mut spans = None;
        let mut pos = 0;
        let ascii = bytes.is_ascii();
        // A failed search stays exhausted. A later hit remains valid until
        // another arm consumes its start. Reconsider overlaps at the new cursor.
        let regex = if self
            .prefixes
            .as_ref()
            .is_some_and(|t| t.find(bytes, 0, false, false, ascii).is_none())
        {
            &[][..]
        } else {
            &self.regex[..]
        };
        if !all {
            let literal = self.literals.find(bytes, 0, self.word, self.exact, ascii);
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
                        self.literals.find(bytes, pos, self.word, self.exact, ascii)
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
