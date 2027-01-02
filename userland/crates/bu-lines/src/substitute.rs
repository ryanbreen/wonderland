//! POSIX.1-2024 ed and ex Substitute. Byte ranges from bu-regex refer to the original
//! input, including malformed bytes.
use super::{
    address::{field, number, take},
    buffer::{properties::Step, Text},
    commands::ed_suffix,
    read_line,
    replace::{self, Asking},
    seen, Editor, Input, Result, EMPTY_CASE, NO_MATCH, NO_PATTERN, WRITE,
};
use bu_bytes::{ByteString, Charset, Unit::Scalar};
use bu_regex::{Captures, Regex};
use std::io::{BufRead, Write};

#[derive(Clone, Default)]
pub(crate) struct Substitution {
    pub(crate) pattern: Vec<u8>,
    pub(crate) replacement: Vec<u8>,
    charset: Charset,
    global: bool,
    confirm: bool,
    which: usize,
    /// Whether case counts, if a flag says so.
    icase: Option<bool>,
    print: Option<u8>,
    /// Only count the matches, and say nothing where there is none: the flags n and e.
    count: bool,
    quiet: bool,
}
impl Substitution {
    /// One that another session did.
    pub(crate) fn again(pattern: &[u8], replacement: &[u8], charset: Charset) -> Self {
        Self {
            pattern: pattern.to_vec(),
            replacement: replacement.to_vec(),
            charset,
            ..Self::default()
        }
    }
    /// ed's replacement: & and \1 to \9.
    fn expand(&self, data: &[u8], groups: &Captures, out: &mut ByteString) {
        let mut units = self.charset.units(&self.replacement);
        while let Some(mut literal) = units.next() {
            let mut group = None;
            if literal == Scalar('&') {
                group = Some(0);
            } else if literal == Scalar('\\') {
                match units.next() {
                    Some(Scalar(n @ '1'..='9')) => group = Some(n as usize - '0' as usize),
                    Some(c) => literal = c,
                    None => {}
                }
            }
            match group.map(|index| (index, groups.get(index))) {
                Some((_, Some(Some(span)))) => out.extend_from_slice(&data[span.clone()]),
                Some((_, Some(None))) => {}
                // A group that the pattern does not have is its digit.
                Some((index, None)) => out.push(b'0' + index as u8),
                None => out.push_unit(literal),
            }
        }
    }
    /// Substitute as ed does. An empty match does not move the search on: the next one starts
    /// at the same place, no longer the start of the line, so a global change never ends.
    fn apply_ed(&self, re: &Regex, data: &[u8]) -> Result<Option<Vec<u8>>> {
        const INVALID: &str = "Invalid pattern";
        let (mut pos, mut copied, mut count) = (0, 0, 0);
        let (mut stuck, mut changed) = (false, false);
        let mut out = ByteString::default();
        let mut copy = Vec::new();
        let mut next = re.captures_at_bytes(data, 0).map_err(|_| INVALID)?;
        while let Some(groups) = next {
            let span = groups[0].clone().ok_or("Missing match")?;
            count += 1;
            if stuck && span.is_empty() && span.start == pos {
                if self.global {
                    return Err("Infinite substitution loop");
                }
                // Each match after this one is the same.
                count = count.max(self.which);
            }
            if self.global || count == self.which {
                out.extend_from_slice(&data[copied..span.start]);
                self.expand(data, &groups, &mut out);
                copied = span.end;
                changed = true;
                if !self.global {
                    break;
                }
            }
            pos = span.end;
            stuck = span.is_empty();
            next = if pos == data.len() {
                None
            } else if stuck {
                self.search_on(re, data, &mut copy, pos)
                    .map_err(|_| INVALID)?
            } else {
                re.captures_at_bytes(data, pos).map_err(|_| INVALID)?
            };
        }
        if !changed {
            return Ok(None);
        }
        out.extend_from_slice(&data[copied..]);
        Ok(Some(out.0))
    }
    /// The next match from POS, where one was empty, as if a blank stood before it.
    fn search_on(
        &self,
        re: &Regex,
        data: &[u8],
        copy: &mut Vec<u8>,
        pos: usize,
    ) -> std::result::Result<Option<Captures>, bu_regex::Error> {
        // The copy starts with a blank. What is before POS in it is not looked at again.
        if copy.is_empty() {
            copy.push(b' ');
            copy.extend_from_slice(data);
        }
        copy[pos] = b' ';
        let found = re.captures_at_bytes(copy, pos + 1)?;
        let moved = |span: std::ops::Range<usize>| span.start - 1..span.end - 1;
        Ok(found.map(|groups| groups.into_iter().map(|g| g.map(moved)).collect()))
    }
}

