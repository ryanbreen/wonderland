//! Address expressions from POSIX.1-2024 ed and ex, Extended Description.
use super::{
    expression::after_blanks,
    pattern::{self, Context, Pattern, Place},
    quoted_end, Buffer, Editor, Result, ADDRESS, EMPTY_CASE, NO_MATCH, NO_PATTERN, REFUSED, WRITE,
};
use bu_regex::{Options, Regex};
use std::{io::Write, rc::Rc};

pub(crate) const BACKWARDS: &str = "Backwards range given";

pub(crate) fn take(s: &mut &[u8]) -> Result<u8> {
    let (&b, tail) = s.split_first().ok_or("Unexpected end of command")?;
    *s = tail;
    Ok(b)
}
pub(crate) fn number(s: &mut &[u8]) -> Result<Option<usize>> {
    let mut n = 0usize;
    let mut found = false;
    while let Some(&b) = s.first().filter(|b| b.is_ascii_digit()) {
        found = true;
        n = n
            .checked_mul(10)
            .and_then(|v| v.checked_add((b - b'0') as usize))
            .ok_or("Number out of range")?;
        *s = &s[1..];
    }
    Ok(found.then_some(n))
}
// Consume a complete bracket expression after its opening '['.
// A leading ']' is literal and a POSIX class has its own closing ']'.
fn bracket(s: &mut &[u8]) -> Result<()> {
    const OPEN: &str = "Unbalanced brackets ([])";
    for prefix in [b'^', b']'] {
        if s.first() == Some(&prefix) {
            take(s)?;
        }
    }
    loop {
        match take(s).map_err(|_| OPEN)? {
            b']' => return Ok(()),
            b'[' if matches!(s.first(), Some(b':' | b'.' | b'=')) => {
                let kind = take(s)?;
                let end = s.windows(2).position(|w| w == [kind, b']']).ok_or(OPEN)?;
                *s = &s[end + 2..];
            }
            _ => {}
        }
    }
}

/// A field of an ed command, and whether a delimiter ends it. Measured: a quoted delimiter
/// keeps its backslash, so s|a\|b|c| has two alternatives.
pub(crate) fn field(s: &mut &[u8], delim: u8, pattern: bool) -> Result<(Vec<u8>, bool)> {
    let mut part = Vec::new();
    while !s.is_empty() {
        let b = take(s)?;
        if b == delim {
            return Ok((part, true));
        }
        part.push(b);
        if pattern && b == b'[' {
            let start = *s;
            bracket(s)?;
            part.extend_from_slice(&start[..start.len() - s.len()]);
        } else if b == b'\\' && !s.is_empty() {
            part.push(take(s)?);
        }
    }
    Ok((part, false))
}

/// A pattern of either editor.
pub(crate) enum Matcher {
    Basic(Regex),
    Vim(Rc<Pattern>),
}

impl Matcher {
    /// Whether a match starts in a line.
    pub(crate) fn matches(&self, buffer: &Buffer, row: usize) -> Result<bool> {
        match self {
            Matcher::Basic(re) => re
                .is_match_bytes(buffer.line(row).unwrap_or_default())
                .map_err(|_| "Invalid pattern"),
            Matcher::Vim(pattern) => Ok(pattern.find(buffer, row, 0)?.is_some()),
        }
    }
}

impl pattern::Source for Buffer {
    fn line(&self, row: usize) -> Option<&[u8]> {
        Buffer::line(self, row)
    }
}

impl Editor {
    /// The pattern up to a delimiter, and whether one ends it.
    pub fn pattern_field(&self, s: &mut &[u8], delim: u8) -> Result<(Vec<u8>, bool)> {
        self.pattern_with(s, delim, self.flag("magic"))
    }
    /// The same with the option magic on or off, whatever it is.
    pub(crate) fn pattern_with(
        &self,
        s: &mut &[u8],
        delim: u8,
        magic: bool,
    ) -> Result<(Vec<u8>, bool)> {
        if !self.options.ex {
            let (text, closed) = field(s, delim, true)?;
            if !closed && quoted_end(&text) {
                return Err("Trailing backslash (\\)");
            }
            return Ok((text, closed));
        }
        let end = pattern::end(s, delim, magic);
        let mut text = s[..end].to_vec();
        let closed = end < s.len();
        *s = s.get(end + 1..).unwrap_or_default();
        if delim == b'?' {
            // Here the backslash is for the delimiter, and elsewhere for the pattern.
            while let Some(at) = pattern::quoted(&text, b'?') {
                text.remove(at);
            }
        }
        Ok((text, closed))
    }

