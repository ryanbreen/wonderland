//! The console's screen map, the table that turns the bytes a program writes
//! into the characters the console shows. A direct map goes in with
//! PIO_SCRNMAP, a map to Unicode with PIO_UNISCRNMAP (ioctl_kd(2)).
//!
//! A map file of exactly 256 bytes is a direct map, one of exactly 512 bytes
//! a map to Unicode (256 little-endian 16-bit values), and any other file a
//! text map: lines of two columns, the byte and what it shows. How kbd reads
//! each form and words each error is recorded in mapscrn's suite/README.md;
//! the parser below follows those observations.
use crate::{Report, DATA};
use bu_sys::console::{self, SCREEN_MAP};
use std::{ffi::OsStr, fs::File, io};

/// The Unicode value the console gives byte `i` when no map names it: the
/// range Linux reserves for direct-to-font characters, ioctl_kd(2).
const DIRECT: u16 = 0xf000;

/// A screen map, as the console takes it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Map {
    Direct(Box<[u8; SCREEN_MAP]>),
    Unicode(Box<[u16; SCREEN_MAP]>),
}

/// A map file's text could not be read: the line (from 1) at fault.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unreadable(pub usize);

/// One column of a text map: its value, and whether it was written as U+.
fn value(token: &[u8]) -> Option<(u32, bool)> {
    if let Some(digits) = token
        .strip_prefix(b"U+")
        .or_else(|| token.strip_prefix(b"u+"))
    {
        return number(digits, 16).map(|v| (v, true));
    }
    if let Some(inner) = token.strip_prefix(b"'").and_then(|t| t.strip_suffix(b"'")) {
        let text = std::str::from_utf8(inner).ok()?;
        let mut chars = text.chars();
        let c = chars.next()?;
        return chars.next().is_none().then_some((u32::from(c), false));
    }
    let (digits, radix) = match token {
        [b'0', b'x' | b'X', rest @ ..] => (rest, 16),
        [b'0', rest @ ..] if !rest.is_empty() => (rest, 8),
        _ => (token, 10),
    };
    number(digits, radix).map(|v| (v, false))
}

fn number(digits: &[u8], radix: u32) -> Option<u32> {
    if digits.is_empty() {
        return None;
    }
    digits.iter().try_fold(0u32, |n, &b| {
        let d = (b as char).to_digit(radix)?;
        n.checked_mul(radix)?.checked_add(d)
    })
}

/// The columns of one line: white space separates them, a quoted character
/// is one column even when it is a space or a #, and any other # begins a
/// comment.
fn columns(line: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < line.len() {
        if line[at].is_ascii_whitespace() {
            at += 1;
            continue;
        }
        if line[at] == b'#' {
            break;
        }
        let start = at;
        if line[at] == b'\'' {
            if let Some(close) = line[at + 1..].iter().skip(1).position(|&b| b == b'\'') {
                at += close + 3;
                out.push(&line[start..at]);
                continue;
            }
        }
        while at < line.len() && !line[at].is_ascii_whitespace() && line[at] != b'#' {
            at += 1;
        }
        out.push(&line[start..at]);
    }
    out
}

/// Read a text map. A line of fewer than two columns is skipped and columns
/// after the second are ignored, as the reference does. A value over 255 makes
/// the whole map a map to Unicode, and so does U+ anywhere in the file: the
/// maps for ISO 8859-1 that come with kbd have it in a comment alone.
pub fn text(input: &[u8]) -> Result<Map, Unreadable> {
    let mut pairs = Vec::new();
    let mut unicode = input.windows(2).any(|bytes| bytes == b"U+");
    for (n, line) in input.split(|&b| b == b'\n').enumerate() {
        let columns = columns(line);
        let [index, target, ..] = columns[..] else {
            continue;
        };
        let fault = Unreadable(n + 1);
        let (index, index_unicode) = value(index).filter(|&(v, _)| v < 256).ok_or(fault)?;
        let (target, target_unicode) = value(target).filter(|&(v, _)| v <= 0xffff).ok_or(fault)?;
        unicode |= index_unicode || target_unicode || target > 0xff;
        pairs.push((index as usize, target as u16));
    }
    Ok(if unicode {
        let mut map: [u16; SCREEN_MAP] = std::array::from_fn(|i| DIRECT + i as u16);
        for (i, v) in pairs {
            map[i] = v;
        }
        Map::Unicode(Box::new(map))
    } else {
        let mut map: [u8; SCREEN_MAP] = std::array::from_fn(|i| i as u8);
        for (i, v) in pairs {
            map[i] = v as u8;
        }
        Map::Direct(Box::new(map))
    })
}