pub(crate) struct Confirmation<'a> {
    answers: &'a mut dyn BufRead,
    out: &'a mut dyn Write,
    tabstop: crate::Stops,
    /// ex -s does not show what it asks about.
    silent: bool,
    /// Whether there was something to ask about.
    asked: bool,
    /// The answer to all the matches that are left, after a, l, or q.
    rest: Option<bool>,
    error: Option<&'static str>,
}

impl Confirmation<'_> {
    fn accept(&mut self, prefix: &[u8], rest: &[u8], matched: usize) -> bool {
        if let Some(answer) = self.rest {
            return answer;
        }
        loop {
            // Defer the error until confirmed edits (even on this line) are saved.
            let answer = match self.ask(prefix, rest, matched) {
                Ok(answer) => answer,
                Err(error) => {
                    self.error = Some(error);
                    return false;
                }
            };
            // Measured: the first character of a line is the answer, an empty line ends the
            // command, and another character asks again.
            match answer {
                Some(b'y') => return true,
                Some(b'n') => return false,
                Some(b'a') => self.rest = Some(true),
                Some(b'l' | b'q') | None => self.rest = Some(false),
                Some(_) => continue,
            }
            return matches!(answer, Some(b'a' | b'l'));
        }
    }

    fn ask(&mut self, prefix: &[u8], rest: &[u8], matched: usize) -> Result<Option<u8>> {
        let columns = |bytes: &[u8], mut col: usize| -> Result<usize> {
            for (i, part) in bytes.split(|&b| b == b'\t').enumerate() {
                if i != 0 {
                    col = col
                        .checked_add(self.tabstop.after(col) - col)
                        .ok_or(WRITE)?;
                }
                col = col.checked_add(bu_screen::columns(part)).ok_or(WRITE)?;
            }
            Ok(col)
        };
        let (hit, rest) = rest.split_at(matched);
        let [prefix, hit, rest] = [prefix, hit, rest].map(seen);
        let tail = prefix.rsplit(|&b| b == b'\n').next().unwrap_or_default();
        let start = columns(tail, 0)?;
        let end = columns(&hit, start)?;
        let mut indicator = Vec::new();
        indicator.try_reserve(end).map_err(|_| WRITE)?;
        indicator.resize(start, b' ');
        indicator.resize(end, b'^');
        self.asked = true;
        if !self.silent {
            for part in [prefix, hit, rest] {
                self.out.write_all(&part).map_err(|_| WRITE)?;
            }
            writeln!(self.out).map_err(|_| WRITE)?;
            self.out.write_all(&indicator).map_err(|_| WRITE)?;
            writeln!(self.out).map_err(|_| WRITE)?;
            self.out.flush().map_err(|_| WRITE)?;
        }
        Ok(read_line(self.answers)?.and_then(|line| line.first().copied()))
    }
}

/// Whether what follows ed's s asks for the last substitution once more.
pub(crate) fn repeats(args: &[u8]) -> bool {
    matches!(args.first(), None | Some(b'1'..=b'9' | b'g' | b'p' | b'r'))
}

impl Substitution {
    /// ed's suffixes. Each stands once, in any order, and a count excludes g. Those of a
    /// repeated substitution turn g and p around, and r takes the last pattern of a search.
    fn suffixes(&mut self, mut s: &[u8], repeat: bool) -> Result<()> {
        const INVALID: &str = "Invalid command suffix";
        let mut seen = Vec::new();
        let mut shows = Vec::new();
        while let Some(&b) = s.first() {
            let kind = match b {
                b'1'..=b'9' => b'g',
                b'i' => b'I',
                _ => b,
            };
            // Measured: one that stands there twice changes nothing.
            if seen.contains(&kind) {
                return Err(INVALID);
            }
            seen.push(kind);
            match b {
                b'1'..=b'9' => {
                    self.which = number(&mut s).map_err(|_| INVALID)?.ok_or(INVALID)?;
                    self.global = false;
                }
                b'g' => {
                    self.which = 1;
                    self.global = !(repeat && self.global);
                }
                b'p' if repeat => {
                    self.print = self.print.is_none().then_some(b'p');
                }
                b'r' if repeat => self.pattern.clear(),
                b'p' | b'l' | b'n' if !repeat => {}
                b'i' | b'I' if !repeat => self.icase = Some(true),
                _ => return Err(INVALID),
            }
            if !b.is_ascii_digit() {
                s = &s[1..];
            }
            if !repeat {
                shows.extend(matches!(b, b'p' | b'l' | b'n').then_some(b));
                self.print = ed_suffix(None, &shows)?.or(self.print);
            }
        }
        Ok(())
    }
}

