//! A formatter for a terminal, as nroff(1) and man(1) need one: the requests
//! and escapes of groff(7), its man(7) and mdoc(7) macros, and the tables of
//! tbl(1). Requests that would run a program or write a file do nothing.
#![forbid(unsafe_code)]
mod glyphs;
mod hyphen;
mod troff;

use bu_bytes::ByteSlice;
pub use troff::{has_locale, nroff, Device, Settings, Warnings};

/// The columns that text takes on a terminal.
pub fn columns(text: &[u8]) -> usize {
    text.units()
        .map(|unit| {
            unit.scalar()
                .map_or(1, |c| bu_locale::wcwidth(c).max(0) as usize)
        })
        .sum()
}
