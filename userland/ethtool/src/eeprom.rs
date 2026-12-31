//! A driver's own memory: -e and -E.
use crate::device::{refusal, run, Driver};
use crate::kernel::Tool;
use crate::old::{self, call, record};
use crate::words::{older_to, usage, Words};
use bu_netcfg::{refuse, Result};
use std::fmt::Write as _;
use std::io::Read;

/// Rows of 16 bytes, after a heading.
pub fn dump(start: u32, data: &[u8]) -> String {
    let mut text = String::from("Offset\t\tValues\n------\t\t------\n");
    for (i, row) in data.chunks(16).enumerate() {
        let _ = write!(text, "0x{:04x}:\t\t", start as usize + 16 * i);
        for b in row {
            let _ = write!(text, "{b:02x} ");
        }
        text.push('\n')
    }
    text
}
/// -e.
pub fn show(tool: &mut Tool, words: Words) -> Result<()> {
    let bad = || usage("");
    let (mut raw, mut start, mut length) = (false, 0, None);
    if words.len() % 2 != 0 {
        return Err(bad());
    }
    for pair in words.chunks_exact(2) {
        let number = || older_to(pair[1], u32::MAX).ok_or_else(bad);
        match pair[0] {
            b"raw" => {
                raw = match pair[1] {
                    b"on" => true,
                    b"off" => false,
                    _ => return Err(bad()),
                }
            }
            b"offset" => start = number()?,
            b"length" => length = Some(number()?),
            _ => return Err(bad()),
        }
    }
    let size = Driver::read(tool, 74)?.memory();
    let left = size.saturating_sub(start);
    let length = length.unwrap_or(size).min(left);
    let mut data = record(&[call::EEPROM, 0, start, length], 16 + length as usize);
    run(tool, &mut data, "Cannot get EEPROM data", 74)?;
    if raw {
        return tool.out.write_all(&data[16..]);
    }
    tool.out.write_all(dump(start, &data[16..]).as_bytes())
}
/// -E: one byte that was named, or bytes from standard input.
pub fn change(tool: &mut Tool, words: Words) -> Result<()> {
    let bad = || usage("");
    let (mut magic, mut start, mut length, mut value) = (0, 0, None, None);
    if words.len() % 2 != 0 {
        return Err(bad());
    }
    for pair in words.chunks_exact(2) {
        let number = |most| older_to(pair[1], most).ok_or_else(bad);
        match pair[0] {
            b"magic" => magic = number(u32::MAX)?,
            b"offset" => start = number(u32::MAX)?,
            b"length" => length = Some(number(u32::MAX)?),
            b"value" => value = Some(number(255)? as u8),
            _ => return Err(bad()),
        }
    }
    let size = Driver::read(tool, 74)?.memory();
    let length = match (value, length) {
        (Some(_), None) => 1,
        (Some(_), Some(n)) if n != 1 => return Err(refuse("value requires length 1\n", 1)),
        (_, n) => n.unwrap_or(size),
    };
    if start.checked_add(length).is_none_or(|end| end > size) {
        return Err(refuse("offset & length out of bounds\n", 1));
    }
    let bytes = match value {
        Some(b) => vec![b],
        None => {
            // One byte more tells whether there is too much.
            let mut bytes = vec![];
            let most = u64::from(length) + 1;
            std::io::stdin().lock().take(most).read_to_end(&mut bytes)?;
            match bytes.len().cmp(&(length as usize)) {
                std::cmp::Ordering::Less => {
                    return Err(refuse("not enough data from stdin\n", 75))
                }
                std::cmp::Ordering::Greater => {
                    return Err(refuse("too much data from stdin\n", 75))
                }
                std::cmp::Ordering::Equal => bytes,
            }
        }
    };
    let mut data = record(&[call::EEPROM_SET, magic, start, length], 16);
    data.extend(bytes);
    let dev = tool.dev.clone();
    match old::run(tool, &dev, &mut data)? {
        Ok(()) => Ok(()),
        Err(e) => Err(refusal("Cannot set EEPROM data", &e, 87)),
    }
}
