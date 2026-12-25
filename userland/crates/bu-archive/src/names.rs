//! GNU tar manual, Modifying File and Member Names. A transform can
//! select member names (r), symbolic targets (s), and hard targets (h).
use super::*;
use bu_bytes::ByteSlice;
use bu_regex::{Options as RegexOptions, Regex};

// GNU tar 1.35 §6.2, file name escapes. The slash capture confirms
// that octal values use the low byte and a decoded NUL ends the name.
pub(super) fn unquote(name: &mut Vec<u8>) {
    let Some(mut read) = name.iter().position(|&b| b == b'\\') else {
        return;
    };
    let mut written = read;
    while read < name.len() {
        let mut byte = name[read];
        read += 1;
        if byte == b'\\' && read < name.len() {
            let escape = name[read];
            read += 1;
            byte = match escape {
                b'\\' => b'\\',
                b'a' => 7,
                b'b' => 8,
                b'f' => 12,
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                b'v' => 11,
                b'?' => 127,
                b'0'..=b'7' => {
                    let mut value = escape - b'0';
                    for _ in 0..2 {
                        let Some(&next @ b'0'..=b'7') = name.get(read) else {
                            break;
                        };
                        value = (value << 3) | (next - b'0');
                        read += 1;
                    }
                    value
                }
                _ => {
                    name[written] = b'\\';
                    written += 1;
                    escape
                }
            };
        }
        if byte == 0 {
            break;
        }
        name[written] = byte;
        written += 1;
    }
    name.truncate(written);
}

/// How letters change in a replacement (GNU tar manual, Modifying File and Member
/// Names). `Next` changes the first byte of the next piece, and leaves the rest of it.
#[derive(Clone, Copy, PartialEq)]
enum Case {
    Keep,
    All { upper: bool },
    Next { upper: bool },
}
enum Piece {
    Text(Vec<u8>),
    Group(usize),
    Case(Case),
}
/// The case in force, and the one that returns after a `Next`.
struct Cases {
    now: Case,
    then: Case,
}
impl Cases {
    fn set(&mut self, case: Case) {
        self.then = match case {
            Case::Next { .. } => self.now,
            _ => Case::Keep,
        };
        self.now = case;
    }
    fn push(&mut self, out: &mut Vec<u8>, piece: &[u8]) {
        let start = out.len();
        out.extend_from_slice(piece);
        let piece = &mut out[start..];
        let (part, upper) = match self.now {
            Case::Next { upper } if !piece.is_empty() => {
                self.now = std::mem::replace(&mut self.then, Case::Keep);
                (&mut piece[..1], upper)
            }
            Case::All { upper } => (piece, upper),
            _ => return,
        };
        if upper {
            part.make_ascii_uppercase()
        } else {
            part.make_ascii_lowercase()
        }
    }
}

fn wrong(text: impl std::fmt::Display) -> io::Error {
    tar::metadata::usage(&format!("Invalid transform {text}"))
}

/// Split a replacement at its escapes, whose groups must exist among `groups`.
fn pieces(text: &[u8], groups: usize) -> Result<Vec<Piece>> {
    let mut out = vec![];
    let mut plain = vec![];
    let mut it = text.iter().copied();
    while let Some(c) = it.next() {
        let piece = match c {
            b'&' => Piece::Group(0),
            b'\\' => match it.next().ok_or_else(|| wrong("expression"))? {
                d @ b'0'..=b'9' => {
                    let group = usize::from(d - b'0');
                    if group > groups {
                        return Err(wrong("replacement: back reference out of range"));
                    }
                    Piece::Group(group)
                }
                b'U' => Piece::Case(Case::All { upper: true }),
                b'L' => Piece::Case(Case::All { upper: false }),
                b'E' => Piece::Case(Case::Keep),
                b'u' => Piece::Case(Case::Next { upper: true }),
                b'l' => Piece::Case(Case::Next { upper: false }),
                c @ (b'&' | b'\\') => Piece::Text(vec![c]),
                c => {
                    let mut escape = vec![b'\\', c];
                    // The reference reads no octal here, and keeps an escape it does not know.
                    if c != b'?' {
                        unquote(&mut escape);
                    }
                    Piece::Text(escape)
                }
            },
            _ => {
                plain.push(c);
                continue;
            }
        };
        if !plain.is_empty() {
            out.push(Piece::Text(std::mem::take(&mut plain)));
        }
        out.push(piece);
    }
    if !plain.is_empty() {
        out.push(Piece::Text(plain));
    }
    Ok(out)
}

