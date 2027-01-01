//! A message as it is written: bytes, in the character set of the locale.
//!
//! The words of a translation are converted when the message is put together, and its parts go in as they
//! are. So a `Message` is no text in Rust's sense, and has no `Display`: `format!` and `eprintln!` do not
//! compile with one. `text!` joins messages, and `tell` writes one to standard error.
use crate::{charset::Charset, help::width};
use std::{
    borrow::Cow,
    error::Error,
    fmt::{self, Display, Write as _},
    io::{self, Write as _},
    ops::{Add, AddAssign, Deref, Range},
};

/// What a program says.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Message {
    bytes: Vec<u8>,
    /// Where the codes of a translation in a character set other than UTF-8 are. They came from a
    /// catalog, and everything else from the program or its input.
    codes: Vec<Range<usize>>,
}

/// What can stand in a message. Text and bytes stand as they are, and an `io::Error` says its reason in
/// the language of the user. `format_args!("{}", x)` makes a part of anything else.
pub trait Part {
    fn put(&self, out: &mut Message);

    /// It alone.
    fn message(&self) -> Message {
        let mut out = Message::default();
        self.put(&mut out);
        out
    }
}

impl Message {
    /// Start a line for what follows, unless nothing stands here yet.
    pub fn next_line(&mut self) {
        if !self.bytes.is_empty() {
            self.bytes.push(b'\n');
        }
    }

    /// Add words of a translation, whose characters `set` has.
    pub(crate) fn translated(&mut self, words: &str, set: &Charset) {
        if matches!(set, Charset::Utf8) || words.is_ascii() {
            return self.bytes.extend_from_slice(words.as_bytes());
        }
        for c in words.chars() {
            match set.code(c) {
                None => self.bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
                Some(code) => {
                    let start = self.bytes.len();
                    self.bytes.extend(code.into_iter().filter(|&b| b != 0));
                    self.coded(start..self.bytes.len());
                }
            }
        }
    }

    fn coded(&mut self, range: Range<usize>) {
        match self.codes.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            _ => self.codes.push(range),
        }
    }

    /// The same with `change` made to all but the codes of a translation: to what the program would
    /// write in English too.
    pub fn with_plain(&self, mut change: impl FnMut(&[u8], &mut Vec<u8>)) -> Self {
        let mut out = Self::default();
        let mut at = 0;
        for codes in &self.codes {
            change(&self.bytes[at..codes.start], &mut out.bytes);
            let start = out.bytes.len();
            out.bytes.extend_from_slice(&self.bytes[codes.clone()]);
            out.coded(start..out.bytes.len());
            at = codes.end;
        }
        change(&self.bytes[at..], &mut out.bytes);
        out
    }

    fn part(&self, range: Range<usize>) -> Self {
        let inside = |codes: &Range<usize>| {
            let (start, end) = (codes.start.max(range.start), codes.end.min(range.end));
            (start < end).then(|| start - range.start..end - range.start)
        };
        let codes = self.codes.iter().filter_map(inside).collect();
        Self { bytes: self.bytes[range].to_vec(), codes }
    }

    /// Without `start`, if it begins so.
    pub fn strip_prefix(&self, start: &str) -> Option<Self> {
        self.starts_with(start.as_bytes()).then(|| self.part(start.len()..self.len()))
    }

    /// It with `part` put in before byte `at`.
    pub fn with_part(&self, at: usize, part: impl Part) -> Self {
        self.part(0..at) + part + self.part(at..self.len())
    }

    /// Its lines, without their ends.
    pub fn lines(&self) -> impl Iterator<Item = Self> + '_ {
        let mut at = 0;
        std::iter::from_fn(move || {
            let rest = self.bytes.get(at..).filter(|rest| !rest.is_empty())?;
            let length = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
            let line = self.part(at..at + length);
            at += length + 1;
            Some(line)
        })
    }

    /// It as text, for what takes only that. Nothing if it is none, as where the character set of the
    /// locale is not UTF-8.
    pub fn text(&self) -> Option<&str> {
        std::str::from_utf8(&self.bytes).ok().filter(|_| self.codes.is_empty())
    }

    /// The columns that it takes on a terminal.
    pub fn columns(&self) -> usize {
        let mut count = 0;
        self.with_plain(|plain, _| count += width(&String::from_utf8_lossy(plain)));
        let words = self.codes.iter().filter_map(|codes| crate::decoded(&self.bytes[codes.clone()]));
        count + words.map(|words| width(&words)).sum::<usize>()
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// As a `String`, for a command that does not speak the user's language. In one that does, it
    /// would spoil what is no UTF-8.
    pub fn lossy(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }

    /// Write it to standard error.
    pub fn tell(&self) {
        let _ = bu_sys::messages().lock().write_all(&self.bytes);
    }
    /// The same with the end of the line, in one write.
    pub fn tell_line(self) {
        (self + "\n").tell();
    }
}

