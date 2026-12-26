//! The command line: the notes to play, and the device to play them on.
use bu_bytes::ByteSlice;
use bu_opt::{Arg, Spec};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

pub const OPTIONS: [Spec; 14] = [
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
    Spec::short_only("version", 'v'),
    Spec::new("verbose", None, Arg::Flag),
    Spec::new("debug", None, Arg::Flag),
    Spec::new("device", Some('e'), Arg::Required),
    Spec::new("new", Some('n'), Arg::Flag),
    Spec::short_value("frequency", 'f'),
    Spec::short_value("length", 'l'),
    Spec::short_value("count", 'r'),
    Spec::short_value("pause", 'd'),
    Spec::short_value("last pause", 'D'),
    Spec::short_only("lines", 's'),
    Spec::short_only("characters", 'c'),
];

/// The most that a length, a pause, and a count may be.
const MOST: u32 = 300_000;
const HIGHEST: f64 = 20_000.0;

/// What of standard input a note follows, if any.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Copies {
    Nothing,
    Lines,
    Characters,
}

/// One tone, and how often it plays. The times are in milliseconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Note {
    pub hertz: u32,
    pub length: u32,
    pub count: u32,
    pub pause: u32,
    /// Whether the pause also follows the last tone.
    pub last_pause: bool,
    pub copies: Copies,
}

impl Default for Note {
    fn default() -> Self {
        Self {
            hertz: 440,
            length: 200,
            count: 1,
            pause: 100,
            last_pause: false,
            copies: Copies::Nothing,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct Line {
    pub notes: Vec<Note>,
    pub device: Option<OsString>,
    pub verbose: bool,
}

/// Why no note plays.
#[derive(Debug, Eq, PartialEq)]
pub enum Stop {
    Help,
    Version,
    /// Two devices.
    Twice,
    /// What is wrong with the command line.
    Usage(String),
}

/// The number that a text starts with, as scanf(3) reads it.
fn leading(text: &str) -> Option<f64> {
    let text = text.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    if let Some((value, _)) = bu_fmt::hex_prefix(text) {
        return Some(value);
    }
    let part = |b: &u8| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'-' | b'+');
    let most = text.bytes().take_while(part).count();
    (1..=most).rev().find_map(|n| text[..n].parse().ok())
}

/// A pitch in whole Hertz. One that rounds to 0 is the usual one, as in the original.
fn frequency(text: &str) -> Option<u32> {
    let value = leading(text).filter(|value| (0.0..=HIGHEST).contains(value))?;
    match value.round() as u32 {
        0 => Some(Note::default().hertz),
        hertz => Some(hertz),
    }
}

/// The whole number that a text starts with.
fn whole(text: &str) -> Option<u32> {
    let text = text.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let digits = text.strip_prefix('+').unwrap_or(text);
    let count = digits.bytes().take_while(u8::is_ascii_digit).count();
    let value = digits[..count].parse().ok()?;
    (value <= MOST).then_some(value)
}

fn value<T>(name: &str, value: &OsStr, read: fn(&str) -> Option<T>) -> Result<T, Stop> {
    let read = value.to_str().and_then(read);
    let shown = value.as_bytes().diagnostic();
    read.ok_or_else(|| Stop::Usage(format!("invalid {name} '{shown}'")))
}

/// Read the command line in its order: what comes first of the help, the
/// version, and an error counts.
pub fn parse(args: &[OsString]) -> Result<Line, Stop> {
    let (parsed, result) = bu_opt::getopt_partial(&OPTIONS, args);
    let (mut notes, mut device, mut verbose) = (vec![Note::default()], None, false);
    for option in &parsed.options {
        let text = option.value.unwrap_or_default();
        let last = notes.len() - 1;
        let note: &mut Note = &mut notes[last];
        match option.name {
            "help" => return Err(Stop::Help),
            "version" => return Err(Stop::Version),
            "device" if device.is_some() => return Err(Stop::Twice),
            "device" => device = Some(text.to_owned()),
            "frequency" => note.hertz = value(option.name, text, frequency)?,
            "length" => note.length = value(option.name, text, whole)?,
            "count" => note.count = value(option.name, text, whole)?,
            "pause" | "last pause" => {
                note.pause = value("pause", text, whole)?;
                note.last_pause = option.name == "last pause";
            }
            "lines" => note.copies = Copies::Lines,
            "characters" => note.copies = Copies::Characters,
            "new" => notes.push(Note::default()),
            _ => verbose = true,
        }
    }
    result.map_err(|e| Stop::Usage(e.as_bytes().diagnostic().to_string()))?;
    if let Some(operand) = parsed.operands.first() {
        let shown = operand.as_bytes().diagnostic();
        return Err(Stop::Usage(format!("extra operand '{shown}'")));
    }
    Ok(Line {
        notes,
        device,
        verbose,
    })
}