    /// The I after a pattern of ed: case does not count in it.
    pub(crate) fn any_case(
        &self,
        s: &mut &[u8],
        (pattern, closed): (&[u8], bool),
    ) -> Result<Option<bool>> {
        if self.options.ex || !closed || s.first() != Some(&b'I') {
            return Ok(None);
        }
        if pattern.is_empty() {
            return Err(match self.last_pattern.is_empty() {
                true => NO_PATTERN,
                false => EMPTY_CASE,
            });
        }
        *s = &s[1..];
        Ok(Some(true))
    }

    pub(crate) fn matcher(&mut self, pattern: &[u8], icase: Option<bool>) -> Result<Matcher> {
        Ok(if self.options.ex {
            Matcher::Vim(self.pattern(pattern, icase)?)
        } else {
            Matcher::Basic(self.regex(pattern, icase)?)
        })
    }

    /// Vim's pattern, or without a text the last one. It becomes the last.
    pub fn pattern(&mut self, text: &[u8], icase: Option<bool>) -> Result<Rc<Pattern>> {
        if !text.is_empty() {
            self.last_pattern = text.to_vec();
            if self.ask {
                self.sought = Some(text.to_vec());
            }
        }
        self.last_search(icase)
    }

    /// The last pattern. While nothing that it depends on changes, it is made once, also
    /// where the commands of a :g use a few in turn.
    fn last_search(&mut self, icase: Option<bool>) -> Result<Rc<Pattern>> {
        if self.last_pattern.is_empty() {
            return Err("No previous regular expression");
        }
        let settings = [self.flag("magic"), self.ignore_case, self.flag("smartcase")];
        let key = (self.last_pattern.clone(), icase, settings);
        if let Some((_, pattern)) = self.compiled.iter().find(|(known, _)| *known == key) {
            return Ok(pattern.clone());
        }
        let pattern = Rc::new(self.compile(&self.last_pattern, icase)?);
        // One that looks at the cursor, a mark, or the last replacement is made each time.
        let stays = !self.last_pattern.iter().any(|b| matches!(b, b'%' | b'~'));
        if stays {
            if self.compiled.len() == 8 {
                self.compiled.remove(0);
            }
            self.compiled.push((key, pattern.clone()));
        }
        Ok(pattern)
    }

    /// A pattern, or without a text the last one, without making it the last.
    pub fn search_again(&self, text: &[u8]) -> Option<Pattern> {
        let text = if text.is_empty() {
            &self.last_pattern
        } else {
            text
        };
        if text.is_empty() {
            return None;
        }
        self.compile(text, None).ok()
    }

    pub(crate) fn compile(&self, text: &[u8], icase: Option<bool>) -> Result<Pattern> {
        self.compile_with(text, icase, self.flag("magic"))
    }

    pub(crate) fn compile_with(
        &self,
        text: &[u8],
        icase: Option<bool>,
        magic: bool,
    ) -> Result<Pattern> {
        let mark = |name: u8| {
            let (row, col) = self.buffer.marked(name).ok()?;
            Some(Place { row, col })
        };
        Pattern::new(
            text,
            icase,
            &Context {
                magic,
                icase: self.ignore_case,
                smartcase: self.flag("smartcase"),
                replacement: self.last_sub.as_ref().map(|sub| &sub.replacement[..]),
                cursor: Place {
                    row: self.buffer.current(),
                    col: self.cursor,
                },
                mark: &mark,
                area: self.area,
                tabstop: self.num("tabstop"),
                outer: self.outer_groups,
            },
        )
    }

    /// ed's regular expression, or without a text the last one. It becomes the last, unless
    /// it is wrong.
    pub(crate) fn regex(&mut self, text: &[u8], icase: Option<bool>) -> Result<Regex> {
        let (text, icase) = match text.is_empty() {
            true => (self.last_pattern.clone(), self.last_icase),
            false => (text.to_vec(), icase),
        };
        if text.is_empty() {
            return Err(NO_PATTERN);
        }
        let made = Regex::new_bytes(
            &text,
            Options {
                extended: self.options.extended,
                icase: icase.unwrap_or(false),
                charset: self.options.charset,
                places: bu_nls::own_places,
                ..Options::default()
            },
        );
        let made = made.map_err(|e| e.regcomp(&text))?;
        (self.last_pattern, self.last_icase) = (text, icase);
        Ok(made)
    }

    pub(crate) fn address(&mut self, s: &mut &[u8]) -> Result<Option<usize>> {
        match self.any_address(s, false)? {
            Some(n) if n > self.buffer.rows() => Err(ADDRESS),
            address => Ok(address),
        }
    }

