//! A formatter for a terminal, as nroff(1) and man(1) need one: the requests
//! and escapes of groff(7), its man(7) and mdoc(7) macros, and the tables of
//! tbl(1). Requests that would run a program or write a file do nothing.
#![forbid(unsafe_code)]
pub mod clock;
pub mod fonts;
mod glyphs;
mod hyphen;
pub mod paper;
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
