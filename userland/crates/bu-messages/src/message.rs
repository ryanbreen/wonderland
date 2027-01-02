//! A message as it is written: bytes, in the character set of the locale.
//!
//! The words of a translation are converted when the message is put together, and its parts go in as they
//! are. What can hold anything is no part, and has to be escaped first. So a `Message` is no text in Rust's
//! sense, and has no `Display`: `format!` and `eprintln!` do not compile with one. `text!` joins messages,
//! and `tell` writes one to standard error.
use crate::{
    charset::Charset,
    help::width,
    template::Form,
};
use std::{
    borrow::Cow,
    error::Error,
    fmt::{self, Display},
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

/// What can stand in a message: a number, another message, an `io::Error`, which says its reason in the
/// language of the user, and words of the program itself. Text from elsewhere is none.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is no part of a message",
    label = "may hold anything, such as a control character",
    note = "a name or a value goes through `bu_quote::marked` or `bu_quote::diagnostic`, a path too, and an error stands as itself",
    note = "a `char` is one only by its number, as `u32::from(c)` for %c, and a new line is the text \"\\n\"",
    note = "where the original writes the bytes as they are, write `raw(..)`, and the reason beside it: docs/translations.md"
)]
pub trait Part {
    /// Write it as the template asks. `tr!` and its like call this.
    fn put(&self, out: &mut Message, form: Form);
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
        part.put(&mut self, Form::TEXT);
        self
    }
}
impl<P: Part> AddAssign<P> for Message {
    fn add_assign(&mut self, part: P) {
        part.put(self, Form::TEXT);
    }
}

impl<T: Part + ?Sized> Part for &T {
    fn put(&self, out: &mut Message, form: Form) {
        (**self).put(out, form);
    }
}
impl<T: Part + ?Sized> Part for std::rc::Rc<T> {
    fn put(&self, out: &mut Message, form: Form) {
        (**self).put(out, form);
    }
}
impl Part for Message {
    fn put(&self, out: &mut Message, form: Form) {
        let gap = match form.width {
            0 => 0,
            width => width.saturating_sub(self.columns()),
        };
        let spaces = std::iter::repeat_n(b' ', gap);
        if !form.is_left {
            out.bytes.extend(spaces.clone());
        }
        let start = out.bytes.len();
        out.bytes.extend_from_slice(&self.bytes);
        for codes in &self.codes {
            out.coded(start + codes.start..start + codes.end);
        }
        if form.is_left {
            out.bytes.extend(spaces);
        }
    }
}
/// Words of the program itself. Text from elsewhere does not live as long.
impl Part for &'static str {
    fn put(&self, out: &mut Message, form: Form) {
        // The program wrote them.
        raw(self).put(out, form);
    }
}
impl Part for io::Error {
    fn put(&self, out: &mut Message, form: Form) {
        crate::reason(self).put(out, form);
    }
}

macro_rules! numbers {
    ($($type:ty, $unsigned:ty);+) => {$(
        impl Part for $type {
            fn put(&self, out: &mut Message, form: Form) {
                let text = form.number(*self as i128, (*self as $unsigned).into());
                // A number.
                raw(text).put(out, form);
            }
        }
    )+};
}
numbers!(u8, u8; u16, u16; u32, u32; u64, u64; i8, u8; i16, u16; i32, u32; i64, u64);
impl Part for usize {
    fn put(&self, out: &mut Message, form: Form) {
        (*self as u64).put(out, form);
    }
}
impl Part for isize {
    fn put(&self, out: &mut Message, form: Form) {
        (*self as i64).put(out, form);
    }
}
impl Part for f64 {
    fn put(&self, out: &mut Message, form: Form) {
        // A number.
        raw(form.fraction(*self)).put(out, form);
    }
}

macro_rules! shown {
    ($($type:ty),+) => {$(
        impl Part for $type {
            fn put(&self, out: &mut Message, form: Form) {
                // Numbers and their marks, or escaped.
                raw(self.to_string()).put(out, form);
            }
        }
    )+};
}
shown!(std::net::IpAddr, std::net::SocketAddr, std::slice::EscapeAscii<'_>);

/// Bytes as they are, as a part of a message. What can name a file, or comes from a server or a file, goes
/// through `bu_quote::marked` or `bu_quote::diagnostic` instead, because a control character in it would reach the
/// terminal. This is for the places where the original writes the bytes as they are, and the reason stands beside each.
pub fn raw(bytes: impl AsRef<[u8]>) -> Message {
    Message { bytes: bytes.as_ref().to_vec(), codes: Vec::new() }
}

impl From<&'static str> for Message {
    fn from(text: &'static str) -> Self {
        // Words of the program itself.
        raw(text)
    }
}

/// What a command can say as a whole. Text that it put together itself is fine here, for the many that speak
/// English, and is no [`Part`] of a message.
pub trait Say {
    fn said(&self) -> Message;
}
impl<T: Say + ?Sized> Say for &T {
    fn said(&self) -> Message {
        (**self).said()
    }
}
impl Say for Message {
    fn said(&self) -> Message {
        self.clone()
    }
}
impl Say for io::Error {
    fn said(&self) -> Message {
        crate::reason(self)
    }
}
macro_rules! say {
    ($($type:ty),+) => {$(
        impl Say for $type {
            fn said(&self) -> Message {
                // The English text of a whole message.
                raw(self.to_string())
            }
        }
    )+};
}
say!(str, String, Cow<'_, str>, fmt::Arguments<'_>, bu_bytes::DisplayBytes<'_>);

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
