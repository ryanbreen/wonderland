//! Regular expressions, and their matches in a text.
use super::{cli::Config, parser, units, ByteSlice, Res};
use bu_bytes::Charset;
use bu_regex::{Captures, Lone, Options, Regex, Union};
use std::ops::Range;

/// A regular expression, whose failures are messages.
pub(super) struct Pattern {
    regex: Regex,
    few: Option<Few>,
}

/// The ASCII characters, at most four, one of which is all that a pattern matches, or a run of
/// them if `runs`.
pub(super) struct Few {
    pub(super) bytes: Vec<u8>,
    pub(super) runs: bool,
}
impl Few {
    fn of(pattern: &[u8], icase: bool) -> Option<Self> {
        let (one, runs) = match pattern {
            [one @ .., b'+'] if !one.is_empty() => (one, true),
            one => (one, false),
        };
        let bytes = match one {
            [b'[', rest @ .., b']'] => {
                let (mut rest, mut bytes) = (rest, Vec::new());
                while let [first, more @ ..] = rest {
                    (rest, bytes) = match rest {
                        [b'[', b'.', member, b'.', b']', more @ ..] => (more, [bytes, vec![*member]].concat()),
                        [b'[' | b']' | b'^' | b'-' | b'\\', ..] => return None,
                        _ => (more, [bytes, vec![*first]].concat()),
                    };
                }
                bytes
            }
            [one] if !br"\^$.[]|()*+?{}".contains(one) => vec![*one],
            _ => return None,
        };
        let plain = |b: &u8| b.is_ascii() && !(icase && b.is_ascii_alphabetic());
        ((1..=4).contains(&bytes.len()) && bytes.iter().all(plain)).then_some(Self { bytes, runs })
    }
}

impl Pattern {
    /// Build S, which a program or its data holds. The error shows it.
    pub(super) fn build(
        s: &[u8],
        cfg: &Config,
        icase: bool,
        warn: impl Fn(&str),
    ) -> Result<Self, String> {
        let pattern = parser::regex_pattern(s, cfg, warn);
        Self::new(&pattern, options(cfg, icase)).map_err(|e| {
            let shown = parser::shown(s, cfg);
            format!("{}: /{}/", e.regcomp(&pattern), shown.diagnostic())
        })
    }
    pub(super) fn new(pattern: &[u8], options: Options) -> Result<Self, bu_regex::Error> {
        Ok(Self {
            regex: Regex::new_bytes(pattern, options)?,
            few: Few::of(pattern, options.icase),
        })
    }
    pub(super) fn few(&self) -> Option<&Few> {
        self.few.as_ref()
    }
    #[inline]
    pub(super) fn is_match(&self, text: &[u8]) -> Res<bool> {
        Ok(self.regex.is_match_bytes(text).map_err(|e| e.to_string())?)
    }
    #[inline]
    fn find_at(&self, text: &[u8], from: usize) -> Res<Option<Range<usize>>> {
        let found = self.regex.find_at_bytes(text, from);
        Ok(found.map_err(|e| e.to_string())?)
    }
    fn captures(&self, text: &[u8], span: Range<usize>) -> Res<Captures> {
        let caps = self.regex.captures_at_bytes(text, span.start);
        Ok(caps.map_err(|e| e.to_string())?.unwrap_or_default())
    }
    /// The next separator and the earliest place where one could still begin.
    pub(super) fn separator_at(
        &self,
        text: &[u8],
        from: usize,
    ) -> Res<(Option<Range<usize>>, usize)> {
        let found = self.regex.separator_at_bytes(text, from);
        Ok(found.map_err(|e| e.to_string())?)
    }
}

fn options(cfg: &Config, icase: bool) -> Options {
    Options {
        charset: if cfg.bytes {
            Charset::Bytes
        } else {
            Charset::Utf8
        },
        word_edges: bu_regex::WordEdges::Sed,
        latin1_icase: !cfg.ascii,
        icase,
        lone: if cfg.posix { Lone::Never } else { Lone::Anchors },
        ..Default::default()
    }
}

/// Patterns to look for in many records at a time, each of which is a line.
pub(super) struct Sieve(Union);
impl Sieve {
    /// None if that is no faster, or if one of the PATTERNS has an error, which is only
    /// reported once a record is compared with it.
    pub(super) fn new<'a>(
        patterns: impl Iterator<Item = &'a [u8]>,
        cfg: &Config,
        icase: bool,
    ) -> Option<Self> {
        let build =
            |s| Regex::new_bytes(&parser::regex_pattern(s, cfg, |_| {}), options(cfg, icase));
        let parts: Result<Vec<_>, _> = patterns.map(build).collect();
        let union = Regex::union(parts.ok()?, false, false).ok()?;
        (!union.has_backrefs()).then_some(Self(union))
    }
    /// Where the first line of LINES with a match starts, or their length if none has one. None
    /// if that cannot be told.
    pub(super) fn first(&self, lines: &[u8]) -> Option<usize> {
        let line = self.0.line(lines, 0).ok()?;
        Some(line.map_or(lines.len(), |line| line.start))
    }
}

/// Matches from left to right. An empty match right after the previous match
/// is no match.
pub(super) struct Matches<'a> {
    re: &'a Pattern,
    s: &'a [u8],
    bytes: bool,
    from: Option<usize>,
    end: usize,
    /// Return an empty match right after the previous one too.
    pub(super) each: bool,
    /// The text after a match is one of its own, with a start for ^ to match.
    pub(super) fresh: bool,
}
impl<'a> Matches<'a> {
    pub(super) fn new(re: &'a Pattern, s: &'a [u8], bytes: bool, from: usize) -> Self {
        Self {
            re,
            s,
            bytes,
            from: Some(from),
            end: from,
            each: false,
            fresh: false,
        }
    }
    #[inline]
    pub(super) fn next(&mut self) -> Res<Option<Range<usize>>> {
        while let Some(from) = self.from {
            let found = if self.fresh {
                let found = self.re.find_at(&self.s[from..], 0)?;
                found.map(|m| m.start + from..m.end + from)
            } else {
                self.re.find_at(self.s, from)?
            };
            let Some(m) = found else {
                break;
            };
            if !m.is_empty() {
                self.from = Some(m.end);
                self.end = m.end;
                return Ok(Some(m));
            }
            self.from = units(&self.s[m.end..], self.bytes)
                .next()
                .map(|c| m.end + c.width());
            if self.end == 0 || self.each || m.start != self.end {
                self.end = m.end;
                return Ok(Some(m));
            }
        }
        self.from = None;
        Ok(None)
    }
    /// The groups of the match at SPAN.
    pub(super) fn captures(&self, span: Range<usize>) -> Res<Captures> {
        self.re.captures(self.s, span)
    }
}
