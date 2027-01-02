//! Words, patterns, and names in the texts of a makefile.
use bu_messages::{raw, Message};
use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    rc::Rc,
};

/// A name or a text of a makefile, or of the command line, in a message.
pub fn seen(text: impl AsRef<[u8]>) -> Message {
    // The original writes all of them as they are, and a recipe writes what it likes to the same terminal.
    raw(text)
}

/// A text that many share.
pub type Str = Rc<[u8]>;

/// A quick hash for the names of files and variables, eight bytes at a time.
#[derive(Default)]
pub struct Quick(u64);
impl Quick {
    fn mix(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}
impl Hasher for Quick {
    fn finish(&self) -> u64 {
        // The table takes its place from the low bits and the check from the high ones.
        self.0 ^ (self.0 >> 29)
    }
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            self.mix(chunk.iter().rev().fold(0, |word, &byte| word << 8 | u64::from(byte)));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            self.mix(rest.iter().rev().fold(1, |word, &byte| word << 8 | u64::from(byte)));
        }
    }
    fn write_usize(&mut self, number: usize) {
        self.mix(number as u64);
    }
    fn write_u8(&mut self, number: u8) {
        self.mix(number.into());
    }
}
pub type Map<K, V> = HashMap<K, V, BuildHasherDefault<Quick>>;
pub type Set<K> = std::collections::HashSet<K, BuildHasherDefault<Quick>>;

/// A space or a tab.
pub fn is_blank(byte: u8) -> bool {
    byte == b' ' || byte == b'\t'
}

/// What separates words.
pub fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t'..=b'\r')
}

/// The words between white space.
#[derive(Clone)]
pub struct Words<'a>(pub &'a [u8]);
impl<'a> Iterator for Words<'a> {
    type Item = &'a [u8];
    fn next(&mut self) -> Option<&'a [u8]> {
        let start = self.0.iter().position(|&byte| !is_space(byte))?;
        let rest = self.0.get(start..)?;
        let end = rest.iter().position(|&byte| is_space(byte)).unwrap_or(rest.len());
        let (word, rest) = rest.split_at(end);
        self.0 = rest;
        Some(word)
    }
}
pub fn words(text: &[u8]) -> Words<'_> {
    Words(text)
}

pub fn trim_start(text: &[u8]) -> &[u8] {
    let start = text.iter().position(|&byte| !is_space(byte)).unwrap_or(text.len());
    text.get(start..).unwrap_or(b"")
}
pub fn trim_end(text: &[u8]) -> &[u8] {
    let end = text.iter().rposition(|&byte| !is_space(byte)).map_or(0, |last| last + 1);
    text.get(..end).unwrap_or(b"")
}
pub fn trim(text: &[u8]) -> &[u8] {
    trim_end(trim_start(text))
}

/// The first word, and what follows it without the white space between them.
pub fn split_word(text: &[u8]) -> (&[u8], &[u8]) {
    let text = trim_start(text);
    let end = text.iter().position(|&byte| is_space(byte)).unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    (word, trim_start(rest))
}

/// Append a word behind a space, if it is not the first.
pub fn push_word(out: &mut Vec<u8>, first: &mut bool, word: &[u8]) {
    if !std::mem::take(first) {
        out.push(b' ');
    }
    out.extend_from_slice(word);
}

/// A text with at most one `%` that stands for anything. Backslashes in front of a `%` quote
/// it, and quote one another there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    pub before: Vec<u8>,
    /// What follows the `%`, or nothing for a plain text.
    pub after: Option<Vec<u8>>,
}
impl Pattern {
    pub fn new(text: &[u8]) -> Self {
        let mut before: Vec<u8> = Vec::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = bu_bytes::find_byte(rest, b'%') {
            let (head, tail) = rest.split_at(at);
            let slashes = head.iter().rev().take_while(|&&byte| byte == b'\\').count();
            before.extend_from_slice(&head[..head.len() - slashes]);
            before.resize(before.len() + slashes / 2, b'\\');
            rest = tail.get(1..).unwrap_or(b"");
            if slashes % 2 == 0 {
                return Self { before, after: Some(rest.to_vec()) };
            }
            before.push(b'%');
        }
        before.extend_from_slice(rest);
        Self { before, after: None }
    }

