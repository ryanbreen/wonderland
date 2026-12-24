//! Address expressions from POSIX.1-2024 ed and ex, Extended Description.
use super::{Editor, Result, ADDRESS, NO_MATCH};
use bu_regex::{Options, Regex};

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

pub(crate) fn field(s: &mut &[u8], delim: u8, pattern: bool) -> Result<(Vec<u8>, bool)> {
    scan(s, delim, pattern, true, false)
}

fn scan(s: &mut &[u8], delim: u8, pattern: bool, magic: bool, ex: bool) -> Result<(Vec<u8>, bool)> {
    let mut part = Vec::new();
    while !s.is_empty() {
        let b = take(s)?;
        if b == delim {
            return Ok((part, true));
        }
        if pattern && magic && b == b'[' {
            let start = *s;
            bracket(s)?;
            part.push(b);
            part.extend_from_slice(&start[..start.len() - s.len()]);
        } else if b == b'\\' && !s.is_empty() {
            let c = take(s)?;
            if pattern && !magic && c == b'[' && c != delim {
                let start = *s;
                bracket(s)?;
                part.extend_from_slice(b"\\[");
                part.extend_from_slice(&start[..start.len() - s.len()]);
                continue;
            }
            // A quoted delimiter is literal even if it is a BRE operator.
            let operator = if pattern {
                matches!(c, b'^' | b'$') || magic && matches!(c, b'.' | b'*' | b'[' | b'~')
            } else {
                matches!(c, b'&' | b'~' | b'%')
            };
            if c != delim || ex && operator {
                part.push(b)
            }
            part.push(c)
        } else {
            part.push(b)
        }
    }
    Ok((part, false))
}

/// What a backslash and a letter mean in Vim's patterns (pattern.txt, character classes),
/// where a POSIX expression has no word for it.
fn atom(c: u8) -> Result<Option<&'static [u8]>> {
    Ok(Some(match c {
        b'd' => b"[0-9]",
        b'D' => b"[^0-9]",
        b'x' => b"[0-9A-Fa-f]",
        b'X' => b"[^0-9A-Fa-f]",
        b'o' => b"[0-7]",
        b'O' => b"[^0-7]",
        b'a' => b"[A-Za-z]",
        b'A' => b"[^A-Za-z]",
        b'h' => b"[A-Za-z_]",
        b'H' => b"[^A-Za-z_]",
        b'l' => b"[a-z]",
        b'L' => b"[^a-z]",
        b'u' => b"[A-Z]",
        b'U' => b"[^A-Z]",
        b's' => b"[ \t]",
        b'S' => b"[^ \t]",
        b't' => b"\t",
        b'r' => b"\r",
        b'e' => b"\x1b",
        b'=' => b"\\?",
        b'm' => b"",
        b'v' | b'V' | b'M' | b'n' | b'z' | b'_' | b'%' | b'@' | b'&' => return Err(VIM_PATTERN),
        _ => return Ok(None),
    }))
}
const VIM_PATTERN: &str =
    "Not supported in a pattern: \\v, \\V, \\M, \\n, \\z, \\_, \\%, \\@, and \\&";

impl Editor {
    pub(crate) fn pattern_field(&self, s: &mut &[u8], delim: u8) -> Result<(Vec<u8>, bool)> {
        if !self.options.ex {
            return field(s, delim, true);
        }
        scan(s, delim, true, self.flag("magic"), true)
    }

    pub(crate) fn replacement_field(&self, s: &mut &[u8], delim: u8) -> Result<(Vec<u8>, bool)> {
        scan(s, delim, false, false, self.options.ex)
    }

    // Translate ex syntax once. A repeated search reuses this BRE, but
    // recompiles it under the current ignorecase option (Edit Options).
    fn basic_pattern(&self, mut s: &[u8]) -> Result<Vec<u8>> {
        let magic = self.flag("magic");
        let mut bre = Vec::with_capacity(s.len());
        while !s.is_empty() {
            let quoted = s[0] == b'\\';
            if quoted {
                take(&mut s)?;
            }
            let c = take(&mut s)?;
            match c {
                b'[' if quoted != magic => {
                    let start = s;
                    bracket(&mut s)?;
                    bre.push(c);
                    bre.extend_from_slice(&start[..start.len() - s.len()]);
                }
                b'~' if quoted != magic => {
                    let previous = self.last_sub.as_ref().ok_or("No previous substitution")?;
                    let mut template = previous.replacement.as_slice();
                    while !template.is_empty() {
                        let mut literal = take(&mut template)?;
                        if literal == b'\\' && !template.is_empty() {
                            literal = take(&mut template)?;
                        }
                        if matches!(literal, b'\\' | b'.' | b'*' | b'[' | b'^' | b'$') {
                            bre.push(b'\\');
                        }
                        bre.push(literal);
                    }
                }
                b'~' => bre.push(c),
                b'.' | b'*' | b'[' => {
                    if quoted == magic {
                        bre.push(b'\\');
                    }
                    bre.push(c);
                }
                _ => {
                    if quoted && (magic || matches!(c, b'\\' | b'^' | b'$' | b'<' | b'>')) {
                        bre.push(b'\\');
                    }
                    bre.push(c);
                }
            }
        }
        Ok(bre)
    }

    pub fn regex(&mut self, pattern: &[u8], icase: Option<bool>) -> Result<Regex> {
        if self.options.ex && !pattern.is_empty() {
            let bre = self.basic_pattern(pattern)?;
            if bre.is_empty() {
                return Err("Empty pattern");
            }
            return self.compile_pattern(&bre, icase);
        }
        self.compile_pattern(pattern, icase)
    }