impl Editor {
    /// The character that delimits a pattern.
    pub(crate) fn delimiter(&self, s: &mut &[u8]) -> Result<u8> {
        if !self.options.ex && matches!(s.first(), None | Some(b' ' | b'\n')) {
            return Err("Invalid pattern delimiter");
        }
        take(s)
    }
    pub(crate) fn substitute(
        &mut self,
        lo: usize,
        hi: usize,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<Option<u8>> {
        self.buffer.check(lo, hi)?;
        if self.options.ex {
            return self.substitute_ex(lo, hi, args.trim_ascii_start(), input, out);
        }
        let mut s = args;
        let mut continuation;
        let repeat = repeats(s);
        let mut sub = if repeat {
            // What is wrong with the suffixes is said first.
            self.last_sub.clone().unwrap_or_default()
        } else {
            let delim = self.delimiter(&mut s)?;
            let (pattern, closed) = self.pattern_field(&mut s, delim)?;
            if !closed {
                return Err("Missing pattern delimiter");
            }
            let (mut replacement, mut closed) = field(&mut s, delim, false)?;
            // The outer global list already removed the continuation
            // backslash. Inside an open replacement its newline is text.
            while self.in_global && !closed {
                let Some(line) = read_line(input.text())? else {
                    break;
                };
                continuation = line;
                s = &continuation;
                let (part, end) = field(&mut s, delim, false)?;
                replacement.push(b'\n');
                replacement.extend(part);
                closed = end;
            }
            if pattern.is_empty() && self.last_pattern.is_empty() {
                return Err(NO_PATTERN);
            }
            if replacement == b"%" && !self.options.traditional {
                let last = self.last_sub.as_ref().ok_or("No previous substitution")?;
                replacement.clone_from(&last.replacement);
            }
            Substitution {
                charset: self.options.charset,
                pattern,
                replacement,
                which: 1,
                print: (!closed).then_some(b'p'),
                ..Default::default()
            }
        };
        let untyped = !repeat && sub.pattern.is_empty();
        let suffixes = match sub.suffixes(s, repeat) {
            Ok(()) if untyped && sub.icase.is_some() => Err(EMPTY_CASE),
            result => result,
        };
        if let Err(error) = suffixes {
            // Measured: the next s alone has the new text and the suffixes before the wrong
            // one, and the pattern from before, if there is one.
            if !repeat {
                let last = self.last_sub.get_or_insert_default();
                last.charset = sub.charset;
                last.replacement = sub.replacement;
                last.print = sub.print;
            }
            if let Some(last) = &mut self.last_sub {
                (last.which, last.global) = (sub.which, sub.global);
            }
            return Err(error);
        }
        let known = |last: &Substitution| !last.pattern.is_empty();
        if repeat && !self.last_sub.as_ref().is_some_and(known) {
            return Err("No previous substitution");
        }
        let sought = (self.last_pattern.clone(), self.last_icase);
        let re = self.regex(&sub.pattern, sub.icase)?;
        sub.pattern.clone_from(&self.last_pattern);
        sub.icase = self.last_icase;
        if repeat {
            // Measured: only a pattern that was typed is the last one.
            (self.last_pattern, self.last_icase) = sought;
        }
        self.last_sub = Some(sub.clone());
        self.start_over();
        let mut changes = Vec::new();
        for row in lo..=hi {
            self.checkpoint()?;
            let data = self.buffer.line(row).unwrap_or_default();
            if let Some(text) = sub.apply_ed(&re, data)? {
                changes.push((row, row, text, Vec::new()));
                // Measured: a line that g changed gets no turn of its own any more.
                self.pass(row, row);
            }
        }
        if changes.is_empty() && !self.in_global {
            return Err(NO_MATCH);
        }
        if let Some(&(row, ..)) = changes.last() {
            // Measured: x puts back the last line that changed.
            self.buffer.yank(row, row, None, false);
        }
        self.replace_lines(changes);
        Ok(sub.print)
    }

    /// Put new text, with newlines between its lines, in the place of some lines.
    fn replace_lines(&mut self, changes: Vec<(usize, usize, Vec<u8>, Vec<Step>)>) {
        let mut moved = 0isize;
        let first = changes.first().map(|change| change.0);
        let mut last = 0;
        for (from, to, text, steps) in changes {
            let lines: Vec<_> = text.split(|&b| b == b'\n').map(Text::from).collect();
            let at = (from - 1).saturating_add_signed(moved);
            let count = to + 1 - from;
            moved += lines.len() as isize - count as isize;
            last = at + lines.len();
            self.buffer.replace_at(at, count, lines, Some(&steps));
        }
        if let Some(first) = first {
            self.buffer.span((first, 0), (last, 0));
        }
    }

    /// The pattern and the replacement of a new substitution, and the flags after them.
    fn fields_ex(
        &self,
        s: &mut &[u8],
        input: &mut Input<'_>,
    ) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>)> {
        let delim = take(s)?;
        if matches!(delim, b'"' | b'|' | b'\\') {
            return Err("This character cannot be around a pattern");
        }
        let (pattern, _) = self.pattern_field(s, delim)?;
        let (mut replacement, mut closed) = replacement_field(s, delim);
        let mut flags = s.to_vec();
        while self.in_global && !closed {
            let Some(line) = read_line(input.text())? else {
                break;
            };
            let mut rest = &line[..];
            let (part, end) = replacement_field(&mut rest, delim);
            replacement.push(b'\n');
            replacement.extend(part);
            closed = end;
            flags = rest.to_vec();
        }
        Ok((pattern, replacement, flags))
    }

