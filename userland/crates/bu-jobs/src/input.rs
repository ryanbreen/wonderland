//! Lines of standard input for `read`, and the words in them.
use crate::change_modes;
use bu_bytes::ByteSlice;
use bu_glob::{Charset, Text, QUOTED, SPLIT};
use bu_sys::{
    handlers::time_limit::TimeLimit,
    screen::poll_input,
    set_terminal_attributes, shell as sys,
    terminal::{cc, lflag, TCSADRAIN},
    terminal_attributes, Termios,
};
use std::{
    fs::File,
    io,
    ops::Range,
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, MetadataExt},
    },
    time::{Duration, Instant},
};

type Bytes = Vec<u8>;

/// Why a read ended.
#[derive(Clone, Copy, PartialEq)]
pub enum End {
    Delimiter,
    File,
    /// There is no room for more.
    Full,
    Time,
    /// A signal came, and what was read until then is kept.
    Signal,
}

/// Read a command through a delimiter and report whether it was there. A command that
/// shares the descriptor gets the bytes after it. A signal ends the read if
/// `stops` says so. A file that does not wait for input does so from then on.
pub fn read_until(delimiter: u8, stops: impl Fn() -> bool) -> io::Result<(Bytes, bool)> {
    let mut line = Vec::new();
    loop {
        match read_on(&mut line, delimiter, usize::MAX, None, None, &stops) {
            Ok(End::Signal) => return Err(io::ErrorKind::Interrupted.into()),
            Ok(end) => return Ok((line, end == End::Delimiter)),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && sys::wait_again(0) => {}
            Err(error) => return Err(error),
        }
    }
}

/// What ends a wait for standard input at the deadline. Regular files need no
/// readiness wait. In particular, Breenix procfs omits POLLIN at EOF, and a
/// duplicate has its own file position.
pub fn time_limit(deadline: Option<Instant>) -> io::Result<Option<TimeLimit>> {
    let Some(deadline) = deadline else {
        return Ok(None);
    };
    let input = std::fs::File::from(sys::duplicate_owned(io::stdin().as_fd())?);
    if input.metadata().is_ok_and(|m| m.is_file()) {
        return Ok(None);
    }
    TimeLimit::new(io::stdin().as_fd(), deadline).map(Some)
}

/// `read_until` with a limit in bytes and one in time, for which `limit` is
/// that of `time_limit`. What comes after the deadline stays for the next
/// reader.
pub fn read_part(
    delimiter: u8,
    most: usize,
    deadline: Option<Instant>,
    limit: Option<&TimeLimit>,
    stops: impl Fn() -> bool,
) -> io::Result<(Bytes, End)> {
    let mut line = Vec::new();
    let end = read_on(&mut line, delimiter, most, deadline, limit, &stops)?;
    Ok((line, end))
}

/// The same for a line that has a start.
fn read_on(
    line: &mut Bytes,
    delimiter: u8,
    most: usize,
    deadline: Option<Instant>,
    limit: Option<&TimeLimit>,
    stops: &dyn Fn() -> bool,
) -> io::Result<End> {
    let seekable = sys::seek_back(0, 0).is_ok();
    let stops = || stops() || limit.is_some_and(TimeLimit::interrupted);
    while line.len() < most {
        let mut buffer = [0; 512];
        let want = if seekable { buffer.len() } else { 1 };
        let want = want.min(most - line.len());
        let part = &mut buffer[..want];
        let read = if let Some(limit) = limit {
            if limit.interrupted() {
                return Ok(End::Signal);
            }
            let Some(left) = limit.left() else {
                return Ok(End::Time);
            };
            // A trap interrupts a wait, but must not split a ready line.
            let pending = stops();
            let wait = if pending { Duration::ZERO } else { left };
            match poll_input(Some(io::stdin().as_fd()), wait) {
                // The wait can end late, with input that came after the time.
                Ok(true) if limit.left().is_some() => limit.read(part),
                Ok(false) if pending => return Ok(End::Signal),
                Ok(_) => continue,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => Err(error),
            }
        } else if deadline.is_some_and(|end| Instant::now() >= end) {
            return Ok(End::Time);
        } else {
            sys::read(0, part)
        };
        let count = match read {
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                if stops() {
                    return Ok(End::Signal);
                }
                continue;
            }
            Err(error) => return Err(error),
        };
        if count == 0 {
            return Ok(End::File);
        }
        let end = buffer[..count].iter().position(|&b| b == delimiter);
        if let Some(end) = end {
            line.extend(&buffer[..=end]);
            if end + 1 < count {
                sys::seek_back(0, count - end - 1)?;
            }
            return Ok(End::Delimiter);
        }
        line.extend(&buffer[..count]);
    }
    Ok(End::Full)
}

