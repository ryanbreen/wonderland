//! The command line, and the samples of a note.
use bu_bytes::ByteSlice;
use bu_opt::{Arg, Spec};
use std::{
    f64::consts::TAU,
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    str::FromStr,
};

pub const OPTIONS: [Spec; 7] = [
    Spec::new("pitch", Some('p'), Arg::Required),
    Spec::new("length", Some('l'), Arg::Required),
    Spec::new("loudness", Some('L'), Arg::Required),
    Spec::new("new", Some('n'), Arg::Flag),
    Spec::new("time", Some('t'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

/// Frames a second, and the bytes of one.
const RATE: f64 = 48_000.0;
pub const FRAME: usize = 4;
/// Without a rise and a fall, a note starts and ends with a click.
const RISE: f64 = 0.005;

/// C major pentatonic: C4, E4, G4, A4, C5, E5, and G5, with their lengths. Each fades
/// like a bell's.
const SCALE: [(f64, u32); 7] = [
    (261.63, 280),
    (329.63, 280),
    (392.0, 280),
    (440.0, 280),
    (523.25, 280),
    (659.25, 280),
    (783.99, 600),
];
const FADE: f64 = 0.06;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub hertz: f64,
    pub milliseconds: u32,
    pub percent: f64,
    /// How long it takes to fall silent, in seconds.
    pub fall: f64,
}

impl Default for Note {
    fn default() -> Self {
        Self {
            hertz: 440.0,
            milliseconds: 1000,
            percent: 25.0,
            fall: RISE,
        }
    }
}

impl Note {
    /// One sample for each frame, which has it on the left and on the right.
    pub fn frames(self) -> impl Iterator<Item = i16> {
        let count = u64::from(self.milliseconds) * RATE as u64 / 1000;
        let peak = f64::from(i16::MAX) * self.percent / 100.0;
        (0..count).map(move |at| {
            let since = at as f64 / RATE;
            let until = (count - at) as f64 / RATE;
            let shape = (since / RISE).min(until / self.fall).min(1.0);
            let wave = (at as f64 * self.hertz / RATE).fract() * TAU;
            (wave.sin() * shape * peak).round() as i16
        })
    }
}

#[derive(Debug, PartialEq)]
pub struct Line {
    pub notes: Vec<Note>,
    pub time: bool,
}

/// Why nothing plays.
#[derive(Debug, PartialEq)]
pub enum Stop {
    Help,
    Version,
    Usage(String),
}

fn number<T: FromStr + PartialOrd>(
    name: &str,
    value: Option<&OsStr>,
    least: T,
    most: T,
) -> Result<T, Stop> {
    let value = value.unwrap_or_default();
    let read = value.to_str().and_then(|text| text.parse().ok());
    read.filter(|n| (least..=most).contains(n)).ok_or_else(|| {
        let shown = value.as_bytes().diagnostic();
        Stop::Usage(format!("invalid {name} '{shown}'"))
    })
}

pub fn parse(args: &[OsString]) -> Result<Line, Stop> {
    let (parsed, result) = bu_opt::getopt_partial(&OPTIONS, args);
    let (mut notes, mut note, mut time) = (Vec::new(), Note::default(), false);
    let (mut pitched, mut length) = (false, None);
    for option in &parsed.options {
        match option.name {
            "help" => return Err(Stop::Help),
            "version" => return Err(Stop::Version),
            "pitch" => {
                note.hertz = number("pitch", option.value, 1.0, 20_000.0)?;
                pitched = true;
            }
            "length" => {
                note.milliseconds = number("length", option.value, 0, u32::MAX)?;
                length = Some(note.milliseconds);
            }
            "loudness" => note.percent = number("loudness", option.value, 0.0, 100.0)?,
            "new" => notes.push(note),
            _ => time = true,
        }
    }
    result.map_err(|e| Stop::Usage(e.as_bytes().diagnostic().to_string()))?;
    if let Some(operand) = parsed.operands.first() {
        let shown = operand.as_bytes().diagnostic();
        return Err(Stop::Usage(format!("extra operand '{shown}'")));
    }
    if pitched {
        notes.push(note);
    } else if !notes.is_empty() {
        return Err(Stop::Usage("--new needs a --pitch".into()));
    } else {
        notes.extend(SCALE.map(|(hertz, usual)| Note {
            hertz,
            milliseconds: length.unwrap_or(usual),
            fall: FADE,
            ..note
        }));
    }
    Ok(Line { notes, time })
}