impl Deref for Message {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}
impl AsRef<[u8]> for Message {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}
impl fmt::Write for Message {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.bytes.extend_from_slice(text.as_bytes());
        Ok(())
    }
}
impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", String::from_utf8_lossy(&self.bytes))
    }
}
impl PartialEq<str> for Message {
    fn eq(&self, other: &str) -> bool {
        self.bytes == other.as_bytes()
    }
}
impl PartialEq<&str> for Message {
    fn eq(&self, other: &&str) -> bool {
        *self == **other
    }
}
impl PartialEq<String> for Message {
    fn eq(&self, other: &String) -> bool {
        *self == **other
    }
}
impl<P: Part> Add<P> for Message {
    type Output = Self;
    fn add(mut self, part: P) -> Self {
        part.put(&mut self);
        self
    }
}
impl<P: Part> AddAssign<P> for Message {
    fn add_assign(&mut self, part: P) {
        part.put(self);
    }
}

impl<T: Part + ?Sized> Part for &T {
    fn put(&self, out: &mut Message) {
        (**self).put(out);
    }
}
impl Part for Message {
    fn put(&self, out: &mut Message) {
        let start = out.bytes.len();
        out.bytes.extend_from_slice(&self.bytes);
        for codes in &self.codes {
            out.coded(start + codes.start..start + codes.end);
        }
    }
}
impl<T: Part + ?Sized> Part for std::rc::Rc<T> {
    fn put(&self, out: &mut Message) {
        (**self).put(out);
    }
}
impl<const N: usize> Part for [u8; N] {
    fn put(&self, out: &mut Message) {
        self[..].put(out);
    }
}
impl Part for [u8] {
    fn put(&self, out: &mut Message) {
        out.bytes.extend_from_slice(self);
    }
}
impl Part for io::Error {
    fn put(&self, out: &mut Message) {
        crate::reason(self).put(out);
    }
}

macro_rules! bytes {
    ($($type:ty),+) => {$(
        impl Part for $type {
            fn put(&self, out: &mut Message) {
                (**self).put(out);
            }
        }
        impl From<$type> for Message {
            fn from(text: $type) -> Self {
                text.message()
            }
        }
    )+};
}
bytes!(String, Vec<u8>, Cow<'_, str>, Cow<'_, [u8]>);

impl Part for str {
    fn put(&self, out: &mut Message) {
        out.bytes.extend_from_slice(self.as_bytes());
    }
}
impl From<&str> for Message {
    fn from(text: &str) -> Self {
        text.message()
    }
}

macro_rules! shown {
    ($($type:ty),+) => {$(
        impl Part for $type {
            fn put(&self, out: &mut Message) {
                let _ = write!(out, "{self}");
            }
        }
    )+};
}
shown!(char, u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize, f64, fmt::Arguments<'_>);
shown!(bu_bytes::DisplayBytes<'_>, std::path::Display<'_>, std::slice::EscapeAscii<'_>);
shown!(std::net::IpAddr, std::net::SocketAddr);

/// A message as an error. `reason` gives it back.
#[derive(Debug)]
pub(crate) struct Said(pub Message);
impl Display for Said {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(&self.0))
    }
}
impl Error for Said {}
impl From<Message> for Box<dyn Error + Send + Sync> {
    fn from(message: Message) -> Self {
        Box::new(Said(message))
    }
}