/// What `read` was asked for.
pub struct Reading {
    pub raw: bool,
    /// Whether a backslash keeps a delimiter that is no newline.
    pub keeps: bool,
    pub delimiter: u8,
    /// Read on after a delimiter, as `-N` asks.
    pub exact: bool,
    /// The most characters to read.
    pub count: Option<usize>,
    /// When to give up.
    pub deadline: Option<Instant>,
}

/// What was read so far.
#[derive(Default)]
pub struct Got {
    pub line: Bytes,
    /// Which of its bytes a backslash protects.
    pub escaped: Vec<bool>,
    /// Whether a backslash waits for its byte.
    backslash: bool,
}

impl Reading {
    /// How many more characters there is room for. One that has only begun
    /// still needs a byte.
    pub fn missing(&self, charset: Charset, line: &[u8]) -> usize {
        let Some(count) = self.count else {
            return usize::MAX;
        };
        let last = line.utf8_chunks().last().map_or(&[][..], |c| c.invalid());
        let begun = std::str::from_utf8(last).is_err_and(|e| e.error_len().is_none());
        let begun = if begun && charset == Charset::Utf8 {
            last.len()
        } else {
            0
        };
        count.saturating_sub(charset.units(&line[..line.len() - begun]).count())
    }

    /// Add input to a line, and say whether the line goes on after it.
    pub fn take(
        &self,
        text: Bytes,
        end: End,
        line: &mut Bytes,
        escaped: &mut Vec<bool>,
        backslash: &mut bool,
    ) -> bool {
        // A variable cannot hold a NUL, and it does not count.
        for b in text.into_iter().filter(|&b| b != 0) {
            if std::mem::take(backslash) {
                // A newline after a backslash is not part of the line.
                if b != b'\n' {
                    line.push(b);
                    escaped.push(true);
                }
            } else if !self.raw && b == b'\\' {
                *backslash = true;
            } else {
                line.push(b);
                escaped.push(false);
            }
        }
        if end != End::Delimiter || self.exact {
            return end == End::Delimiter;
        }
        // A delimiter of its own is text there, unlike a newline.
        let goes_on = std::mem::take(backslash);
        if goes_on && self.keeps && self.delimiter != b'\n' {
            line.extend(Some(self.delimiter).filter(|&b| b != 0));
            escaped.resize(line.len(), true);
        }
        goes_on
    }

    /// The part of an edited line that was asked for. A paste can put a
    /// delimiter in the line, and more characters than there is room for,
    /// where a backslash is none of them.
    pub fn cut(&self, mut text: Bytes, charset: Charset, most: usize) -> Bytes {
        let (mut len, mut count, mut backslash) = (0, 0, false);
        for unit in charset.units(&text) {
            let own = &text[len..len + unit.width()];
            if count == most || !self.exact && !backslash && own == [self.delimiter] {
                break;
            }
            let hides = !self.raw && !backslash && own == b"\\";
            count += usize::from(!hides && !(backslash && own == b"\n"));
            backslash = hides;
            len += own.len();
        }
        text.truncate(len);
        text
    }

