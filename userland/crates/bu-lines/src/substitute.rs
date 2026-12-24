//! POSIX.1-2024 ed and ex Substitute. Byte ranges from bu-regex refer to the original
//! input, including malformed bytes.
use super::{
    address::{number, take},
    buffer::Text,
    commands::ed_suffix,
    read_line, seen, Editor, Result, NO_MATCH, WRITE,
};
use bu_bytes::{ByteString, Charset, Unit::Scalar};
use bu_regex::{Captures, Regex};
use std::io::{BufRead, Write};

#[derive(Clone, Default)]
pub(crate) struct Substitution {
    pattern: Vec<u8>,
    pub(crate) replacement: Vec<u8>,
    ex: bool,
    charset: Charset,
    global: bool,
    confirm: bool,
    which: usize,
    /// Whether case counts, if a flag says so.
    icase: Option<bool>,
    print: Option<u8>,
}
impl Substitution {
    fn expand(&self, data: &[u8], groups: &Captures, out: &mut ByteString) {
        let mut case = None;
        let mut once = None;
        let mut units = self.charset.units(&self.replacement);
        while let Some(mut literal) = units.next() {
            let mut group = None;
            if literal == Scalar('&') {
                group = Some(0);
            } else if literal == Scalar('\\') {
                match units.next() {
                    Some(Scalar(n @ '1'..='9')) => group = Some(n as usize - '0' as usize),
                    Some(Scalar(c @ ('l' | 'u'))) if self.ex => {
                        once = Some(c == 'u');
                        continue;
                    }
                    Some(Scalar(c @ ('L' | 'U' | 'e' | 'E'))) if self.ex => {
                        case = matches!(c, 'L' | 'U').then_some(c == 'U');
                        once = None;
                        continue;
                    }
                    Some(c) => literal = c,
                    None => {}
                }
            }
            let mut emit = |unit| match (unit, once.take().or(case)) {
                (Scalar(c), Some(true)) => c.to_uppercase().for_each(|x| out.push_unit(Scalar(x))),
                (Scalar(c), Some(false)) => c.to_lowercase().for_each(|x| out.push_unit(Scalar(x))),
                _ => out.push_unit(unit),
            };
            if let Some(index) = group {
                match groups.get(index) {
                    Some(Some(span)) => self.charset.units(&data[span.clone()]).for_each(emit),
                    // In ed a group that the pattern does not have is its digit.
                    None if !self.ex => emit(Scalar((b'0' + index as u8) as char)),
                    _ => {}
                }
            } else {
                emit(literal)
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
                self.search_on(re, data, pos).map_err(|_| INVALID)?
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
        pos: usize,
    ) -> std::result::Result<Option<Captures>, bu_regex::Error> {
        let rest = [b" ", &data[pos..]].concat();
        let found = re.captures_at_bytes(&rest, 1)?;
        let moved = |span: std::ops::Range<usize>| span.start + pos - 1..span.end + pos - 1;
        Ok(found.map(|groups| groups.into_iter().map(|g| g.map(moved)).collect()))
    }
    fn apply(
        &self,
        re: &Regex,
        data: &[u8],
        prompt: &mut Confirmation<'_>,
    ) -> Result<Option<Vec<u8>>> {
        let (mut pos, mut copied, mut count) = (0, 0, 0);
        let mut previous = None;
        let mut out = ByteString::default();
        let mut changed = false;
        while let Some(groups) = re
            .captures_at_bytes(data, pos)
            .map_err(|_| "Invalid pattern")?
        {
            let span = groups[0].as_ref().ok_or("Missing match")?;
            if !span.is_empty() || previous != Some(span.start) {
                count += 1;
                if count == self.which || self.global && count >= self.which {
                    out.extend_from_slice(&data[copied..span.start]);
                    copied = span.start;
                    if !self.confirm || prompt.accept(&out.0, &data[copied..], span.len()) {
                        self.expand(data, &groups, &mut out);
                        copied = span.end;
                        changed = true;
                    }
                    if !self.global || prompt.error.is_some() {
                        break;
                    }
                }
            }
            previous = Some(span.end);
            pos = span.end;
            if span.is_empty() {
                if pos == data.len() {
                    break;
                }
                pos += self.charset.first(&data[pos..]);
            }
        }
        if !changed {
            return Ok(None);
        }
        out.extend_from_slice(&data[copied..]);
        Ok(Some(out.0))
    }
}

struct Confirmation<'a> {
    input: &'a mut dyn BufRead,
    out: &'a mut dyn Write,
    tabstop: usize,
    error: Option<&'static str>,
}

impl Confirmation<'_> {
    fn accept(&mut self, prefix: &[u8], rest: &[u8], matched: usize) -> bool {
        // Defer the error until confirmed edits (even on this line) are saved.
        match self.ask(prefix, rest, matched) {
            Ok(answer) => answer,
            Err(error) => {
                self.error = Some(error);
                false
            }
        }
    }

