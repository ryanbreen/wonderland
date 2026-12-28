//! Vital product data: the part and serial numbers that a board carries (PCI
//! Local Bus 3.0 appendix I). It is a list of tagged resources, two of which
//! hold fields of a two-letter key, a length, and that many bytes.
use std::io::{self, Write};

const NAME: u8 = 0x02;
const FIXED: u8 = 0x10;
const WRITABLE: u8 = 0x11;
const END: u8 = 0x0f;

pub fn show(out: &mut dyn Write, data: &[u8]) -> io::Result<()> {
    let mut at = 0;
    while let Some(&tag) = data.get(at) {
        let (kind, size, start) = if tag & 0x80 == 0 {
            (tag >> 3, usize::from(tag & 7), at + 1)
        } else {
            let Some(&[low, high]) = data.get(at + 1..at + 3) else {
                break;
            };
            (tag & 0x7f, u16::from_le_bytes([low, high]).into(), at + 3)
        };
        let whole = data.get(start..start + size);
        let held = whole.unwrap_or(&data[start.min(data.len())..]);
        match (tag & 0x80 != 0, kind) {
            (true, NAME) if whole.is_some() => {
                write!(out, "\t\tProduct Name: ")?;
                value(out, held)?;
            }
            (true, FIXED) => {
                writeln!(out, "\t\tRead-only fields:")?;
                fields(out, data, start, held.len())?;
            }
            (true, WRITABLE) => {
                writeln!(out, "\t\tRead/write fields:")?;
                fields(out, data, start, held.len())?;
            }
            (false, END) => return writeln!(out, "\t\tEnd"),
            _ if whole.is_none() => {}
            (large, kind) => {
                let size = if large { "large" } else { "small" };
                return writeln!(
                    out,
                    "\t\tUnknown {size} resource type {kind:02x}, will not decode more."
                );
            }
        }
        at = start + size;
    }
    writeln!(out, "\t\tNo end tag found")
}

/// A line of text. It may end with a NUL, which is not a part of it.
fn value(out: &mut dyn Write, bytes: &[u8]) -> io::Result<()> {
    text(out, bytes.strip_suffix(b"\0").unwrap_or(bytes))?;
    writeln!(out)
}

/// What a device says of itself, with nothing in it that a terminal would obey:
/// a control character, or a byte that is no text, is shown by its number.
pub fn text(out: &mut dyn Write, bytes: &[u8]) -> io::Result<()> {
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\\' => write!(out, "\\\\")?,
                c if c.is_control() => {
                    for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                        write!(out, "\\x{byte:02x}")?;
                    }
                }
                c => write!(out, "{c}")?,
            }
        }
        for byte in chunk.invalid() {
            write!(out, "\\x{byte:02x}")?;
        }
    }
    Ok(())
}

fn fields(out: &mut dyn Write, data: &[u8], start: usize, size: usize) -> io::Result<()> {
    let end = start + size;
    let mut at = start;
    while at + 3 <= end {
        let (key, size) = ([data[at], data[at + 1]], usize::from(data[at + 2]));
        let from = at + 3;
        at = from + size;
        if at > end {
            break;
        }
        let held = &data[from..at];
        let name = match &key {
            b"CC" => "CCIN",
            b"CP" => "Extended capability",
            b"EC" => "Engineering changes",
            b"FC" => "Feature code",
            b"FN" => "FRU",
            b"MN" => "Manufacture ID",
            b"NA" => "Network address",
            b"PN" => "Part number",
            b"RM" => "Firmware version",
            b"RV" => "Reserved",
            b"RW" => "Read-write area",
            b"SN" => "Serial number",
            b"YA" => "Asset tag",
            [b'V', b'A'..=b'Z' | b'0'..=b'9'] => "Vendor specific",
            [b'Y', b'A'..=b'Z' | b'0'..=b'9'] => "System specific",
            [b'Z', b'A'..=b'Z' | b'0'..=b'9'] => "Product specific",
            _ => "Unknown",
        };
        write!(out, "\t\t\t[")?;
        text(out, &key)?;
        write!(out, "] {name}: ")?;
        match &key {
            b"RV" => {
                // The first byte makes the sum of all bytes up to it zero.
                let sum = data[..=from.min(data.len() - 1)]
                    .iter()
                    .fold(0, |sum: u8, &byte| sum.wrapping_add(byte));
                let state = if sum == 0 && size > 0 { "good" } else { "bad" };
                let left = held.len().saturating_sub(1);
                writeln!(out, "checksum {state}, {left} byte(s) reserved")?;
            }
            b"RW" => writeln!(out, "{size} byte(s) free")?,
            _ if matches!(name, "Unknown" | "Extended capability") => {
                let bytes: Vec<_> = held.iter().map(|byte| format!("{byte:02x}")).collect();
                writeln!(out, "{}", bytes.join(" "))?;
            }
            _ => value(out, held)?,
        }
    }
    Ok(())
}
