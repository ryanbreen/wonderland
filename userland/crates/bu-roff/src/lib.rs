//! A formatter for a terminal, as nroff(1) and man(1) need one: the requests
//! and escapes of groff(7), its man(7) and mdoc(7) macros, and the tables of
//! tbl(1). Requests that would run a program or write a file do nothing.
#![forbid(unsafe_code)]
pub mod clock;
pub mod fonts;
mod glyphs;
mod hyphen;
pub mod paper;
mod quick;
pub mod tables;
mod troff;

use bu_bytes::ByteSlice;
pub use troff::{
    has_locale, nroff,
    tty::{Attributes, Outside, Sheet, Terminal},
    Device, Settings, Warnings,
};

/// What a terminal shows for a character that the formatter's output names.
pub fn printed(device: Device, name: &str) -> Option<String> {
    troff::printed(device, name)
}

/// The text that a special character stands for, by its groff_char(7) name.
pub fn character(name: &str) -> Option<String> {
    if name == "ru" {
        return Some("_".to_owned());
    }
    let row = glyphs::GLYPHS.iter().find(|row| row.0 == name);
    if let Some(row) = row {
        return Some(row.1.to_owned());
    }
    if name.chars().count() == 1 {
        return Some(name.to_owned());
    }
    let codes = name.strip_prefix('u')?;
    codes
        .split('_')
        .map(|code| {
            char::from_u32(
                u32::from_str_radix(code, 16)
                    .ok()
                    .filter(|_| code.len() >= 4)?,
            )
        })
        .collect()
}

/// The columns that text takes on a terminal.
pub fn columns(text: &[u8]) -> usize {
    text.units()
        .map(|unit| {
            unit.scalar()
                .map_or(1, |c| bu_locale::wcwidth(c).max(0) as usize)
        })
        .sum()
}

/// A file that a document names, and not the user. What has no length of its own, such as
/// a pipe or a device, may give 64 MiB, so that /dev/zero does not fill the memory.
pub fn read_named(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;

    const MOST: u64 = 64 << 20;
    let mut file = std::fs::File::open(path)?;
    let mut text = Vec::new();
    if file.metadata()?.is_file() {
        file.read_to_end(&mut text)?;
    } else if file.take(MOST + 1).read_to_end(&mut text)? as u64 > MOST {
        return Err(std::io::Error::other("it is too long"));
    }
    Ok(text)
}