    fn ask(&mut self, prefix: &[u8], rest: &[u8], matched: usize) -> Result<bool> {
        let columns = |bytes: &[u8], mut col: usize| -> Result<usize> {
            for (i, part) in bytes.split(|&b| b == b'\t').enumerate() {
                if i != 0 {
                    col = col
                        .checked_add(self.tabstop - col % self.tabstop)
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
        for part in [prefix, hit, rest] {
            self.out.write_all(&part).map_err(|_| WRITE)?;
        }
        writeln!(self.out).map_err(|_| WRITE)?;
        self.out.write_all(&indicator).map_err(|_| WRITE)?;
        writeln!(self.out).map_err(|_| WRITE)?;
        self.out.flush().map_err(|_| WRITE)?;
        // Affirmative initial in the POSIX locale.
        Ok(read_line(self.input)?.is_some_and(|line| matches!(line.first(), Some(b'y' | b'Y'))))
    }
}

impl Substitution {
    /// ed's suffixes. Each stands once, in any order, and a count excludes g. Those of a
    /// repeated substitution turn g and p around, and r takes the last pattern of a search.
    fn suffixes(&mut self, mut s: &[u8], repeat: bool) -> Result<()> {
        const INVALID: &str = "Invalid command suffix";
        let mut seen = Vec::new();
        while let Some(&b) = s.first() {
            let kind = match b {
                b'1'..=b'9' => {
                    self.which = number(&mut s).map_err(|_| INVALID)?.ok_or(INVALID)?;
                    self.global = false;
                    b'g'
                }
                b'g' => {
                    self.which = 1;
                    self.global = !(repeat && self.global);
                    b'g'
                }
                b'p' if repeat => {
                    self.print = self.print.is_none().then_some(b'p');
                    b
                }
                b'r' if repeat => {
                    self.pattern.clear();
                    b
                }
                b'p' | b'l' | b'n' if !repeat => b,
                b'i' | b'I' if !repeat => {
                    self.icase = Some(true);
                    b'I'
                }
                _ => return Err(INVALID),
            };
            if seen.contains(&kind) {
                return Err(INVALID);
            }
            seen.push(kind);
            if !b.is_ascii_digit() {
                s = &s[1..];
            }
        }
        if !repeat {
            seen.retain(|b| matches!(b, b'p' | b'l' | b'n'));
            self.print = ed_suffix(None, &seen)?.or(self.print);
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
    // Normalize to the template consumed by expand, resolving ~ just once
    // so repeated substitutions retain their original replacement.
    fn template(&self, mut raw: &[u8], delim: u8) -> Result<Vec<u8>> {
        let magic = self.flag("magic");
        let mut result = Vec::new();
        while !raw.is_empty() {
            let quoted = raw[0] == b'\\' && raw.len() > 1;
            if quoted {
                take(&mut raw)?;
            }
            let c = take(&mut raw)?;
            let special = if quoted { !magic && c != delim } else { magic };
            match c {
                b'~' if special => result.extend_from_slice(
                    &self
                        .last_sub
                        .as_ref()
                        .ok_or("No previous substitution")?
                        .replacement,
                ),
                b'&' if !special => result.extend_from_slice(b"\\&"),
                b'&' | b'~' => result.push(c),
                b'\r' | b'r' if quoted => result.push(b'\n'),
                b't' if quoted => result.push(b'\t'),
                _ => {
                    if quoted {
                        result.push(b'\\');
                    }
                    result.push(c);
                }
            }
        }
        Ok(result)
    }

    /// Say how many matches a substitution would replace.
    fn count_matches(
        &mut self,
        re: &Regex,
        lo: usize,
        hi: usize,
        all: bool,
        quiet: bool,
        out: &mut dyn Write,
    ) -> Result<Option<u8>> {
        let (mut matches, mut lines) = (0, 0);
        for row in lo..=hi {
            let text = self.buffer.line(row).unwrap_or_default();
            let mut at = 0;
            let mut found = 0;
            while let Some(hit) = re.find_at_bytes(text, at).map_err(|_| "Invalid pattern")? {
                found += 1;
                let step = self.options.charset.first(&text[hit.end..]);
                at = hit.end + if hit.is_empty() { step } else { 0 };
                if !all || at >= text.len() {
                    break;
                }
            }
            matches += found;
            lines += usize::from(found > 0);
        }
        if matches == 0 {
            return if quiet { Ok(None) } else { Err(NO_MATCH) };
        }
        let plural =
            |n: usize, one: &'static str, more: &'static str| if n == 1 { one } else { more };
        writeln!(
            out,
            "{matches} {} on {lines} {}",
            plural(matches, "match", "matches"),
            plural(lines, "line", "lines")
        )
        .map_err(|_| WRITE)?;
        Ok(None)
    }

    pub(crate) fn substitute(
        &mut self,
        lo: usize,
        hi: usize,
        args: &[u8],
        input: &mut dyn BufRead,
        out: &mut dyn Write,
    ) -> Result<Option<u8>> {
        self.buffer.check(lo, hi)?;
        let ex = self.options.ex;
        let mut s = if ex { args.trim_ascii_start() } else { args };
        let mut continuation;
        let mut repeat = s.first().is_none_or(|b| match ex {
            true => b.is_ascii_alphanumeric(),
            false => matches!(b, b'1'..=b'9' | b'g' | b'p' | b'r'),
        });
        let mut sub = if repeat {
            self.last_sub.clone().ok_or("No previous substitution")?
        } else {
            let delim = self.delimiter(&mut s)?;
            let (pattern, closed) = self.pattern_field(&mut s, delim)?;
            if !closed && !ex {
                return Err("Missing pattern delimiter");
            }
            let (mut replacement, mut closed) = self.replacement_field(&mut s, delim)?;
            // The outer global list already removed the continuation
            // backslash. Inside an open replacement its newline is text.
            while self.in_global && !closed {
                let Some(line) = read_line(input)? else { break };
                continuation = line;
                s = &continuation;
                let (part, end) = self.replacement_field(&mut s, delim)?;
                replacement.push(b'\n');
                replacement.extend(part);
                closed = end;
            }
            if ex && pattern.is_empty() && replacement.is_empty() {
                repeat = true;
                self.last_sub.clone().ok_or("No previous substitution")?
            } else {
                if replacement == b"%" && !self.options.traditional {
                    replacement = self
                        .last_sub
                        .as_ref()
                        .ok_or("No previous substitution")?
                        .replacement
                        .clone()
                } else if ex {
                    replacement = self.template(&replacement, delim)?;
                }
                Substitution {
                    ex: self.options.ex,
                    charset: self.options.charset,
                    pattern,
                    replacement,
                    which: 1,
                    print: (!closed && !self.options.ex).then_some(b'p'),
                    ..Default::default()
                }
            }
        };
        if ex {
            let remembered = self.last_sub.as_ref().filter(|_| self.flag("edcompatible"));
            sub.global = remembered.is_some_and(|prev| prev.global);
            sub.confirm = remembered.is_some_and(|prev| prev.confirm);
            sub.print = None;
            sub.icase = None;
        }
        let (mut lo, mut hi) = (lo, hi);
        if !ex {
            sub.suffixes(s, repeat)?;
            s = b"";
        }
        let (mut count_only, mut quiet) = (false, false);
        while !s.is_empty() {
            match s[0] {
                b'0'..=b'9' => {
                    let n = number(&mut s)?.ok_or("Invalid suffix")?;
                    lo = hi;
                    hi = lo
                        .checked_add(n.checked_sub(1).ok_or("Invalid count")?)
                        .ok_or("Invalid count")?;
                    self.buffer.check(lo, hi)?;
                    continue;
                }
                b' ' | b'\t' => {}
                b'c' => sub.confirm = !sub.confirm,
                b'g' => sub.global = !sub.global,
                b'I' => sub.icase = Some(false),
                b'i' => sub.icase = Some(true),
                // Vim's reference manual, s_flags: only count, and no error without a match.
                b'n' => count_only = true,
                b'e' => quiet = true,
                b'p' | b'l' | b'#' => sub.print = Some(s[0]),
                b'r' => sub.pattern.clear(),
                _ => return Err("Invalid command suffix"),
            }
            s = &s[1..];
        }
        let re = if repeat {
            self.compile_pattern(&sub.pattern, sub.icase)?
        } else {
            self.regex(&sub.pattern, sub.icase)?
        };
        sub.pattern.clone_from(&self.last_pattern);
        self.last_sub = Some(sub.clone());
        if count_only {
            return self.count_matches(&re, lo, hi, sub.global, quiet, out);
        }
        let mut changes = Vec::new();
        let mut prompt = Confirmation {
            input,
            out,
            tabstop: self.num("tabstop"),
            error: None,
        };
        for i in lo - 1..hi {
            if let Err(error) = self.checkpoint() {
                if !sub.confirm {
                    return Err(error);
                }
                prompt.error = Some(error);
                break;
            }
            let data = &self.buffer.lines[i].text;
            let text = if ex {
                sub.apply(&re, data, &mut prompt)?
            } else {
                sub.apply_ed(&re, data)?
            };
            if let Some(text) = text {
                changes.push((i, text));
            }
            if prompt.error.is_some() {
                break;
            }
        }
        if changes.is_empty() && prompt.error.is_none() {
            return if self.in_global || quiet {
                Ok(None)
            } else {
                Err(NO_MATCH)
            };
        }
        let mut offset = 0;
        for (i, text) in changes {
            let lines: Vec<_> = text.split(|&b| b == b'\n').map(Text::from).collect();
            let at = i + offset;
            offset += lines.len() - 1;
            self.buffer.replace(at, 1, lines);
        }
        prompt.error.map_or(Ok(sub.print), Err)
    }
}
