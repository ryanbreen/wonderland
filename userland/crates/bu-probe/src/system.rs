//! The names of file systems in a partition table, and those that only have a mark.
use crate::{identify, Window};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
};

/// The file system in this part of a disk, from its first byte on, as parted names it.
pub fn system(file: &File, start: u64, size: u64) -> io::Result<Option<&'static str>> {
    let mut part = match (start, size == crate::size(file)?) {
        (0, true) => Window::new(file, start, size),
        _ => Window::partition(file, start, size),
    };
    let found = identify(&mut part)?;
    let known = found
        .iter()
        .find_map(|s| match (s.kind, s.version.as_str()) {
            ("vfat", "FAT12") => Some("fat12"),
            ("vfat", "FAT16") => Some("fat16"),
            ("vfat", _) => Some("fat32"),
            ("swap", _) => Some("linux-swap(v1)"),
            ("swsuspend", "s1suspend") => Some("swsusp"),
            (
                kind @ ("xfs" | "ext4" | "ext3" | "ext2" | "ntfs" | "btrfs" | "f2fs" | "breenfs"),
                _,
            ) => Some(kind),
            ("hfsplus", _) => Some(if s.bytes == *b"HX" { "hfsx" } else { "hfs+" }),
            (kind @ ("hfs" | "jfs" | "nilfs2" | "reiserfs" | "udf"), _) => Some(kind),
            _ => None,
        });
    if known.is_some() || !found.is_empty() {
        return Ok(known);
    }
    // The numbers that these formats have for that.
    const MARKS: [(&str, u64, &[u8]); 7] = [
        ("hfs+", 1024, b"H+\0\x04"),
        ("hfsx", 1024, b"HX\0\x05"),
        ("hfs", 1024, b"BD"),
        ("jfs", 32768, b"JFS1"),
        ("nilfs2", 1030, &[0x34, 0x34]),
        ("reiserfs", 65588, b"ReIsEr"),
        ("linux-swap(v0)", 4086, b"SWAP-SPACE"),
    ];
    for (name, at, mark) in MARKS {
        let mut bytes = vec![0; mark.len()];
        if at + mark.len() as u64 > size {
            continue;
        }
        part.seek(SeekFrom::Start(at))?;
        part.read_exact(&mut bytes)?;
        if bytes == mark {
            return Ok(Some(name));
        }
    }
    Ok(None)
}
