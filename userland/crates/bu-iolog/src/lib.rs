//! The session logs of sudo(8): what a command read and wrote, and when. The
//! format is that of sudoers(5) and sudoreplay(8), as the logs of the original
//! show it. A log is a directory of these files:
//!
//! - `log` has three lines: the time, the caller, the target, the terminal, and
//!   its size; the directory; and the command.
//! - `log.json` has the same and more, one member to a line.
//! - `timing` has one line for each event: its kind, the seconds since the event
//!   before, and how many bytes there are, or what else there is to say.
//! - `stdin`, `stdout`, `stderr`, `ttyin`, and `ttyout` have the bytes.
//!
//! The last six are in the format of gzip(1), unless the policy says otherwise.
//! `log` and `log.json` never are.
#![forbid(unsafe_code)]
mod info;
mod json;
mod place;
mod read;
mod tape;

pub use info::Info;
pub use place::{Names, Place};
pub use read::{directory, sessions, Reader};
pub use tape::{Manner, Tape};

use std::time::Duration;

/// The streams of a command, numbered as in `timing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdin,
    Stdout,
    Stderr,
    TtyIn,
    TtyOut,
}
impl Stream {
    pub const ALL: [Self; 5] = [
        Self::Stdin,
        Self::Stdout,
        Self::Stderr,
        Self::TtyIn,
        Self::TtyOut,
    ];
    /// The name of its file.
    pub fn name(self) -> &'static str {
        ["stdin", "stdout", "stderr", "ttyin", "ttyout"][self as usize]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// So many bytes of a stream.
    Data(Stream, usize),
    /// The terminal's lines and columns from now on.
    Size(u16, u16),
    /// The command was stopped, or went on: the signal without its `SIG`.
    Signal(String),
}

/// A line of `timing`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The time since the entry before, or since the start.
    pub after: Duration,
    pub event: Event,
}
impl Entry {
    /// Read a line without its line break.
    pub fn parse(line: &[u8]) -> Option<Self> {
        let line = std::str::from_utf8(line).ok()?;
        let mut words = line.split(' ').filter(|word| !word.is_empty());
        let kind = words.next()?;
        let after = seconds(words.next()?)?;
        let first = words.next()?;
        let second = words.next();
        if words.next().is_some() {
            return None;
        }
        let event = match (kind, second) {
            ("5", Some(columns)) => Event::Size(number(first)?, number(columns)?),
            ("7", None) if first.bytes().all(|b| b.is_ascii_alphanumeric()) => {
                Event::Signal(first.into())
            }
            ("0" | "1" | "2" | "3" | "4", None) => {
                Event::Data(Stream::ALL[kind.parse::<usize>().ok()?], number(first)?)
            }
            _ => return None,
        };
        Some(Self { after, event })
    }
    /// The line, with its line break.
    pub fn line(&self) -> String {
        let after = format!(
            "{}.{:09}",
            self.after.as_secs(),
            self.after.subsec_nanos()
        );
        match &self.event {
            Event::Data(stream, count) => format!("{} {after} {count}\n", *stream as usize),
            Event::Size(lines, columns) => format!("5 {after} {lines} {columns}\n"),
            Event::Signal(name) => format!("7 {after} {name}\n"),
        }
    }
}

fn number<T: std::str::FromStr>(text: &str) -> Option<T> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    text.parse().ok().filter(|_| digits)
}
/// Seconds with an optional decimal fraction, whose digits below a nanosecond do
/// not count.
pub fn seconds(text: &str) -> Option<Duration> {
    let (whole, part) = text.split_once('.').unwrap_or((text, "0"));
    let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let nanos = format!("{:0<9}", part).get(..9)?.parse().ok();
    Some(Duration::new(number(whole)?, nanos.filter(|_| digits)?))
}

/// A word on one line of a record. Control characters become `#` and three octal
/// digits. A word with a space gets quotes, so that it cannot look like two, or
/// like the next field.
pub fn word(text: &[u8]) -> Vec<u8> {
    let quoted = text.contains(&b' ');
    let mut out = Vec::new();
    out.extend(quoted.then_some(b'\''));
    for &byte in text {
        if byte.is_ascii_control() {
            out.extend(format!("#{byte:03o}").bytes());
            continue;
        }
        if matches!(byte, b'\'' | b'\\') {
            out.push(b'\\');
        }
        out.push(byte);
    }
    out.extend(quoted.then_some(b'\''));
    out
}

#[test]
fn timing_lines() {
    let good = [
        ("4 0.1 3", "4 0.100000000 3\n"),
        ("0 12.0000000019 65536", "0 12.000000001 65536\n"),
        ("5 1 30 90", "5 1.000000000 30 90\n"),
        ("7  0.5  TSTP", "7 0.500000000 TSTP\n"),
    ];
    for (text, line) in good {
        assert_eq!(Entry::parse(text.as_bytes()).unwrap().line(), line);
    }
    for bad in [
        "", "4 0.1", "4 a 3", "9 0.1 3", "6 0.1 TSTP", "4 .1 3", "4 -1 1", "4 1. 1", "4 0,1 1",
        "4 1e-1 1", "4 0.1 1 z", "4 0.1 +1", "5 0.1 x y", "5 0.1 3", "7 0.1 a/b", "4 0.\u{e9} 1",
    ] {
        assert_eq!(Entry::parse(bad.as_bytes()), None, "{bad}");
    }
}
