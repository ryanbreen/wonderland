//! What a device holds that has no ext2, ext3, or ext4, or that one replaces.
use std::{
    io::{self, Result, Write},
    os::unix::ffi::OsStrExt,
};

/// Say what the device holds, and tell whether it holds anything known.
pub fn contents(
    out: &mut impl Write,
    file: &mut std::fs::File,
    path: &std::ffi::OsStr,
) -> Result<bool> {
    let found = bu_probe::probe(file)?;
    let volume = match found.iter().find(|s| !s.partition) {
        Some(s) => Some((s.kind, s.label.as_slice())),
        None => unread(file)?.map(|kind| (kind, &b""[..])),
    };
    let path = path.as_bytes();
    if let Some((kind, label)) = volume {
        let kind = kind.as_bytes();
        out.write_all(&[path, b" contains a ", kind, b" file system"].concat())?;
        if !label.is_empty() {
            write!(out, " labelled '{}'", crate::spelled(label))?;
        }
        writeln!(out)?;
        if matches!(kind, b"ext2" | b"ext3" | b"ext4") {
            // One that is damaged has nothing to say about that.
            if let Ok(history) = crate::history(file) {
                writeln!(out, "\t{history}")?;
            }
        }
    } else if let Some(s) = found.first() {
        let kind = if s.kind == "dos" { "dos" } else { "gpt" };
        let what = format!("Found a {kind} partition table in ");
        bu_sys::messages().write_all(&[what.as_bytes(), path, b"\n"].concat())?;
    }
    Ok(volume.is_some() || !found.is_empty())
}

/// The kinds that `bu_probe` does not read, by their magic numbers alone, which is
/// enough to ask before they are lost.
fn unread(file: &std::fs::File) -> Result<Option<&'static str>> {
    use std::os::unix::fs::FileExt;
    // ZFS keeps its uberblocks from 128 KiB up to 256 KiB.
    let mut start = vec![0; 256 << 10];
    let mut length = 0;
    while length < start.len() {
        match file.read_at(&mut start[length..], length as u64) {
            Ok(0) => break,
            Ok(n) => length += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let magic = |at: usize, bytes: &[u8]| start[at..].starts_with(bytes);
    let known: [(&str, usize, &[u8]); 9] = [
        // Apple's Technical Note TN1150, "HFS Plus Volume Format", and its "Apple
        // File System Reference".
        ("hfsplus", 1024, b"H+\0\x04"),
        ("hfsplus", 1024, b"HX\0\x05"),
        ("hfs", 1024, b"BD"),
        ("apfs", 32, b"NXSB"),
        // "JFS Layout", IBM.
        ("jfs", 0x8000, b"JFS1"),
        // Volumes that Debian 13's mkreiserfs, mkfs.nilfs2, and make-bcache wrote.
        ("reiserfs", 0x10034, b"ReIsEr"),
        ("nilfs2", 1030, b"44"),
        (
            "bcache",
            0x1018,
            b"\xc6\x85\x73\xf6\x4e\x1a\x45\xca\x82\x65\xf5\x7f\x48\xba\x6d\x81",
        ),
        // "BitLocker Drive Encryption (BDE) format": the boot sector's name.
        ("BitLocker", 3, b"-FVE-FS-"),
    ];
    if let Some(&(kind, ..)) = known.iter().find(|&&(_, at, bytes)| magic(at, bytes)) {
        return Ok(Some(kind));
    }
    // ECMA-167, 2/9: the volume recognition sequence is of 2048-byte descriptors, and
    // their names are one byte in.
    let udf = |i: usize| {
        [b"NSR02", b"NSR03"]
            .iter()
            .any(|name| magic(0x8001 + 2048 * i, *name))
    };
    if (0..16).any(udf) {
        return Ok(Some("udf"));
    }
    // "ZFS On-Disk Specification", Sun, 1.3: an uberblock's magic number, in the byte
    // order of the system that wrote it.
    let magic = |at: &[u8]| {
        matches!(
            at,
            [0x0c, 0xb1, 0xba, 0, 0, 0, 0, 0] | [0, 0, 0, 0, 0, 0xba, 0xb1, 0x0c]
        )
    };
    let zfs = (0x20000..start.len())
        .step_by(1024)
        .any(|at| magic(&start[at..at + 8]));
    Ok(zfs.then_some("zfs_member"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_read_is_known_by_its_magic_number() {
        let path = std::env::temp_dir().join(format!("bu-ext2-unread-{}", std::process::id()));
        for (kind, at, bytes) in [
            ("udf", 0x8801, &b"NSR03"[..]),
            ("zfs_member", 0x20c00, b"\x0c\xb1\xba\0\0\0\0\0"),
            ("zfs_member", 0x3fc00, b"\0\0\0\0\0\xba\xb1\x0c"),
            ("reiserfs", 0x10034, b"ReIsEr2Fs"),
            ("BitLocker", 3, b"-FVE-FS-"),
        ] {
            let mut image = vec![0; at + bytes.len() + 100];
            std::fs::write(&path, &image).unwrap();
            assert_eq!(unread(&std::fs::File::open(&path).unwrap()).unwrap(), None);
            image[at..at + bytes.len()].copy_from_slice(bytes);
            std::fs::write(&path, &image).unwrap();
            let found = unread(&std::fs::File::open(&path).unwrap()).unwrap();
            assert_eq!(found, Some(kind));
        }
        std::fs::remove_file(path).unwrap();
    }
}
