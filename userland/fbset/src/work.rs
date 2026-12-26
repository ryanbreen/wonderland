//! The command line, and what it changes in the settings.
use bu_sys::console::frame::{Color, Settings, DOUBLE, INTERLACED};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

/// The flags of `sync`, by the names that the options, fb.modes, and the
/// report give them.
pub const SYNC: [(&str, u32); 6] = [
    ("hsync", 1),
    ("vsync", 2),
    ("csync", 8),
    ("gsync", 0x20),
    ("extsync", 4),
    ("bcast", 0x10),
];
/// All of those. The others are the driver's own.
pub const NAMED_SYNC: u32 = 0x3f;

const GEOMETRY: [&str; 5] = ["-xres", "-yres", "-vxres", "-vyres", "-depth"];
const TIMINGS: [&str; 7] = [
    "-pixclock",
    "-left",
    "-right",
    "-upper",
    "-lower",
    "-hslen",
    "-vslen",
];

/// One change that the command line asks for. A word that may be wrong is
/// looked at only once the device is open, as in the original.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Change {
    Geometry(usize, u32),
    Timing(usize, u32),
    Sync(u32, OsString),
    CustomSync(u32),
    Scan(u32, OsString),
    Accel(OsString),
    Grayscale(OsString),
    Nonstd(u32),
    Colors(OsString),
    Match,
    Move(OsString),
    Step(u32),
}

/// What the command line asks for.
#[derive(Debug, Default)]
pub struct Work {
    pub show: bool,
    pub info: bool,
    pub verbose: bool,
    pub xfree: bool,
    pub test: bool,
    pub all: bool,
    pub device: Option<OsString>,
    pub database: Option<OsString>,
    pub mode: Option<OsString>,
    pub changes: Vec<Change>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Stop {
    Help,
    Version,
}

/// The number at the start of `text`, as strtoul(3) reads it with base 0, cut
/// to 32 bits, and what follows it.
pub fn number(text: &[u8]) -> (u32, &[u8]) {
    let blank = |b: &u8| matches!(b, b' ' | b'\t'..=b'\r');
    let start = text.iter().take_while(|b| blank(b)).count();
    let (minus, unsigned) = match &text[start..] {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        rest => (false, rest),
    };
    let (base, digits) = match unsigned {
        [b'0', b'x' | b'X', d, ..] if d.is_ascii_hexdigit() => (16, &unsigned[2..]),
        [b'0', ..] => (8, unsigned),
        _ => (10, unsigned),
    };
    let digit = |b: &u8| char::from(*b).to_digit(base);
    let count = digits.iter().take_while(|b| digit(b).is_some()).count();
    if count == 0 {
        return (0, text);
    }
    let value = digits[..count].iter().filter_map(digit);
    let value = value.fold(Some(0u64), |n, d| {
        n?.checked_mul(base.into())?.checked_add(d.into())
    });
    let value = match (value, minus) {
        (Some(value), true) => value.wrapping_neg(),
        (value, _) => value.unwrap_or(u64::MAX),
    };
    (value as u32, &digits[count..])
}

/// Read the command line. A word that is no option is the mode. A line that
/// lacks a value or has two modes gets the help.
pub fn parse(args: &[OsString]) -> Result<Work, Stop> {
    let mut work = Work::default();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let mut value = || words.next().cloned().ok_or(Stop::Help);
        let option = word.to_str().unwrap_or_default();
        let place = |names: &[&str]| names.iter().position(|name| *name == option);
        if let Some(i) = place(&GEOMETRY) {
            let n = number(value()?.as_bytes()).0;
            work.changes.push(Change::Geometry(i, n));
            continue;
        }
        if let Some(i) = place(&TIMINGS) {
            let n = number(value()?.as_bytes()).0;
            work.changes.push(Change::Timing(i, n));
            continue;
        }
        let bare = option.strip_prefix('-').unwrap_or_default();
        if let Some((_, bit)) = SYNC.iter().find(|(name, _)| *name == bare) {
            work.changes.push(Change::Sync(*bit, value()?));
            continue;
        }
        match option {
            "-h" | "--help" => return Err(Stop::Help),
            "-V" | "--version" => return Err(Stop::Version),
            "-s" | "--show" => work.show = true,
            "-i" | "--info" => work.info = true,
            "-v" | "--verbose" => work.verbose = true,
            "-x" | "--xfree86" => work.xfree = true,
            "-a" | "--all" => work.all = true,
            "--test" => work.test = true,
            "-fb" => work.device = Some(value()?),
            "-db" => work.database = Some(value()?),
            "-g" | "--geometry" => {
                for i in 0..GEOMETRY.len() {
                    let n = number(value()?.as_bytes()).0;
                    work.changes.push(Change::Geometry(i, n));
                }
            }
            "-t" | "--timings" => {
                for i in 0..TIMINGS.len() {
                    let n = number(value()?.as_bytes()).0;
                    work.changes.push(Change::Timing(i, n));
                }
            }
            "-sync" => {
                let n = number(value()?.as_bytes()).0;
                work.changes.push(Change::CustomSync(n));
            }
            "-nonstd" => {
                let n = number(value()?.as_bytes()).0;
                work.changes.push(Change::Nonstd(n));
            }
            "-step" => {
                let n = number(value()?.as_bytes()).0;
                work.changes.push(Change::Step(n));
            }
            "-laced" => work.changes.push(Change::Scan(INTERLACED, value()?)),
            "-double" => work.changes.push(Change::Scan(DOUBLE, value()?)),
            "-accel" => work.changes.push(Change::Accel(value()?)),
            "-grayscale" => work.changes.push(Change::Grayscale(value()?)),
            "-rgba" => work.changes.push(Change::Colors(value()?)),
            "-move" => work.changes.push(Change::Move(value()?)),
            "-match" => work.changes.push(Change::Match),
            _ if work.mode.is_some() => return Err(Stop::Help),
            _ => work.mode = Some(word.clone()),
        }
    }
    Ok(work)
}