    /// Read on after what `got` has, and say why it ends.
    /// `stops` says whether a signal ends it, and `more` runs before another line.
    pub fn line(
        &self,
        got: &mut Got,
        charset: Charset,
        stops: impl Fn() -> bool,
        more: impl Fn(),
    ) -> io::Result<End> {
        // One limit for all of it, since the end of each takes some time.
        let limit = time_limit(self.deadline)?;
        let Got {
            line,
            escaped,
            backslash,
        } = got;
        loop {
            let most = self.missing(charset, line);
            if most == 0 {
                return Ok(End::Full);
            }
            let (mut text, end) =
                read_part(self.delimiter, most, self.deadline, limit.as_ref(), &stops)?;
            if end == End::Delimiter && !self.exact {
                text.pop();
            }
            // A count goes on after any newline, and only a backslash before one
            // asks for more.
            let newline = self.exact && text.ends_with(b"\n");
            let continued = self.take(text, end, line, escaped, backslash);
            let asks = continued && !(newline && line.ends_with(b"\n"));
            if end != End::Full && !continued {
                return Ok(end);
            }
            if asks {
                more();
            }
        }
    }
}

/// A time in seconds, with or without a fraction.
pub fn seconds(text: &[u8]) -> Option<Duration> {
    let text = std::str::from_utf8(text).ok()?;
    let digits = text.strip_prefix('+').unwrap_or(text);
    let known = digits.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let time = digits.parse().ok().filter(|_| known)?;
    Duration::try_from_secs_f64(time).ok()
}

/// Whether standard input is a terminal, which only a character device can be.
/// One that does not report its modes could show what is typed, whatever the
/// error is, so that is an error here too, except for `/dev/null`.
pub fn terminal_input() -> io::Result<bool> {
    let input = io::stdin();
    let file = File::from(input.as_fd().try_clone_to_owned()?);
    let own = file.metadata()?;
    if !own.file_type().is_char_device() {
        return Ok(false);
    }
    let modes = terminal_attributes(input.as_fd()).map(|_| true);
    modes.or_else(|error| {
        let null = std::fs::metadata("/dev/null").is_ok_and(|null| null.rdev() == own.rdev());
        if null {
            Ok(false)
        } else {
            Err(error)
        }
    })
}

/// The number in an operand, after white space and before blanks.
pub fn number(text: &[u8]) -> Option<i64> {
    let space = |c: char| c.is_ascii_whitespace() || c == '\x0b';
    let text = std::str::from_utf8(text).ok()?;
    let text = text.trim_start_matches(space).trim_end_matches([' ', '\t']);
    let digits = text.strip_prefix('+').unwrap_or(text);
    digits.parse().ok().filter(|_| !digits.starts_with('+'))
}

/// The terminal while the editor has it. The old modes come back with the
/// end of this value.
pub struct Raw(Termios);

impl Raw {
    /// Turn some of the local modes off.
    pub fn new(normal: Termios, off: u32) -> io::Result<Self> {
        let mut modes = normal;
        modes.c_lflag &= !off;
        // A carriage return still becomes a newline. Typed ahead, it can be
        // for a command that reads lines.
        if off & lflag::ICANON != 0 {
            (modes.c_cc[cc::VMIN], modes.c_cc[cc::VTIME]) = (1, 0);
        }
        set_terminal_attributes(io::stdin().as_fd(), TCSADRAIN, &modes)?;
        Ok(Self(normal))
    }

    /// The same from the modes of now. tcsetattr(3) succeeds if it can make
    /// any one of its changes, so look at the result.
    pub fn checked(off: u32) -> io::Result<Self> {
        let modes = || terminal_attributes(io::stdin().as_fd());
        let raw = Self::new(modes()?, off)?;
        if modes()?.c_lflag & off != 0 {
            return Err(io::Error::other("the terminal kept its modes"));
        }
        Ok(raw)
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        // If the terminal is gone, the next read says so.
        let _ = change_modes(io::stdin().as_fd(), &self.0);
    }
}

/// The characters of `IFS`.
pub struct Separators {
    blank: Bytes,
    other: Vec<Bytes>,
    /// Whether each byte can start a separator.
    starts: [bool; 256],
    charset: Charset,
    /// Whether escaped bytes after the last separator of a line leave with it, as in dash.
    pub drops_escaped: bool,
}