/// Read a map file's bytes in whichever form their length names.
pub fn parse(bytes: &[u8]) -> Result<Map, Unreadable> {
    match bytes.len() {
        SCREEN_MAP => Ok(Map::Direct(Box::new(bytes.try_into().expect("256 bytes")))),
        512 => Ok(Map::Unicode(Box::new(std::array::from_fn(|i| {
            u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]])
        })))),
        _ => text(bytes),
    }
}

/// What -o writes: the direct map while every Unicode value is a direct
/// one (or the Unicode map cannot be read), otherwise the Unicode map.
pub fn saved(direct: &[u8; SCREEN_MAP], unicode: Option<&[u16; SCREEN_MAP]>) -> Vec<u8> {
    match unicode {
        Some(map) if map.iter().any(|&v| v & 0xff00 != DIRECT) => {
            map.iter().flat_map(|v| v.to_le_bytes()).collect()
        }
        _ => direct.to_vec(),
    }
}

/// The console requests mapscrn makes.
pub trait Screen {
    fn direct(&self) -> io::Result<[u8; SCREEN_MAP]>;
    fn unicode(&self) -> io::Result<[u16; SCREEN_MAP]>;
    fn load(&self, map: &Map) -> io::Result<()>;
}

impl Screen for File {
    fn direct(&self) -> io::Result<[u8; SCREEN_MAP]> {
        console::screen_map(self)
    }
    fn unicode(&self) -> io::Result<[u16; SCREEN_MAP]> {
        console::unicode_screen_map(self)
    }
    fn load(&self, map: &Map) -> io::Result<()> {
        match map {
            Map::Direct(map) => console::set_screen_map(self, map),
            Map::Unicode(map) => console::set_unicode_screen_map(self, map),
        }
    }
}

/// Save the map in use to `path`.
pub fn save(screen: &impl Screen, path: &OsStr, report: &mut Report<'_>) -> Result<(), u8> {
    let direct = screen.direct().map_err(|e| {
        report.refused("GIO_SCRNMAP", &e);
        1
    })?;
    // The reference reports a Unicode map it cannot read and saves the
    // direct one; the exit status stays 0.
    let unicode = screen
        .unicode()
        .map_err(|e| report.refused("GIO_UNISCRNMAP", &e))
        .ok();
    report.save(path, &saved(&direct, unicode.as_ref()), DATA)?;
    report.note(format_args!(
        "Saved screen map in `{}'",
        path.to_string_lossy()
    ));
    Ok(())
}

/// Load the map `name`, a file or one of those that come with the system.
pub fn load(screen: &impl Screen, name: &OsStr, report: &mut Report<'_>) -> Result<(), u8> {
    let Some(path) = crate::SCREEN.find(name) else {
        report.say(format_args!(
            "Unable to find file: {}",
            name.to_string_lossy()
        ));
        return Err(DATA);
    };
    let shown = path.to_string_lossy();
    let bytes = crate::read(&path, name).map_err(|e| {
        report.say(format_args!("{shown}: {}", bu_diag::file_error(&e)));
        DATA
    })?;
    let form = match bytes.len() {
        SCREEN_MAP => "binary direct-to-font",
        512 => "binary unicode",
        _ => "symbolic",
    };
    report.note(format_args!("Loading {form} screen map from file {shown}"));
    let map = parse(&bytes).map_err(|Unreadable(line)| {
        report.say(format_args!(
            "Error parsing symbolic map from `{shown}', line {line}"
        ));
        1
    })?;
    screen.load(&map).map_err(|e| {
        let request = match map {
            Map::Direct(_) => "PIO_SCRNMAP",
            Map::Unicode(_) => "PIO_UNISCRNMAP",
        };
        report.refused(request, &e);
        1
    })
}

#[cfg(test)]
#[path = "screen_tests.rs"]
mod tests;