    /// The regular expression of a pattern, or of the last one, without making it the last.
    pub fn search_again(&self, pattern: &[u8]) -> Option<Regex> {
        let bre = self.basic_pattern(pattern).ok()?;
        self.build(&bre, None).ok()
    }

    fn build(&self, pattern: &[u8], icase: Option<bool>) -> Result<Regex> {
        let p = if pattern.is_empty() {
            self.last_pattern.as_slice()
        } else {
            pattern
        };
        if p.is_empty() {
            return Err("No previous pattern");
        }
        // Vim's reference manual, smartcase: a capital letter in the pattern counts.
        let mut quoted = false;
        let capital = p.iter().any(|b| {
            let found = b.is_ascii_uppercase() && !quoted;
            quoted = *b == b'\\' && !quoted;
            found
        });
        let fold = self.ignore_case && !(capital && self.flag("smartcase"));
        let mut fold = icase.unwrap_or(fold);
        let mut text = Vec::new();
        if self.options.ex {
            let mut rest = p;
            while let Some((&b, tail)) = rest.split_first() {
                rest = tail;
                if b == b'[' {
                    bracket(&mut rest)?;
                    text.push(b);
                    text.extend_from_slice(&tail[..tail.len() - rest.len()]);
                    continue;
                }
                let Some((&c, after)) = tail.split_first().filter(|_| b == b'\\') else {
                    text.push(b);
                    continue;
                };
                rest = after;
                match c {
                    // Anywhere in a pattern these say whether case counts.
                    b'c' | b'C' => fold = c == b'c',
                    _ => match atom(c)? {
                        Some(atom) => text.extend_from_slice(atom),
                        None => text.extend([b, c]),
                    },
                }
            }
        }
        Regex::new_bytes(
            if self.options.ex { &text } else { p },
            Options {
                extended: self.options.extended,
                icase: fold,
                charset: self.options.charset,
                ..Options::default()
            },
        )
        .map_err(|e| match self.options.ex {
            true => "Invalid regular expression",
            false => e.regcomp(p),
        })
    }

    pub(crate) fn compile_pattern(&mut self, pattern: &[u8], icase: Option<bool>) -> Result<Regex> {
        let re = self.build(pattern, icase)?;
        if !pattern.is_empty() {
            self.last_pattern = pattern.to_vec()
        }
        Ok(re)
    }
    pub(crate) fn address(&mut self, s: &mut &[u8]) -> Result<Option<usize>> {
        *s = s.trim_ascii_start();
        let len = self.buffer.len();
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
                let id = self.buffer.marks.get(&take(s)?).ok_or(ADDRESS)?;
                self.buffer.position(*id).ok_or(ADDRESS)?
            }
            Some(b'/' | b'?') => {
                let delim = take(s)?;
                let (pat, _) = self.pattern_field(s, delim)?;
                let re = self.regex(&pat, None)?;
                let mut i = self.buffer.dot;
                let mut found = None;
                let visits = if !self.options.ex || self.flag("wrapscan") {
                    len
                } else if delim == b'/' {
                    len.saturating_sub(i)
                } else {
                    i.saturating_sub(1)
                };
                for _ in 0..visits {
                    self.checkpoint()?;
                    i = if delim == b'/' {
                        i % len + 1
                    } else if i <= 1 {
                        len
                    } else {
                        i - 1
                    };
                    if re
                        .is_match_bytes(&self.buffer.lines[i - 1].text)
                        .map_err(|_| "Invalid pattern")?
                    {
                        found = Some(i);
                        break;
                    }
                }
                found.ok_or(NO_MATCH)?
            }
            Some(b'+' | b'-' | b'^') => self.buffer.dot,
            _ => return Ok(None),
        };
        loop {
            *s = s.trim_ascii_start();
            let add = match s.first() {
                Some(b'+' | b'-' | b'^') => take(s)? == b'+',
                Some(b'0'..=b'9') => true,
                _ => break,
            };
            // In ed a sign with a blank after it is one line, and a number after that adds to it.
            if self.options.ex {
                *s = s.trim_ascii_start();
            }
            let count = number(s)?.unwrap_or(1);
            n = if add {
                n.checked_add(count)
            } else {
                n.checked_sub(count)
            }
            .ok_or(ADDRESS)?;
        }
        if n > len {
            return Err(ADDRESS);
        }
        Ok(Some(n))
    }
    pub(crate) fn addresses(&mut self, s: &mut &[u8]) -> Result<Option<(usize, usize)>> {
        let len = self.buffer.len();
        let ex = self.options.ex;
        if let Some(rest) = s.strip_prefix(b"%").filter(|_| ex) {
            *s = rest;
            return Ok(Some((1, len)));
        }
        let mut last = self.address(s)?;
        let mut first = last;
        // In ed % is another spelling of a comma.
        while matches!(s.first(), Some(b',' | b';')) || !ex && s.first() == Some(&b'%') {
            let semi = take(s)? == b';';
            let start = last.unwrap_or(if semi || self.options.ex {
                self.buffer.dot
            } else {
                1
            });
            if semi {
                self.buffer.dot = start
            }
            first = Some(start);
            // In ed only a bare separator extends to the end. In ex
            // either omitted address denotes dot (updated by ';').
            let default_end = if self.options.ex {
                self.buffer.dot
            } else {
                last.unwrap_or(len)
            };
            last = Some(self.address(s)?.unwrap_or(default_end));
        }
        if first > last {
            return Err(ADDRESS);
        }
        Ok(first.zip(last))
    }
}
