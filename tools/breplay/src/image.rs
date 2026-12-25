//! How much of a case's address space the program takes before it runs.
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

/// The pages that the program's own segments map, from the ELF header and
/// program headers of elf(5). RLIMIT_AS counts them, and no input changes them,
/// so the case's memory limit leaves them out. The combined binary maps more than
/// the 32 MiB of a fuzz case, and with nothing left each command died of SIGSEGV
/// before it read its input.
pub fn image(binary: &Path) -> io::Result<u64> {
    const PT_LOAD: u32 = 1;
    let malformed = || io::Error::other("expected a 64-bit little-endian ELF executable");
    let mut head = Vec::new();
    File::open(binary)?.take(4096).read_to_end(&mut head)?;
    if !head.starts_with(b"\x7fELF\x02\x01") {
        return Err(malformed());
    }
    let word = |at: usize| -> io::Result<u64> {
        let bytes = head.get(at..at + 8).ok_or_else(malformed)?;
        Ok(u64::from_le_bytes(bytes.try_into().unwrap()))
    };
    let half = |at: usize| word(at).map(|v| v as u16);
    let (table, size, count) = (word(32)? as usize, half(54)?, half(56)?);
    let mut span: Option<(u64, u64)> = None;
    for index in 0..count {
        let row = table + usize::from(index) * usize::from(size);
        if word(row)? as u32 != PT_LOAD {
            continue;
        }
        let start = word(row + 16)?;
        let end = start.checked_add(word(row + 40)?).ok_or_else(malformed)?;
        let (low, high) = span.unwrap_or((start, end));
        span = Some((low.min(start), high.max(end)));
    }
    let (low, high) = span.ok_or_else(malformed)?;
    Ok(high.next_multiple_of(4096) - low / 4096 * 4096)
}