    /// Vim's reference manual, change.txt, :substitute.
    fn substitute_ex(
        &mut self,
        mut lo: usize,
        mut hi: usize,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<Option<u8>> {
        let again = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'&' | b' ');
        let repeat = args.first().is_none_or(again);
        let before = self.last_sub.clone();
        let mut flags = args.to_vec();
        let mut sub = if repeat {
            before
                .clone()
                .ok_or("No previous substitute regular expression")?
        } else {
            let mut s = args;
            let (pattern, replacement, rest) = self.fields_ex(&mut s, input)?;
            flags = rest;
            let last = before.as_ref().map(|sub| &sub.replacement[..]);
            let replacement = match replacement.starts_with(b"\\=") {
                true => replacement,
                false => replace::resolve(&replacement, self.flag("magic"), last)?,
            };
            Substitution {
                pattern,
                replacement,
                ..Default::default()
            }
        };
        let mut pattern = sub.pattern.clone();
        let mut s = &flags[..];
        if repeat && s.starts_with(b"r&") {
            pattern.clear();
            s = &s[1..];
        }
        let kept = s.strip_prefix(b"&");
        match before.filter(|_| kept.is_some() || self.flag("edcompatible")) {
            Some(before) => {
                sub = Substitution {
                    pattern: sub.pattern,
                    replacement: sub.replacement,
                    ..before
                };
                s = kept.unwrap_or(s);
            }
            None => {
                sub = Substitution {
                    pattern: sub.pattern,
                    replacement: sub.replacement,
                    global: self.flag("gdefault"),
                    ..Default::default()
                };
            }
        }
        while !s.is_empty() {
            match s[0] {
                b'0'..=b'9' => {
                    let n = number(&mut s)?.unwrap_or(1);
                    if n == 0 {
                        return Err("Positive count required");
                    }
                    lo = hi;
                    hi = lo.saturating_add(n - 1).min(self.buffer.rows());
                    continue;
                }
                b' ' | b'\t' => {}
                b'c' => sub.confirm = !sub.confirm,
                b'g' => sub.global = !sub.global,
                b'I' => sub.icase = Some(false),
                b'i' => sub.icase = Some(true),
                b'n' => sub.count = true,
                b'e' => sub.quiet = true,
                b'p' | b'l' | b'#' => sub.print = Some(s[0]),
                b'r' if repeat => pattern.clear(),
                b'"' => break,
                _ => return Err(self.blame(s, "Trailing characters")),
            }
            s = &s[1..];
        }
        let (count_only, quiet) = (sub.count, sub.quiet);
        let re = self.pattern(&pattern, sub.icase)?;
        sub.pattern.clone_from(&self.last_pattern);
        self.last_sub = Some(sub.clone());
        if !self.in_global {
            self.substituted = (0, 0);
        }
        if sub.replacement.starts_with(b"\\=") && !count_only {
            if sub.confirm {
                return Err("An expression after \\= has no flag c here");
            }
            let (count, changes) = self.made_lines(&re, &sub, sub.global, (lo, hi), out)?;
            self.jumped |= count > 0;
            if changes.is_empty() {
                return if self.in_global || quiet {
                    Ok(None)
                } else {
                    Err(NO_MATCH)
                };
            }
            self.substituted.0 += count;
            self.substituted.1 += changes.len();
            let known = |(from, to, text)| (from, to, text, Vec::new());
            self.replace_lines(changes.into_iter().map(known).collect());
            if !self.in_global {
                self.tell_substitutions();
            }
            return Ok(sub.print);
        }
        if sub.confirm && self.ask && !count_only {
            let asking = Asking::new(re, &sub, sub.global, &self.buffer, (lo, hi));
            self.asking = Some(asking);
            let found = self.ask_next()?;
            self.jumped |= found;
            if found || self.in_global || quiet {
                return Ok(None);
            }
            return Err(NO_MATCH);
        }
        let mut prompt = Confirmation {
            answers: &mut *input.answers,
            out,
            silent: self.silent(),
            asked: false,
            rest: None,
            tabstop: self.stops(),
            error: None,
        };
        let joins = sub.pattern == b"\\n" && sub.replacement.is_empty();
        if joins && !sub.confirm && !count_only {
            // Vim does this as a join, and goes to where the last line begins.
            let to = (hi + 1).min(self.buffer.rows());
            let (text, at) = self.joined(lo, to, true);
            if to > lo {
                let text = vec![Text::from(text)];
                self.buffer.replace_at(lo - 1, to + 1 - lo, text, Some(&[]));
            }
            self.went = Some((lo, Some(at)));
            return Ok(sub.print);
        }
        let made = sub.made();
        let mut changes = Vec::new();
        let (mut row, mut count, mut asked) = (lo, 0, None);
        while row <= hi {
            if let Err(error) = self.checkpoint() {
                if !sub.confirm {
                    return Err(error);
                }
                prompt.error = Some(error);
                break;
            }
            let accept = |before: &[u8], rest: &[u8], matched: usize| {
                if sub.confirm && prompt.rest.is_none() {
                    asked = Some(row);
                }
                !sub.confirm || prompt.error.is_none() && prompt.accept(before, rest, matched)
            };
            let changed = made.replace(&re, &self.buffer, sub.global, (row, hi), accept)?;
            let mut to = row;
            if let Some(changed) = changed {
                count += changed.count;
                to = changed.to;
                changes.push((row, to, changed.text, changed.steps));
            }
            if prompt.error.is_some() || prompt.rest == Some(false) {
                break;
            }
            row = to + 1;
        }
        self.jumped |= count > 0 || asked.is_some();
        if count_only {
            if count == 0 {
                return if quiet { Ok(None) } else { Err(NO_MATCH) };
            }
            let lines = changes.len();
            let matches = if count == 1 { "match" } else { "matches" };
            let plural = if lines == 1 { "" } else { "s" };
            let text = format!("{count} {matches} on {lines} line{plural}");
            match self.silent() {
                true => self.keep_message(text.as_bytes()),
                false => writeln!(prompt.out, "{text}").map_err(|_| WRITE)?,
            }
            return Ok(None);
        }
        let error = prompt.error;
        if changes.is_empty() && error.is_none() {
            if let Some(asked) = asked {
                self.buffer.focus(asked);
            }
            // Measured: to leave every match as it is is no failure.
            return if self.in_global || quiet || prompt.asked {
                Ok(None)
            } else {
                Err(NO_MATCH)
            };
        }
        self.substituted.0 += count;
        self.substituted.1 += changes.len();
        let last = changes.last().map_or(0, |change| change.1);
        self.replace_lines(changes);
        if let Some(asked) = asked.filter(|asked| *asked > last) {
            // Measured: the last question has the cursor.
            self.buffer.focus(self.buffer.dot + asked - last);
        }
        if !self.in_global {
            self.tell_substitutions();
        }
        error.map_or(Ok(sub.print), Err)
    }
}

/// The replacement of an ex command. A backslash before the delimiter stays, and means
/// nothing.
pub(crate) fn replacement_field(s: &mut &[u8], delim: u8) -> (Vec<u8>, bool) {
    let mut at = 0;
    while at < s.len() && s[at] != delim {
        at += if s[at] == b'\\' { 2 } else { 1 };
    }
    let at = at.min(s.len());
    let text = s[..at].to_vec();
    let closed = at < s.len();
    *s = s.get(at + 1..).unwrap_or_default();
    (text, closed)
}