    /// The same, where the line does not have to be there. What is added to an address after
    /// another one counts from the end of a closed fold.
    fn any_address(&mut self, s: &mut &[u8], after: bool) -> Result<Option<usize>> {
        *s = after_blanks(s);
        let len = self.buffer.rows();
        let mut n = match s.first() {
            Some(b'0'..=b'9') => number(s)?.ok_or(ADDRESS)?,
            Some(b'.') => {
                take(s)?;
                self.buffer.dot
            }
            Some(b'$') => {
                take(s)?;
                len
            }
            Some(b'\'') => {
                take(s)?;
                let key = s.first().copied().unwrap_or_default();
                if !self.options.ex && !key.is_ascii_lowercase() {
                    return Err("Invalid mark character");
                }
                let mark = self.buffer.marked(take(s)?);
                let error = if self.options.ex {
                    "Unset mark"
                } else {
                    ADDRESS
                };
                mark.map_err(|_| error)?.0
            }
            Some(b'/' | b'?') => {
                let delim = take(s)?;
                let (pattern, closed) = self.pattern_field(s, delim)?;
                let icase = self.any_case(s, (&pattern, closed))?;
                self.search_lines((&pattern, icase), self.buffer.dot, delim == b'/')?
            }
            Some(b'\\') if self.options.ex && matches!(s.get(1), Some(b'/' | b'?' | b'&')) => {
                // The last pattern, or that of the last substitution.
                let kind = s[1];
                *s = &s[2..];
                let pattern = match &self.last_sub {
                    _ if kind != b'&' => Vec::new(),
                    Some(last) => last.pattern.clone(),
                    None => return Err("No previous substitute regular expression"),
                };
                self.search_lines((&pattern, None), self.buffer.dot, kind != b'?')?
            }
            Some(b'+' | b'-' | b'^') => self.buffer.dot,
            _ => return Ok(None),
        };
        let mut whole = after;
        loop {
            *s = after_blanks(s);
            let add = match s.first() {
                Some(b'+' | b'-' | b'^') => take(s)? == b'+',
                Some(b'/' | b'?') if self.options.ex && n <= len => {
                    // A pattern after an address searches from there.
                    let delim = take(s)?;
                    let (pattern, _) = self.pattern_field(s, delim)?;
                    n = self.search_lines((&pattern, None), n, delim == b'/')?;
                    continue;
                }
                Some(b'0'..=b'9') => true,
                _ => break,
            };
            if std::mem::take(&mut whole) && !self.as_named {
                n = self.fold_end(n);
            }
            // In ed a sign with a blank after it is one line, and a number after that adds to it.
            if self.options.ex {
                *s = after_blanks(s);
            }
            let count = number(s)?.unwrap_or(1);
            n = if add {
                n.checked_add(count)
            } else {
                n.checked_sub(count)
            }
            .ok_or(ADDRESS)?;
        }
        Ok(Some(n))
    }

    /// The lines of a range of ex. One that is backwards is turned around if the user says so.
    /// Vim's reference manual, E493.
    pub(crate) fn turned(
        &mut self,
        (low, high): (usize, usize),
        command: &[u8],
        out: &mut dyn Write,
    ) -> Result<(usize, usize)> {
        if low <= high || !self.options.ex {
            return Ok((low, high));
        }
        let there = low <= self.buffer.rows();
        let bar = command.starts_with(b"|");
        if self.hushing || self.capturing || !there && self.ask && bar {
            return if there { Ok((high, low)) } else { Err(ADDRESS) };
        }
        if self.in_global {
            return Err(ADDRESS);
        }
        // Measured: a file of commands never asks, wherever :source was typed.
        let sourced = !self.sources.is_empty();
        if self.ask && sourced && command.is_empty() {
            return Ok((high, high));
        }
        if self.ask && sourced && command.starts_with(b"|") {
            return Err(ADDRESS);
        }
        let alone = self.ask && self.caller.is_none() && !sourced;
        let asker = self.asker.clone().filter(|_| alone);
        let asker = asker.ok_or(BACKWARDS)?;
        if command.is_empty() || command.starts_with(b"|") {
            // Without a command the cursor goes to the second line.
            return Ok((high, high));
        }
        const QUESTION: &str = "Backwards range given, OK to swap (y/n)?";
        self.asked += 1;
        let (agreed, others) = asker.agree(b"", QUESTION);
        let quiet =
            matches!(command.first(), Some(b'w' | b'g' | b'v')) || command.starts_with(b"norm");
        // Each other key that was typed is on a line of its own.
        out.write_all(others.as_bytes()).map_err(|_| WRITE)?;
        if !agreed {
            if others.is_empty() {
                self.note = format!("{QUESTION}n");
            } else {
                writeln!(out, "{QUESTION}n").map_err(|_| WRITE)?;
            }
            return Err(REFUSED);
        }
        // Measured: what these say, or draw, takes the place of the question.
        if !others.is_empty() || !quiet || !there {
            writeln!(out, "{QUESTION}y").map_err(|_| WRITE)?;
        }
        match there {
            true => Ok((high, low)),
            false => Err(ADDRESS),
        }
    }