    pub fn is_plain(&self) -> bool {
        self.after.is_none()
    }

    /// What the `%` stands for in a name that the pattern matches.
    pub fn stem<'a>(&self, name: &'a [u8]) -> Option<&'a [u8]> {
        let after = self.after.as_ref()?;
        if name.len() < self.before.len() + after.len() {
            return None;
        }
        name.strip_prefix(self.before.as_slice())?.strip_suffix(after.as_slice())
    }

    pub fn matches(&self, name: &[u8]) -> bool {
        match self.after {
            None => self.before == name,
            Some(_) => self.stem(name).is_some(),
        }
    }

    /// Put a text in the place of the `%`.
    pub fn fill(&self, stem: &[u8], out: &mut Vec<u8>) {
        out.extend_from_slice(&self.before);
        if let Some(after) = &self.after {
            out.extend_from_slice(stem);
            out.extend_from_slice(after);
        }
    }
}

/// Replace each word that the pattern matches. A `%` in the replacement stands for the same as in
/// the pattern.
pub fn replace_words(text: &[u8], pattern: &Pattern, to: &Pattern, out: &mut Vec<u8>) {
    let mut first = true;
    if pattern.is_plain() {
        // Only the words change here, and not the blanks between them. An empty one is found at the end.
        let mut rest = text;
        while !rest.is_empty() {
            let blanks = rest.iter().take_while(|&&byte| is_space(byte)).count();
            let (gap, tail) = rest.split_at(blanks);
            let end = tail.iter().position(|&byte| is_space(byte)).unwrap_or(tail.len());
            let (word, tail) = tail.split_at(end);
            out.extend_from_slice(gap);
            // The pattern can have blanks of its own.
            let behind = rest[blanks..].strip_prefix(&pattern.before[..]);
            match behind.filter(|behind| behind.first().is_none_or(|&byte| is_space(byte))) {
                Some(behind) => {
                    to.fill(b"%", out);
                    rest = behind;
                }
                None => {
                    out.extend_from_slice(word);
                    rest = tail;
                }
            }
        }
        if text.is_empty() && pattern.before.is_empty() {
            to.fill(b"%", out);
        }
        return;
    }
    // A word that a `%` matches and that nothing replaces leaves no blank behind.
    let drops = to.is_plain() && to.before.is_empty();
    for word in words(text) {
        match pattern.stem(word) {
            Some(_) if drops => {}
            Some(stem) => {
                push_word(out, &mut first, b"");
                to.fill(stem, out);
            }
            None => push_word(out, &mut first, word),
        }
    }
}

/// The place of a reference's end: `text` begins behind the opening `(` or `{`.
pub fn closing(text: &[u8], open: u8) -> Option<usize> {
    let close = if open == b'(' { b')' } else { b'}' };
    let mut depth = 0;
    for (at, &byte) in text.iter().enumerate() {
        if byte == open {
            depth += 1;
        } else if byte == close {
            if depth == 0 {
                return Some(at);
            }
            depth -= 1;
        }
    }
    None
}

/// The length of the reference that begins at a `$`, or the rest if it has no end.
pub fn reference(text: &[u8]) -> usize {
    match text.get(1) {
        Some(&open @ (b'(' | b'{')) => closing(&text[2..], open).map_or(text.len(), |at| at + 3),
        Some(_) => 2,
        None => 1,
    }
}

/// The first place outside of references that `is_end` takes.
pub fn find_outside(text: &[u8], mut is_end: impl FnMut(usize, u8) -> bool) -> Option<usize> {
    let mut at = 0;
    while let Some(&byte) = text.get(at) {
        if byte == b'$' {
            at += reference(&text[at..]);
        } else if is_end(at, byte) {
            return Some(at);
        } else {
            at += 1;
        }
    }
    None
}

/// How many backslashes stand right before this place.
pub fn slashes_before(text: &[u8], at: usize) -> usize {
    text[..at].iter().rev().take_while(|&&byte| byte == b'\\').count()
}