impl Separators {
    pub fn new(ifs: Option<&[u8]>, charset: impl Fn() -> Charset) -> Self {
        let ifs = ifs.unwrap_or(b" \t\n");
        let charset = if ifs.is_ascii() {
            Charset::Bytes
        } else {
            charset()
        };
        let mut own = Self {
            blank: Vec::new(),
            other: Vec::new(),
            starts: [false; 256],
            charset,
            drops_escaped: false,
        };
        for (start, unit) in charset.unit_indices(ifs) {
            let text = &ifs[start..start + unit.width()];
            own.starts[usize::from(text[0])] = true;
            match text {
                [b @ (b' ' | b'\t' | b'\n')] => own.blank.push(*b),
                _ => own.other.push(text.to_vec()),
            }
        }
        own
    }
    pub fn is_blank(&self, text: &Text, i: usize) -> bool {
        text.flags.get(i) == Some(&SPLIT) && self.blank.contains(&text.bytes[i])
    }
    /// The length of the separator here that is not white space.
    pub fn other(&self, text: &Text, i: usize) -> Option<usize> {
        // Quoted bytes cannot complete a separator.
        let found = self.other.iter().find(|s| {
            let flags = text.flags[i..].iter().take(s.len());
            text.bytes[i..].starts_with(s) && flags.into_iter().all(|&f| f == SPLIT)
        })?;
        // A lone byte in IFS does not match inside a character.
        let whole =
            text.bytes[i].is_ascii() || self.charset == Charset::Bytes || text.bytes.is_boundary(i);
        whole.then_some(found.len())
    }

    pub fn split(&self, text: &Text, mut field: impl FnMut(Range<usize>)) {
        let skip = |mut i| {
            while self.is_blank(text, i) {
                i += 1;
            }
            i
        };
        let len = text.bytes.len();
        let mut i = skip(0);
        while i < len {
            let start = i;
            let ends = |i| self.is_blank(text, i) || self.other(text, i).is_some();
            while i < len && !(self.starts[usize::from(text.bytes[i])] && ends(i)) {
                i += 1;
            }
            field(start..i);
            i = skip(i);
            if let Some(width) = self.other(text, i) {
                i = skip(i + width);
            }
        }
    }

    /// Split a line for `read` into at most `count` fields. The last one
    /// keeps the separators inside it. `escaped` marks literal bytes.
    pub fn split_line(&self, line: &[u8], escaped: &[bool], count: usize) -> Vec<Bytes> {
        let flags = escaped.iter().map(|&e| if e { QUOTED } else { SPLIT });
        let text = Text {
            bytes: line.to_vec(),
            flags: flags.collect(),
        };
        let len = line.len();
        let skip = |mut i| {
            while self.is_blank(&text, i) {
                i += 1;
            }
            i
        };
        let mut fields = Vec::new();
        let mut i = skip(0);
        while i < len && fields.len() + 1 < count {
            let start = i;
            while i < len && !self.is_blank(&text, i) && self.other(&text, i).is_none() {
                i += 1;
            }
            fields.push(line[start..i].to_vec());
            i = skip(i);
            if let Some(width) = self.other(&text, i) {
                i = skip(i + width);
            }
        }
        if i < len && self.drops_escaped {
            fields.push(line[i..self.end_of_last(&text, i)].to_vec());
        } else if i < len {
            let mut end = len;
            while end > i && self.is_blank(&text, end - 1) {
                end -= 1;
            }
            // One field with a final separator drops it, as splitting does.
            let mut rest = Vec::new();
            self.split(&text.range(i..end), |range| rest.push(range));
            if let [only] = &rest[..] {
                end = i + only.len();
            }
            fields.push(line[i..end].to_vec());
        }
        fields
    }
}