    /// Whether the lines that a command line names are there.
    pub fn check_lines(&mut self, line: &[u8]) -> Result<()> {
        let dot = self.buffer.dot;
        self.buffer.lend();
        let lines = self.addresses(&mut &line[..]);
        self.buffer.end_loan();
        self.buffer.dot = dot;
        lines.map(|_| ())
    }

    /// The next line after a line, or the one before it, that a pattern matches.
    fn search_lines(
        &mut self,
        (pattern, icase): (&[u8], Option<bool>),
        from: usize,
        forward: bool,
    ) -> Result<usize> {
        let re = self.matcher(pattern, icase)?;
        let len = self.buffer.rows();
        let mut row = from;
        let visits = if !self.options.ex || self.flag("wrapscan") {
            len
        } else if forward {
            len.saturating_sub(row)
        } else {
            row.saturating_sub(1)
        };
        for _ in 0..visits {
            self.checkpoint()?;
            row = if forward {
                row % len + 1
            } else if row <= 1 {
                len
            } else {
                row - 1
            };
            if re.matches(&self.buffer, row)? {
                if self.ask && !self.value("shortmess").contains(&b's') {
                    self.around = match forward {
                        true if row <= from => Some("search hit BOTTOM, continuing at TOP"),
                        false if row >= from => Some("search hit TOP, continuing at BOTTOM"),
                        _ => self.around,
                    };
                }
                return Ok(row);
            }
        }
        Err(match forward {
            _ if !self.options.ex || self.flag("wrapscan") => NO_MATCH,
            true => "Hit the bottom",
            false => "Hit the top",
        })
    }

    pub(crate) fn addresses(&mut self, s: &mut &[u8]) -> Result<Option<(usize, usize)>> {
        Ok(self.range(s)?.map(|(range, _)| range))
    }
    /// The lines that a range names, and whether it has two addresses.
    pub(crate) fn range(&mut self, s: &mut &[u8]) -> Result<Option<((usize, usize), bool)>> {
        let len = self.buffer.rows();
        let ex = self.options.ex;
        if let Some(rest) = s.strip_prefix(b"%").filter(|_| ex) {
            *s = rest;
            return Ok(Some(((1, len), true)));
        }
        // Vim's reference manual, :star-visual-range.
        if let Some(rest) = s.strip_prefix(b"*").filter(|_| ex) {
            *s = rest;
            let ends = self.addresses(&mut &b"'<,'>"[..])?;
            return Ok(ends.map(|ends| (ends, true)));
        }
        // Measured: ex sees that a range is backwards before it sees that a line is not there.
        let address = |editor: &mut Self, s: &mut &[u8], after| match ex {
            true => editor.any_address(s, after),
            false => editor.address(s),
        };
        let mut last = address(self, s, false)?;
        let mut first = last;
        let mut two = false;
        // In ed % is another spelling of a comma.
        while matches!(s.first(), Some(b',' | b';')) || !ex && s.first() == Some(&b'%') {
            let semi = take(s)? == b';';
            two = true;
            let start = last.unwrap_or(if semi || self.options.ex {
                self.buffer.dot
            } else {
                1
            });
            if semi {
                self.buffer.dot = start.min(len)
            }
            first = Some(start);
            // In ed only a bare separator extends to the end. In ex
            // either omitted address denotes dot (updated by ';').
            let default_end = if self.options.ex {
                self.buffer.dot
            } else {
                last.unwrap_or(len)
            };
            last = Some(address(self, s, true)?.unwrap_or(default_end));
        }
        // Measured: ed's commands of one address take the last one, wherever the first is. The
        // others look at the range themselves.
        if first <= last && last > Some(len) {
            let next = last == Some(len + 1) && ex;
            if !next || !super::more::passes_end(s) {
                return Err(ADDRESS);
            }
        }
        Ok(first.zip(last).map(|range| (range, two)))
    }
}
