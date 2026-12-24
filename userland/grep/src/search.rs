use crate::options::Options;
use bu_bytes::ByteSlice;
use std::ops::Range;

enum Pattern {
    Posix(bu_regex::Union),
    Fragments(bu_regex::Union),
    Perl(bu_pcre::Regex),
}

fn diagnostic(e: bu_regex::Error) -> String {
    e.regcomp(b"").into()
}

/// Drop each repetition that an extended expression starts a branch with, and
/// say so, as grep does. `None` when there is none.
fn leading_repetitions(raw: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(raw.len());
    let mut start = true;
    let mut rest = raw;
    while let Some((&byte, tail)) = rest.split_first() {
        let interval = byte == b'{' && {
            let end = tail.iter().position(|b| !b.is_ascii_digit() && *b != b',');
            let body = &tail[..end.unwrap_or(tail.len())];
            end.is_some_and(|end| tail[end] == b'}')
                && !body.is_empty()
                && body.iter().filter(|b| **b == b',').count() <= 1
        };
        if start && (interval || matches!(byte, b'*' | b'+' | b'?')) {
            if interval {
                eprintln!("grep: warning: {{...}} at start of expression");
                rest = &tail[tail.iter().position(|b| *b == b'}').unwrap() + 1..];
            } else {
                eprintln!("grep: warning: {} at start of expression", char::from(byte));
                rest = tail;
            }
            continue;
        }
        let mut length = 1;
        match byte {
            b'\\' => length = rest.len().min(2),
            b'[' => {
                // A `]` that comes first, and those of `[:class:]`, close nothing.
                let mut at = 1 + usize::from(tail.first() == Some(&b'^'));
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
                length = rest.len().min(at + 1);
            }
            _ => (),
        }
        start = matches!(byte, b'(' | b'|') || start && byte == b'^';
        out.extend_from_slice(&rest[..length]);
        rest = &rest[length..];
    }
    (out.len() != raw.len()).then_some(out)
}

impl Pattern {
    fn find(&self, bytes: &[u8], mut from: usize) -> Result<Option<Range<usize>>, String> {
        // A preceding literal can end inside a valid scalar.
        while !matches!(self, Self::Fragments(_)) && !bytes.is_boundary(from) {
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

pub struct Search {
    literals: crate::literals::Trie,
    regex: Vec<Pattern>,
    prefixes: Option<crate::literals::Trie>,
    word: bool,
    exact: bool,
}

fn word(c: char) -> bool {
    c == '_' || bu_locale::Class::Alnum.matches(c)
}

pub(super) fn starts_word(s: &[u8]) -> bool {
    bu_locale::units(&s[..s.len().min(4)])
        .next()
        .is_some_and(|(c, _)| word(c))
}
pub(super) fn ends_word(s: &[u8]) -> bool {
    bu_locale::units(&s[s.len().saturating_sub(4)..])
        .last()
        .is_some_and(|(c, _)| word(c))
}
fn advance(s: &[u8], pos: usize) -> Option<usize> {
    bu_locale::units(&s[pos..s.len().min(pos + 4)])
        .next()
        .map(|(_, b)| pos + b.len())
}

impl Search {
    pub fn new(o: &Options) -> Result<Self, String> {
        if o.mode == 'P' && o.patterns.len() > 1 {
            return Err("the -P option only supports a single pattern".into());
        }
        let mut literals = crate::literals::Trie::new(o.fold);
        let mut regex = Vec::new();
        let mut arms = Vec::new();
        let mut fragments = Vec::new();
        let mut prefixes = Some(crate::literals::Trie::new(o.fold));
        for raw in &o.patterns {
            let plain = !raw.iter().any(|b| br"\.^$[](){}*+?|".contains(b));
            if o.mode != 'P'
                && plain
                && raw.is_ascii()
                && (1..=32).contains(&raw.len())
                && o.patterns.len() == 1
            {
                // Use the engine's byte scan for one short ASCII key.
                // Sets and raw fragments still use the literal trie.
                arms.push(
                    bu_regex::Regex::new_bytes(
                        raw,
                        bu_regex::Options {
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
                let (left, right): (&[u8], &[u8]) = if o.exact {
                    (br"\A(?:", br")\z")
                } else if o.word {
                    (br"(?<!\w)(?:", br")(?!\w)")
                } else {
                    (b"", b"")
                };
                let flags: &[u8] = if o.fold { b"(?i)" } else { b"" };
                let expr = [flags, left, raw, right].concat();
                prefixes = None;
                regex.push(Pattern::Perl(
                    bu_pcre::Regex::new_bytes(&expr).map_err(|e| e.to_string())?,
                ));
                continue;
            }
            let mut raw = raw.as_slice();
            if let Some(name) = raw.strip_prefix(b"[:").and_then(|r| r.strip_suffix(b":]")) {
                if !name.is_empty() && name.iter().all(u8::is_ascii_alphabetic) {
                    return Err("character class syntax is [[:space:]], not [:space:]".into());
                }
            }
            let cleaned = if o.mode == 'E' {
                leading_repetitions(raw)
            } else {
                None
            };
            raw = cleaned.as_deref().unwrap_or(raw);
            let arm = bu_regex::Regex::new_bytes(
                raw,
                bu_regex::Options {
                    extended: o.mode == 'E',
                    word_edges: bu_regex::WordEdges::Grep,
                    icase: o.fold,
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
            let fragment = std::str::from_utf8(raw).is_err();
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
            literals,
            prefixes,
            regex,
            word: o.word && !o.exact,
            exact: o.exact,
        })
    }

    pub fn lines(&self, o: &Options) -> Option<&bu_regex::Union> {
        match &self.regex[..] {
            [Pattern::Posix(re)] if o.patterns.len() == 1 && re.can_scan_lines() => Some(re),
            _ => None,
        }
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
        let mut pending: Vec<Option<Range<usize>>> = vec![None; 1 + regex.len()];
        let mut first = true;
        loop {
            for (i, slot) in pending.iter_mut().enumerate() {
                if first || slot.as_ref().is_some_and(|r| r.start < pos) {
                    *slot = if i == 0 {
                        self.literals.find(bytes, pos, self.word, self.exact, ascii)
                    } else {
                        regex[i - 1].find(bytes, pos)?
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
            if !all {
                break;
            }
            if !r.is_empty() {
                pos = r.end;
                hits.push(r);
            } else if let Some(next) = advance(bytes, r.end) {
                pos = next;
            } else {
                break;
            }
        }
        Ok(spans)
    }
}
