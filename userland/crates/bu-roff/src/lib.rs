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
mod reach;
pub mod tables;
mod troff;

use bu_bytes::ByteSlice;
pub use reach::{is_common, is_public, is_refusal, regular, Named, Own, Reach, Readers};
pub use troff::{
    has_locale, nroff,
    tty::{Attributes, Outside, Sheet, Terminal},
    Device, Messages, Settings, Warnings,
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
        .map(|unit| unit.scalar().map_or(1, |c| character_columns(c) as usize))
        .sum()
}

/// The columns that a character takes on a terminal.
pub(crate) fn character_columns(c: char) -> i64 {
    match c {
        ' '..='~' => 1,
        c => i64::from(bu_locale::wcwidth(c).max(0)),
    }
}

/// The columns that the formatter and the drivers give to a glyph. A backspace takes back
/// the column before it, and a mark on its own counts as a column.
pub fn glyph_columns(glyph: &str) -> i64 {
    let mut chars = glyph.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c != '\x08' => character_columns(c).max(1),
        _ => glyph
            .chars()
            .map(|c| {
                if c == '\x08' {
                    -1
                } else {
                    character_columns(c)
                }
            })
            .sum(),
    }
}