impl Separators {
    /// Where the last field of a line ends in dash. It loses the one separator after its only
    /// word, or the white space at its end, with all escaped bytes that follow.
    fn end_of_last(&self, text: &Text, start: usize) -> usize {
        let len = text.bytes.len();
        // Where these begin, if they are at the end. `closed` says that no other separator
        // can be part of the only one.
        let (mut only, mut blanks) = (None, None);
        let (mut many, mut closed) = (false, false);
        let mut i = start;
        while i < len {
            let mut width = 1;
            if text.flags[i] != SPLIT {
                closed = true;
            } else if self.is_blank(text, i) {
                blanks = blanks.or(Some(i));
                if only.is_none() {
                    (only, closed) = (Some(i), false);
                }
            } else if let Some(other) = self.other(text, i) {
                width = other;
                blanks = None;
                many |= only.is_some() && closed;
                only = only.or(Some(i));
                closed = true;
            } else {
                blanks = None;
                many |= only.is_some();
            }
            i += width;
        }
        only.filter(|_| !many).or(blanks).unwrap_or(len)
    }
}

/// The options and the names of `read`.
pub struct Asked<'a> {
    pub reading: Reading,
    pub array: Option<&'a [u8]>,
    /// Text to start editing with.
    pub first: Option<&'a [u8]>,
    pub edits: bool,
    pub silent: bool,
    pub prompt: Option<&'a [u8]>,
    pub time: Option<Duration>,
    pub from: Option<&'a str>,
    pub names: &'a [Bytes],
}

/// Why the arguments of `read` make no sense.
pub enum Wrong<'a> {
    Option(u8),
    /// An option without its argument.
    Lacks(u8),
    About(&'a [u8], &'static str),
}

/// Read the arguments after `read`. A shell knows only these letters, and `keeps` is that of
/// `Reading`.
pub fn read_options<'a>(
    args: &'a [Bytes],
    letters: &[u8],
    keeps: bool,
) -> Result<Asked<'a>, Wrong<'a>> {
    let mut own = Asked {
        reading: Reading {
            raw: false,
            keeps,
            exact: false,
            delimiter: b'\n',
            count: None,
            deadline: None,
        },
        array: None,
        first: None,
        edits: false,
        silent: false,
        prompt: None,
        time: None,
        from: None,
        names: args,
    };
    while let Some(mut group) = own.names.first().and_then(|w| w.strip_prefix(b"-")) {
        if group.is_empty() {
            break;
        }
        own.names = &own.names[1..];
        if group == b"-" {
            break;
        }
        while let Some((&letter, rest)) = group.split_first() {
            group = rest;
            if !letters.contains(&letter) {
                return Err(Wrong::Option(letter));
            }
            match letter {
                b'r' => own.reading.raw = true,
                b's' => own.silent = true,
                b'e' => own.edits = true,
                _ => {
                    let value = if !rest.is_empty() {
                        std::mem::take(&mut group)
                    } else if let Some((value, after)) = own.names.split_first() {
                        own.names = after;
                        &value[..]
                    } else {
                        return Err(Wrong::Lacks(letter));
                    };
                    own.set(letter, value)?;
                }
            }
        }
    }
    Ok(own)
}

impl<'a> Asked<'a> {
    fn set(&mut self, letter: u8, value: &'a [u8]) -> Result<(), Wrong<'a>> {
        let wrong = |valid, reason| match valid {
            true => Ok(()),
            false => Err(Wrong::About(value, reason)),
        };
        match letter {
            b'd' => self.reading.delimiter = value.first().copied().unwrap_or(0),
            b'a' => self.array = Some(value),
            b'i' => self.first = Some(value),
            b'p' => self.prompt = Some(value),
            b'n' | b'N' => {
                self.reading.exact = letter == b'N';
                self.reading.count = number(value).and_then(|n| n.try_into().ok());
                return wrong(self.reading.count.is_some(), "invalid number");
            }
            b't' => {
                self.time = seconds(value);
                return wrong(self.time.is_some(), "invalid timeout specification");
            }
            _ => {
                let number = std::str::from_utf8(value).ok();
                self.from = number.filter(|n| n.parse::<i32>().is_ok_and(|n| n >= 0));
                let reason = "invalid file descriptor specification";
                return wrong(self.from.is_some(), reason);
            }
        }
        Ok(())
    }
}
