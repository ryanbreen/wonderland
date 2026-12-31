//! The SFrame and CTF reports that objdump and readelf share.
#![forbid(unsafe_code)]
use std::io::{self, Write};
mod ctf;
mod frame;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Objdump,
    Readelf,
}

pub struct Ctf<'a> {
    pub name: &'a [u8],
    pub data: &'a [u8],
    /// The symbols, and the string table that their names are in.
    pub symbols: Vec<Symbol>,
    pub strings: Option<&'a [u8]>,
    /// Name passed to --ctf-parent.
    pub parent: Option<&'a [u8]>,
}

/// What a dictionary needs of an ELF symbol.
pub struct Symbol {
    /// The place of the name in the string table.
    pub name: u32,
    /// STT_OBJECT is 1, and STT_FUNC is 2.
    pub kind: u8,
    pub defined: bool,
}

enum Error {
    Io(io::Error),
    Format(&'static str),
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
type Result<T> = std::result::Result<T, Error>;
type Report = io::Result<std::result::Result<(), String>>;

/// Write the section report, keeping file diagnostics separate from I/O errors.
pub fn sframe(name: &[u8], data: &[u8], addr: u64, tool: Tool, out: &mut dyn Write) -> Report {
    match frame::dump(name, data, addr, out) {
        Ok(()) => Ok(Ok(())),
        Err(Error::Io(e)) => Err(e),
        Err(Error::Format(msg)) => Ok(Err(match tool {
            Tool::Objdump => "file format not recognized".into(),
            Tool::Readelf => format!("SFrame decode failure: {msg}"),
        })),
    }
}

pub fn ctf(section: &Ctf, tool: Tool, out: &mut dyn Write) -> Report {
    match ctf::dump(section, tool, out) {
        Ok(()) => Ok(Ok(())),
        Err(Error::Io(e)) => Err(e),
        Err(Error::Format(msg)) => Ok(Err(format!("CTF open failure: {msg}"))),
    }
}

// Callers establish the record size before reading its fixed fields.
fn word(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}
