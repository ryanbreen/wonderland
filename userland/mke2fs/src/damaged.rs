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
/// patterns over what is there as well. `writes` is for that, and is asked directly before.
pub fn sought(
    file: &File,
    start: usize,
    (size, blocks): (usize, usize),
    writes: Option<&dyn Fn() -> Result<()>>,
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
    let Some(is_free) = writes else {
        forget();
        tell("Checking for bad blocks (read-only test): ")?;
        let found = each(0..blocks, size, &mut |at, len| {
            let read = file.read_exact_at(&mut buffer[..len], (start + at) as u64);
            read.map(|()| true)
        });
        tell(&done)?;
        return Ok(found);
    };
    is_free()?;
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

/// With -S, the tables are where the volume has them, and no damaged block changes that.
pub fn stay(old: &Plan<'_>, new: &Plan<'_>) -> Result<()> {
    new.moves(old).map_or(Ok(()), |at| {
        Err(plain(format!(
            "block {at} is bad, and with it the bitmaps or the inode tables would be elsewhere than \
             before. -S changes nothing then. If the volume was made without this block, name it in \
             a file for -l"
        )))
    })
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
    use bu_ext2::Format;
    use std::io::ErrorKind;

    #[test]
    fn a_volume_that_is_rescued_keeps_its_tables() {
        let plan = |damaged: &[usize]| {
            let format = Format {
                blocks: 16384,
                damaged: damaged.to_vec(),
                ..Format::default()
            };
            format.plan().unwrap()
        };
        let old = plan(&[]);
        // The bitmap of the first group, and a block of its table.
        let first = old.needs().end() + 1;
        for at in [first, first + 40] {
            let text = stay(&old, &plan(&[at, 8000])).unwrap_err().to_string();
            assert!(text.starts_with(&format!("block {at} ")), "{text}");
            // It was there when the volume was made.
            assert!(stay(&plan(&[at]), &plan(&[at, 8000])).is_ok());
        }
        assert!(stay(&old, &plan(&[8000])).is_ok());
    }

    /// The image can be mounted while the questions wait.
    #[test]
    fn a_test_writes_nothing_to_what_is_in_use() {
        let path = std::env::temp_dir().join(format!("mke2fs-scan-{}", std::process::id()));
        std::fs::write(&path, [7; 8192]).unwrap();
        let file = File::options().read(true).write(true).open(&path).unwrap();
        let busy = || Err(ErrorKind::ResourceBusy.into());
        assert!(sought(&file, 0, (1024, 8), Some(&busy), true).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), [7; 8192]);
        assert!(sought(&file, 0, (1024, 8), Some(&|| Ok(())), true)
            .unwrap()
            .is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), [0; 8192]);
        std::fs::remove_file(&path).unwrap();
    }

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
