//! Which blocks of the device are damaged: those of a list, and those that a test finds.
use super::{plain, stopped};
use bu_ext2::Plan;
use std::{
    ffi::OsStr,
    fs::File,
    io::{Error, Result, Write},
    ops::Range,
    os::{fd::AsRawFd, unix::fs::FileExt},
};

/// Bytes that are read or written at once while nothing fails.
const PART: usize = 1 << 20;
/// fadvise(2) with POSIX_FADV_DONTNEED drops what the page cache holds.
const DROP: i32 = 4;
/// What a test writes to every block, and then wants to read.
const PATTERNS: [u8; 4] = [0xaa, 0x55, 0xff, 0];

/// The number that each line of a list begins with. Other lines say nothing.
fn numbers(text: &[u8]) -> Result<Vec<usize>> {
    let mut found = Vec::new();
    for line in text.split(|&b| b == b'\n') {
        let line = line.trim_ascii_start();
        let line = line.strip_prefix(b"+").unwrap_or(line);
        let digits = line.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 {
            continue;
        }
        let number = std::str::from_utf8(&line[..digits]).map_err(Error::other)?;
        match number.parse::<u32>() {
            Ok(number) => found.push(number as usize),
            Err(_) => {
                return Err(plain(format!(
                    "{number} is too large for the number of a bad block"
                )))
            }
        }
    }
    Ok(found)
}
pub fn listed(path: &OsStr) -> Result<Vec<usize>> {
    let text = std::fs::read(path).map_err(|e| {
        let (path, reason) = (path.to_string_lossy(), bu_diag::file_error(&e));
        plain(format!("the list of bad blocks {path}: {reason}"))
    })?;
    numbers(&text)
}

/// Do something with each part of a range, and with each block of a part where that
/// fails. The blocks for which it fails come back.
fn each(
    blocks: Range<usize>,
    size: usize,
    test: &mut dyn FnMut(usize, usize) -> Result<bool>,
) -> Vec<usize> {
    let many = (PART / size).max(1);
    let mut failed = Vec::new();
    for at in blocks.clone().step_by(many) {
        let part = at..(at + many).min(blocks.end);
        if !matches!(test(part.start * size, part.len() * size), Ok(true)) {
            failed.extend(part.filter(|at| !matches!(test(at * size, size), Ok(true))));
        }
    }
    failed
}

/// Test the blocks of a volume that starts at a byte, by reading them, or by writing
/// patterns over what is there as well.
pub fn sought(
    file: &File,
    start: usize,
    (size, blocks): (usize, usize),
    writes: bool,
    quiet: bool,
) -> Result<Vec<usize>> {
    let mut buffer = vec![0; PART.max(size)];
    // Have the next reads come from the disk, where the system can do that.
    let forget = || {
        let _ = bu_sys::util::advise(file.as_raw_fd(), 0, 0, DROP);
    };
    let tell = |text: &str| -> Result<()> {
        if !quiet {
            write!(bu_sys::messages(), "{text}")?;
        }
        Ok(())
    };
    let done = format!("done{:49}\n", "");
    if !writes {
        forget();
        tell("Checking for bad blocks (read-only test): ")?;
        let found = each(0..blocks, size, &mut |at, len| {
            let read = file.read_exact_at(&mut buffer[..len], (start + at) as u64);
            read.map(|()| true)
        });
        tell(&done)?;
        return Ok(found);
    }
    let mut found = Vec::new();
    for byte in PATTERNS {
        tell(&format!("Testing with pattern 0x{byte:02x}: "))?;
        buffer.fill(byte);
        found.extend(each(0..blocks, size, &mut |at, len| {
            let written = file.write_all_at(&buffer[..len], (start + at) as u64);
            written.map(|()| true)
        }));
        // What fails here fails again when it is read.
        let _ = file.sync_all();
        forget();
        tell(&done)?;
        tell("Reading and comparing: ")?;
        found.extend(each(0..blocks, size, &mut |at, len| {
            file.read_exact_at(&mut buffer[..len], (start + at) as u64)?;
            Ok(buffer[..len].iter().all(|&b| b == byte))
        }));
        tell(&done)?;
    }
    Ok(found)
}

/// Keep those that the volume can go without, in order, and end when it cannot.
pub fn usable(mut damaged: Vec<usize>, plan: &Plan<'_>) -> Result<Vec<usize>> {
    let (stats, needs) = (plan.stats(), plan.needs());
    damaged.sort_unstable();
    damaged.dedup();
    let mut out = bu_sys::messages();
    let mut kept = Vec::with_capacity(damaged.len());
    for at in damaged {
        if needs.contains(&at) {
            let (first, last) = (needs.start(), needs.end());
            writeln!(
                out,
                "Block {at} in primary superblock/group descriptor area bad.\nBlocks {first} \
                 through {last} must be good in order to build a filesystem.\nAborting...."
            )?;
            return Err(stopped());
        }
        if (stats.first..stats.blocks).contains(&at) {
            kept.push(at);
        } else {
            writeln!(out, "Bad block {at} out of range; ignored.")?;
        }
    }
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    #[test]
    fn a_line_counts_for_the_number_that_it_begins_with() {
        let list = numbers(b"300 400\n 500,600\n700 x\n\n-5\n\t+900-905\n#x\n0x1f4\n8").unwrap();
        assert_eq!(list, [300, 500, 700, 900, 0, 8]);
        assert!(numbers(b"1\n4294967296\n").is_err());
    }

    #[test]
    fn a_part_that_fails_is_tested_block_by_block() {
        let bad = [3, 1023, 1024, 2999];
        let mut calls = 0;
        let found = each(0..3000, 1024, &mut |at, len| {
            calls += 1;
            let blocks = at / 1024..(at + len) / 1024;
            if blocks.contains(&3) {
                return Err(ErrorKind::Other.into());
            }
            Ok(!bad.iter().any(|at| blocks.contains(at)))
        });
        assert_eq!(found, bad);
        assert_eq!(calls, 3 + 3000);
    }
}
