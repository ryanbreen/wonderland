//! Regular expressions, and matches in text that may be taken as bytes.
use super::{cli::Config, parser, syntax, units, ByteSlice, Res};
use bu_regex::{Captures, Options, Regex, Scanner};
use std::{borrow::Cow, cell::RefCell, ops::Range};

/// A regular expression, and the scanner that answers for it when it can.
pub(super) struct Pattern {
    re: Regex,
    scanner: Option<RefCell<Scanner>>,
}
impl Pattern {
    /// Build S, which a program or its data holds. The error shows it.
    pub(super) fn build(
        s: &[u8],
        cfg: &Config,
        icase: bool,
        warn: impl Fn(&str),
    ) -> Result<Self, String> {
        let options = Options {
            word_edges: if cfg.bytes {
                bu_regex::WordEdges::GawkBytes
            } else {
                bu_regex::WordEdges::Sed
            },
            latin1_icase: true,
            icase,
            ..Default::default()
        };
        let mut pattern = parser::regex_pattern(s, cfg, warn);
        if cfg.bytes {
            pattern = syntax(&pattern).into_bytes();
        }
        Self::new(&pattern, options).map_err(|e| {
            let shown = parser::shown(s, cfg.posix);
            format!("{}: /{}/", e.regcomp(&pattern), shown.diagnostic())
        })
    }
    pub(super) fn new(pattern: &[u8], options: Options) -> Result<Self, bu_regex::Error> {
        let re = Regex::new_bytes(pattern, options)?;
        // A literal text is found faster by itself.
        let (literal, complete) = re.literal_prefix();
        let scanner = if complete && !literal.is_empty() {
            None
        } else {
            Scanner::new(&re).map(RefCell::new)
        };
        Ok(Self { re, scanner })
    }
    #[inline]
    pub(super) fn is_match(&self, text: &[u8]) -> Res<bool> {
        if let Some(scanner) = &self.scanner {
            if let Some(hit) = scanner.borrow_mut().is_match(&self.re, text) {
                return Ok(hit);
            }
        }
        Ok(self.re.is_match_bytes(text).map_err(|e| e.to_string())?)
    }
    #[inline]
    fn find_at(&self, text: &[u8], from: usize) -> Res<Option<Range<usize>>> {
        if let Some(scanner) = &self.scanner {
            if let Some(found) = scanner.borrow_mut().find_at(&self.re, text, from) {
                return Ok(found);
            }
        }
        let found = self.re.find_at_bytes(text, from);
        Ok(found.map_err(|e| e.to_string())?)
    }
    fn captures(&self, text: &[u8], span: Range<usize>) -> Res<Captures> {
        if let Some(scanner) = &self.scanner {
            if let Some(caps) = scanner.borrow_mut().captures(&self.re, text, span.clone()) {
                return Ok(caps);
            }
        }
        let caps = self.re.captures_at_bytes(text, span.start);
        Ok(caps.map_err(|e| e.to_string())?.unwrap_or_default())
    }
    /// The next separator and the earliest place where one could still begin.
    pub(super) fn separator_at(
        &self,
        text: &[u8],
        from: usize,
    ) -> Res<(Option<Range<usize>>, usize)> {
        let found = self.re.separator_at_bytes(text, from);
        Ok(found.map_err(|e| e.to_string())?)
    }
}

// In -b mode a regex must be able to match *part* of a valid scalar.
// Only that mode needs the one-character-per-byte view. Translate match
// positions back before slicing the original record or advancing the scan.
pub(super) struct Subject<'a> {
    pub(super) text: Cow<'a, [u8]>,
    offsets: Option<Vec<usize>>,
}
impl<'a> Subject<'a> {
    pub(super) fn new(s: &'a [u8], bytes: bool) -> Self {
        if !bytes || s.is_ascii() {
            return Self {
                text: s.into(),
                offsets: None,
            };
        }
        let text = syntax(s);
        let offsets = text
            .char_indices()
            .map(|(i, _)| i)
            .chain([text.len()])
            .collect();
        Self {
            text: text.into_bytes().into(),
            offsets: Some(offsets),
        }
    }
    pub(super) fn start(&self, i: usize) -> usize {
        self.offsets.as_ref().map_or(i, |v| v[i])
    }
    pub(super) fn original(&self, i: usize) -> usize {
        self.offsets
            .as_ref()
            .map_or(i, |v| v.partition_point(|&x| x < i))
    }
    pub(super) fn span(&self, range: Range<usize>) -> Range<usize> {
        self.original(range.start)..self.original(range.end)
    }
}

/// Matches from left to right. An empty match right after the previous match
/// is no match.
pub(super) struct Matches<'a> {
    re: &'a Pattern,
    pub(super) subject: Subject<'a>,
    s: &'a [u8],
    bytes: bool,
    from: Option<usize>,
    end: usize,
}
impl<'a> Matches<'a> {
    pub(super) fn new(re: &'a Pattern, s: &'a [u8], bytes: bool, from: usize) -> Self {
        Self {
            re,
            subject: Subject::new(s, bytes),
            s,
            bytes,
            from: Some(from),
            end: from,
        }
    }
    #[inline]
    pub(super) fn next(&mut self) -> Res<Option<Range<usize>>> {
        while let Some(from) = self.from {
            let found = self
                .re
                .find_at(&self.subject.text, self.subject.start(from))?;
            let Some(m) = found.map(|m| self.subject.span(m)) else {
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
            if self.end == 0 || m.start != self.end {
                self.end = m.end;
                return Ok(Some(m));
            }
        }
        self.from = None;
        Ok(None)
    }
    /// The groups of the match at SPAN.
    pub(super) fn captures(&self, span: Range<usize>) -> Res<Captures> {
        let place = self.subject.start(span.start)..self.subject.start(span.end);
        let mut caps = self.re.captures(&self.subject.text, place)?;
        for range in caps.iter_mut().flatten() {
            *range = self.subject.span(range.clone());
        }
        Ok(caps)
    }
}