/// Join lines that end in a backslash: the white space around the end becomes one space. Pairs of
/// backslashes there stand for one each. For POSIX the white space before the end stays.
pub fn collapse(line: &[u8], posix: bool) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(line.len());
    let mut rest = line;
    while let Some(end) = bu_bytes::find_byte(rest, b'\n') {
        let (head, tail) = rest.split_at(end);
        let slashes = slashes_before(head, head.len());
        rest = &tail[1..];
        if slashes % 2 == 1 {
            out.extend_from_slice(&head[..head.len() - slashes]);
            out.resize(out.len() + slashes / 2, b'\\');
            if !posix {
                let kept = out.iter().rposition(|&byte| !is_blank(byte)).map_or(0, |last| last + 1);
                out.truncate(kept);
            }
            out.push(b' ');
            let start = rest.iter().position(|&byte| !is_blank(byte)).unwrap_or(rest.len());
            rest = &rest[start..];
        } else {
            out.extend_from_slice(head);
            out.push(b'\n');
        }
    }
    out.extend_from_slice(rest);
    out
}

/// Join the lines of a recipe that part a reference. The others are the business of the shell.
pub fn collapse_references(line: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if bu_bytes::find_byte(line, b'\n').is_none() {
        return line.into();
    }
    let mut out = Vec::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = bu_bytes::find_byte(rest, b'$') {
        let end = at + reference(&rest[at..]);
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(&collapse(&rest[at..end], false));
        rest = &rest[end..];
    }
    out.extend_from_slice(rest);
    out.into()
}

/// Drop what a `#` begins outside of references. A backslash in front of it keeps it, and
/// quotes other backslashes there.
pub fn without_comment(text: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    before(text, b"#")
}

/// What stands before the first of these bytes outside of references, where a backslash keeps one.
pub fn before<'a>(text: &'a [u8], stops: &[u8]) -> std::borrow::Cow<'a, [u8]> {
    if !text.iter().any(|byte| stops.contains(byte)) {
        return text.into();
    }
    let mut out = Vec::with_capacity(text.len());
    let mut from = 0;
    while let Some(at) = find_outside(&text[from..], |_, byte| stops.contains(&byte)) {
        let at = from + at;
        let slashes = slashes_before(&text[from..at], at - from);
        out.extend_from_slice(&text[from..at - slashes]);
        out.resize(out.len() + slashes / 2, b'\\');
        if slashes % 2 == 0 {
            return out.into();
        }
        out.push(text[at]);
        from = at + 1;
    }
    out.extend_from_slice(&text[from..]);
    out.into()
}

/// The directory of a name with its last slash, and the rest.
pub fn split_directory(name: &[u8]) -> (&[u8], &[u8]) {
    let at = bu_bytes::find_last_byte(name, b'/').map_or(0, |at| at + 1);
    name.split_at(at)
}

/// Drop `./` and the slashes behind it from the start of a name, if something is left.
pub fn without_dot(name: &[u8]) -> &[u8] {
    let mut name = name;
    while let Some(rest) = name.strip_prefix(b"./") {
        let rest = &rest[rest.iter().take_while(|&&byte| byte == b'/').count()..];
        if rest.is_empty() {
            break;
        }
        name = rest;
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backslashes_quote_a_percent_sign_and_one_another() {
        let pattern = Pattern::new(b"the\\%weird\\\\%pattern\\\\");
        assert_eq!(pattern.before, b"the%weird\\");
        assert_eq!(pattern.after.as_deref(), Some(&b"pattern\\\\"[..]));
        assert!(Pattern::new(b"a\\%b").is_plain());
    }

    #[test]
    fn a_comment_begins_outside_of_references_and_quotes() {
        for (text, left) in [
            (&b"a#b"[..], &b"a"[..]),
            (b"a\\#b", b"a#b"),
            (b"a\\\\#b", b"a\\"),
            (b"$(info a#b)c#d", b"$(info a#b)c"),
        ] {
            assert_eq!(&*without_comment(text), left);
        }
    }

    #[test]
    fn joined_lines_have_one_space() {
        assert_eq!(collapse(b"x \\\n   y  \\\n\tz", false), b"x y z");
        assert_eq!(collapse(b"x \\\n   y  \\\n\tz", true), b"x  y   z");
        assert_eq!(collapse(b"x\\\\\ny", false), b"x\\\\\ny");
        assert_eq!(&collapse_references(b"$$(a \\\n $(b \\\n c) \\\n d)")[..], b"$$(a \\\n $(b c) \\\n d)");
    }
}