pub struct Transform {
    re: Regex,
    replace: Vec<Piece>,
    scope: [bool; 3],
    global: bool,
    start: usize,
}
fn part(input: &mut &[u8], sep: u8) -> Result<Vec<u8>> {
    let mut out = vec![];
    while let Some((&b, tail)) = input.split_first() {
        *input = tail;
        if b == sep {
            return Ok(out);
        }
        if b == b'\\' {
            let (&c, tail) = input.split_first().ok_or_else(|| wrong("expression"))?;
            *input = tail;
            if c != sep {
                out.push(b)
            }
            out.push(c)
        } else {
            out.push(b)
        }
    }
    Err(wrong("expression"))
}
fn scope(flags: &mut [bool; 3], c: u8, what: &str) -> Result<()> {
    let i = b"rsh"
        .iter()
        .position(|&k| k == c.to_ascii_lowercase())
        .ok_or_else(|| tar::metadata::usage(&format!("Unknown {what}: {}", char::from(c))))?;
    flags[i] = c.is_ascii_lowercase();
    Ok(())
}
impl Transform {
    pub fn parse(mut s: &[u8]) -> Result<Vec<Self>> {
        let mut out = vec![];
        let mut defaults = [true; 3];
        while !s.is_empty() {
            if let Some(rest) = s.strip_prefix(b"flags=") {
                let mut p = rest.splitn(2, |&c| c == b';');
                defaults = [false; 3];
                for &c in p.next().unwrap_or_default() {
                    scope(&mut defaults, c, "transform flag")?
                }
                s = p.next().unwrap_or_default();
                continue;
            }
            if s.len() < 2 || s[0] != b's' {
                return Err(wrong("expression"));
            }
            let sep = s[1];
            s = &s[2..];
            let pattern = part(&mut s, sep)?;
            let replace = part(&mut s, sep)?;
            let mut opts = RegexOptions {
                extended: false,
                sed: true,
                ..Default::default()
            };
            let mut flags = defaults;
            let mut global = false;
            let mut start = 0usize;
            while let Some((&c, tail)) = s.split_first() {
                s = tail;
                match c {
                    b';' => break,
                    b'g' => global = true,
                    b'i' => opts.icase = true,
                    b'x' => opts.extended = true,
                    b'0'..=b'9' => {
                        start = start.saturating_mul(10).saturating_add((c - b'0') as usize)
                    }
                    _ => scope(&mut flags, c, "flag in transform expression")?,
                }
            }
            let re = Regex::new_bytes(&pattern, opts)
                .map_err(|e| wrong(format_args!("expression: {}", e.regcomp(&pattern))))?;
            let replace = pieces(&replace, re.group_count())?;
            out.push(Self {
                re,
                replace,
                scope: flags,
                global,
                start,
            })
        }
        Ok(out)
    }
    fn apply(&self, b: &[u8]) -> Result<Vec<u8>> {
        let (mut from, mut copied, mut n) = (0, 0, 0);
        let mut out = vec![];
        let mut last_end = None;
        // A case that one match leaves in force holds for the next one too.
        let mut cases = Cases {
            now: Case::Keep,
            then: Case::Keep,
        };
        while from <= b.len() {
            let Some(groups) = self
                .re
                .captures_at_bytes(b, from)
                .map_err(io::Error::other)?
            else {
                break;
            };
            let m = groups[0]
                .as_ref()
                .ok_or_else(|| bad("missing transform match"))?;
            // A global substitution cannot consume an empty match
            // adjacent to the preceding nonempty match (transform-tail).
            if m.is_empty() && last_end == Some(m.start) {
                from = m.end + b[m.end..].units().next().map_or(1, |u| u.width());
                continue;
            }
            last_end = Some(m.end);
            n += 1;
            if n >= self.start {
                out.extend_from_slice(&b[copied..m.start]);
                for piece in &self.replace {
                    match piece {
                        Piece::Text(text) => cases.push(&mut out, text),
                        Piece::Group(i) => {
                            if let Some(range) = groups.get(*i).and_then(Option::as_ref) {
                                cases.push(&mut out, &b[range.clone()])
                            }
                        }
                        Piece::Case(case) => cases.set(*case),
                    }
                    if out.len() > PATH_LIMIT {
                        return Err(bad("transformed name too long"));
                    }
                }
                copied = m.end;
                if !self.global {
                    break;
                }
            }
            from = m.end;
            if m.is_empty() {
                from += b[from..].units().next().map_or(1, |u| u.width())
            }
        }
        out.extend_from_slice(&b[copied..]);
        Ok(out)
    }
}
impl Options {
    pub fn rewrite(&self, mut s: Vec<u8>, kind: usize) -> Result<Vec<u8>> {
        if self.rewrite.is_empty() {
            return Ok(s);
        }
        // The slash that an archive puts behind a directory is no part of its name.
        let name = if self.tar && kind == 0 { selection::trim_dir(&s).len() } else { s.len() };
        let slash = name != s.len();
        s.truncate(name);
        for t in &self.rewrite {
            if t.scope[kind] {
                s = t.apply(&s)?
            }
        }
        if slash && !s.is_empty() {
            s.push(b'/');
        }
        Ok(s)
    }
}