fn truth(word: &OsStr) -> Result<bool, String> {
    let lower = word.to_ascii_lowercase();
    match lower.to_str() {
        Some("true" | "high" | "yes" | "on" | "1") => Ok(true),
        Some("false" | "low" | "no" | "off" | "0") => Ok(false),
        _ => Err(format!("Invalid value `{}'", word.to_string_lossy())),
    }
}

/// Up to four colors, each its length, or its length, a slash, and its offset.
/// Any that is left out is 0.
pub fn colors(text: &[u8]) -> Result<[Color; 4], String> {
    let whole = |text: &[u8]| {
        let text = text.trim_ascii();
        let (n, rest) = number(text);
        rest.is_empty().then_some(n)
    };
    let color = |part: &[u8]| {
        let slash = part.iter().position(|b| *b == b'/');
        let (length, offset) = match slash {
            Some(at) => (&part[..at], &part[at + 1..]),
            None => (part, &b""[..]),
        };
        Some(Color {
            length: whole(length)?,
            offset: whole(offset)?,
        })
    };
    let mut colors = [Color::default(); 4];
    for (place, part) in colors.iter_mut().zip(text.split(|b| *b == b',')) {
        let wrong = "Bad RGBA syntax, rL/rO,gL/gO,bL/bO,tL/tO or rL,gL,bL,tL";
        *place = color(part).ok_or(wrong)?;
    }
    Ok(colors)
}

pub fn set(flags: &mut u32, bit: u32, on: bool) {
    *flags = (*flags & !bit) | if on { bit } else { 0 };
}

/// Move the picture: one margin gets `step` and the other one gives it.
fn shift(settings: &mut Settings, way: &OsStr, step: Option<u32>) -> Result<(), String> {
    const NAMES: [&str; 5] = ["", "left", "right", "upper", "lower"];
    let (from, to, step) = match way.to_ascii_lowercase().to_str() {
        Some("left") => (1, 2, step.unwrap_or(8)),
        Some("right") => (2, 1, step.unwrap_or(8)),
        Some("up") => (3, 4, step.unwrap_or(2)),
        Some("down") => (4, 3, step.unwrap_or(2)),
        _ => return Err(format!("Invalid direction `{}'", way.to_string_lossy())),
    };
    let timings = &mut settings.timings;
    let less = timings[from].checked_sub(step);
    timings[from] = less.ok_or(format!("The {} margin cannot be negative", NAMES[from]))?;
    timings[to] = timings[to].wrapping_add(step);
    Ok(())
}

/// Make the changes in the settings. Whatever their order on the line is, the
/// driver's sync flags, -match, and -move come last.
pub fn apply(changes: &[Change], settings: &mut Settings) -> Result<(), String> {
    let (mut custom, mut square, mut way, mut step) = (None, false, None, None);
    let mut scan = settings.scan;
    for change in changes {
        match change {
            Change::Geometry(i, n) => settings.geometry[*i] = *n,
            Change::Timing(i, n) => settings.timings[*i] = *n,
            Change::Sync(bit, word) => set(&mut settings.sync, *bit, truth(word)?),
            Change::CustomSync(n) => custom = Some(*n),
            Change::Scan(bit, word) => set(&mut scan, *bit, truth(word)?),
            Change::Accel(word) => settings.accel = truth(word)?.into(),
            Change::Grayscale(word) => settings.grayscale = truth(word)?.into(),
            Change::Nonstd(n) => settings.nonstd = *n,
            Change::Colors(text) => settings.colors = colors(text.as_bytes())?,
            Change::Match => square = true,
            Change::Move(word) => way = Some(word),
            Change::Step(n) => step = Some(*n),
        }
    }
    settings.scan = one_scan(scan);
    if let Some(custom) = custom {
        settings.sync = (settings.sync & NAMED_SYNC) | custom;
    }
    if square {
        settings.geometry[3] = settings.geometry[1];
    }
    way.map_or(Ok(()), |way| shift(settings, way, step))
}

/// A mode is not both interlaced and double.
pub fn one_scan(scan: u32) -> u32 {
    match scan & INTERLACED {
        0 => scan,
        laced => laced,
    }
}
