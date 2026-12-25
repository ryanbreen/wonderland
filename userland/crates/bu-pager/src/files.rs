//! less(1) -t, -T, :e and :t. Read traditional ctags(1) records as
//! bytes. A tag address is a decimal line or a delimited search.
//! Skip other address forms.
use super::{names, secure::Feature, Options, Source};
use std::{
    ffi::OsString,
    io::{self, BufRead},
    os::unix::ffi::OsStringExt,
};

pub enum Address {
    Line(usize),
    Pattern {
        text: Vec<u8>,
        start: bool,
        end: bool,
        back: bool,
    },
}
impl Address {
    pub fn locate(&self, src: &mut Source) -> io::Result<usize> {
        match self {
            Self::Line(n) => src.line(0, n.saturating_sub(1)),
            Self::Pattern {
                text,
                start: anchored,
                end: exact,
                back,
            } => {
                let mut at = if *back { src.len } else { 0 };
                while if *back { at > 0 } else { at < src.len } {
                    let (start, end) = if *back {
                        (src.prev(at, false)?, at)
                    } else {
                        (at, src.next(at, false)?)
                    };
                    let line = src.text(start, end)?;
                    let found = match (*anchored, *exact) {
                        (true, true) => line == *text,
                        (true, false) => line.starts_with(text),
                        (false, true) => line.ends_with(text),
                        (false, false) => {
                            text.is_empty() || line.windows(text.len()).any(|s| s == text)
                        }
                    };
                    if found {
                        return Ok(start);
                    }
                    at = if *back { start } else { end };
                }
                Err(io::Error::other("tag pattern not found"))
            }
        }
    }
}
impl Options {
    pub fn tags(&mut self, tag: &[u8]) -> io::Result<Vec<Address>> {
        if self.closed.has(Feature::Tags) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut files = Vec::new();
        let mut addresses = Vec::new();
        let reader = io::BufReader::new(std::fs::File::open(&self.tags)?);
        for line in reader.split(b'\n') {
            let line = line?;
            let mut parts = line.split(|c| *c == b'\t');
            if parts.next() != Some(tag) {
                continue;
            }
            let (Some(path), Some(address)) = (parts.next(), parts.next()) else {
                continue;
            };
            let address = address.trim_ascii_end();
            let address = address.strip_suffix(b";\"").unwrap_or(address);
            let dest = if let Some((&sep @ (b'/' | b'?'), s)) = address.split_first() {
                let s = s.strip_suffix(&[sep]).unwrap_or(s);
                // ctags copies source bytes between optional line anchors.
                // A quoted delimiter or backslash denotes the byte itself.
                let start = s.starts_with(b"^");
                let mut bytes = s[usize::from(start)..].iter().copied();
                let mut text = Vec::new();
                let mut end = false;
                while let Some(c) = bytes.next() {
                    if c == b'$' && bytes.len() == 0 {
                        end = true;
                    } else if c == b'\\' {
                        text.push(bytes.next().unwrap_or(c))
                    } else {
                        text.push(c)
                    }
                }
                Address::Pattern {
                    text,
                    start,
                    end,
                    back: sep == b'?',
                }
            } else {
                let Some(n) = std::str::from_utf8(address)
                    .ok()
                    .and_then(|s| s.parse().ok())
                else {
                    continue;
                };
                Address::Line(n)
            };
            files.push(OsString::from_vec(path.to_vec()));
            addresses.push(dest)
        }
        if files.is_empty() {
            return Err(io::Error::other("tag not found"));
        }
        self.files = files;
        self.tag = Some(tag.to_vec());
        Ok(addresses)
    }

    /// The files that someone names in a line: words, with quotes, backslashes,
    /// patterns, variables of the environment, and `~`.
    pub fn examine(&self, bytes: &[u8]) -> Vec<OsString> {
        let globs = !self.closed.has(Feature::Glob);
        let mut files = Vec::new();
        let mut word: Option<Vec<u8>> = None;
        // Whether something in the word is more than itself.
        let mut special = false;
        let mut quoted = false;
        let mut finish = |word: Option<Vec<u8>>, special: bool| {
            let Some(mut name) = word else { return };
            if special {
                name = names::at_home(name);
                let found = names::expand(&name);
                if names::is_pattern(&name) && !found.is_empty() {
                    files.extend(found.into_iter().map(names::os));
                    return;
                }
            }
            files.push(names::os(name))
        };
        let mut iter = bytes.iter();
        while let Some(&b) = iter.next() {
            if b == b'\\' {
                word.get_or_insert_default()
                    .push(*iter.next().unwrap_or(&b))
            } else if b == if quoted { self.quotes.1 } else { self.quotes.0 } {
                quoted = !quoted;
                word.get_or_insert_default();
            } else if !quoted && b.is_ascii_whitespace() {
                finish(word.take(), std::mem::take(&mut special))
            } else if let Some((value, len)) = (b == b'$' && globs && !quoted)
                .then(|| names::variable(iter.as_slice()))
                .flatten()
            {
                word.get_or_insert_default().extend(value);
                iter = iter.as_slice()[len..].iter();
            } else {
                special |= globs && !quoted && (b == b'~' && word.is_none() || b"*?[".contains(&b));
                word.get_or_insert_default().push(b)
            }
        }
        finish(word, special);
        files
    }
}

pub fn modeline(text: &[u8]) -> Option<Vec<usize>> {
    for name in [b"vim:".as_slice(), b"vi:", b"ex:", b"less:"] {
        let Some(at) = text.windows(name.len()).position(|s| s == name) else {
            continue;
        };
        let mut body = text[at + name.len()..].trim_ascii_start();
        if let Some(set) = body.strip_prefix(b"set ") {
            body = set.split(|&c| c == b':').next()?
        } else if name == b"less:" {
            continue;
        }
        for field in body.split(|c| c.is_ascii_whitespace() || *c == b':') {
            if let Some(stops) = field
                .strip_prefix(b"ts=")
                .or_else(|| field.strip_prefix(b"tabstop="))
            {
                return super::options::tabs(stops);
            }
        }
    }
    None
}
