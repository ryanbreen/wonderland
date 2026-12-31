//! What a device holds that has no ext2, ext3, or ext4, or that one replaces.
use std::{
    fs::File,
    io::{self, Read, Result, Seek, SeekFrom, Write},
    os::unix::{ffi::OsStrExt, fs::FileExt},
};

/// A device from a byte on, read as if it were all of it.
struct Rest<'a> {
    file: &'a File,
    start: u64,
    len: u64,
    at: u64,
}
impl Read for Rest<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let len = self.file.read_at(buffer, self.start + self.at)?;
        self.at += len as u64;
        Ok(len)
    }
}
impl bu_probe::Source for Rest<'_> {
    fn is_partition(&self) -> bool {
        self.file.is_partition()
    }
}
impl Seek for Rest<'_> {
    fn seek(&mut self, to: SeekFrom) -> Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.len.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// Say what the device holds from a byte on, and tell whether it is anything known.
pub fn contents(
    out: &mut impl Write,
    file: &mut File,
    start: usize,
    path: &std::ffi::OsStr,
) -> Result<bool> {
    let start = start as u64;
    let Some(len) = bu_probe::size(file)?.checked_sub(start) else {
        return Ok(false);
    };
    let found = bu_probe::probe(&mut Rest {
        file,
        start,
        len,
        at: 0,
    })?;
    let volume = match found.iter().find(|s| !s.partition) {
        Some(s) => Some((s.kind, s.label.as_slice())),
        None => unread(file, start)?.map(|kind| (kind, &b""[..])),
    };
    let place = match start {
        0 => String::new(),
        start => format!(" at byte {start}"),
    };
    let path = path.as_bytes();
    if let Some((kind, label)) = volume {
        let kind = kind.as_bytes();
        out.write_all(&[path, b" contains a ", kind, b" file system"].concat())?;
        if !label.is_empty() {
            write!(out, " labelled '{}'", crate::spelled(label))?;
        }
        writeln!(out, "{place}")?;
        if start == 0 && matches!(kind, b"ext2" | b"ext3" | b"ext4") {
            // One that is damaged has nothing to say about that.
            if let Ok(history) = crate::history(file) {
                writeln!(out, "\t{history}")?;
            }
        }
    } else if let Some(s) = found.first() {
        let kind = if s.kind == "PMBR" { "gpt" } else { s.kind };
        let what = format!("Found a {kind} partition table in ");
        let line = [what.as_bytes(), path, place.as_bytes(), b"\n"];
        bu_sys::messages().write_all(&line.concat())?;
    }
    Ok(volume.is_some() || !found.is_empty())
}

/// Kinds by their magic numbers alone, although `bu_probe` does not know them or
/// finds that their headers are not whole. It is enough to ask before they are lost.
pub fn unread(file: &File, from: u64) -> Result<Option<&'static str>> {
    // ZFS keeps its uberblocks from 128 KiB up to 256 KiB.
    let mut start = vec![0; 256 << 10];
    let mut length = 0;
    while length < start.len() {
        match file.read_at(&mut start[length..], from + length as u64) {
            Ok(0) => break,
            Ok(n) => length += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let magic = |at: usize, bytes: &[u8]| start[at..].starts_with(bytes);
    let known: [(&str, usize, &[u8]); 11] = [
        // An ext volume whose change by tune2fs -I or resize2fs was cut short. It has no magic
        // number until e2fsck has finished that, and all files are still there.
        ("ext4", 1024 + crate::CUT.0, crate::CUT.1),
        // Apple's Technical Note TN1150, "HFS Plus Volume Format", and its "Apple
        // File System Reference".
        ("hfsplus", 1024, b"H+\0\x04"),
        ("hfsplus", 1024, b"HX\0\x05"),
        ("hfs", 1024, b"BD"),
        ("apfs", 32, b"NXSB"),
        // "JFS Layout", IBM.
        ("jfs", 0x8000, b"JFS1"),
        // Volumes that Debian 13's mkreiserfs, mkfs.nilfs2, make-bcache, and bcachefs wrote.
        ("reiserfs", 0x10034, b"ReIsEr"),
        ("nilfs2", 1030, b"44"),
        (
            "bcache",
            0x1018,
            b"\xc6\x85\x73\xf6\x4e\x1a\x45\xca\x82\x65\xf5\x7f\x48\xba\x6d\x81",
        ),
        (
            "bcachefs",
            0x1018,
            b"\xc6\x85\x73\xf6\x66\xce\x90\xa9\xd9\x6a\x60\xcf\x80\x3d\xf7\xef",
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
            ("ext4", 1024 + 0x2c0, b"WLswitch"),
        ] {
            let mut image = vec![0; at + bytes.len() + 100];
            std::fs::write(&path, &image).unwrap();
            assert_eq!(unread(&File::open(&path).unwrap(), 0).unwrap(), None);
            image[at..at + bytes.len()].copy_from_slice(bytes);
            std::fs::write(&path, &image).unwrap();
            let found = unread(&File::open(&path).unwrap(), 0).unwrap();
            assert_eq!(found, Some(kind));
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn what_starts_at_an_offset_is_found() {
        let path = std::env::temp_dir().join(format!("bu-ext2-offset-{}", std::process::id()));
        let mut image = vec![0; 1 << 20];
        image[(256 << 10) + 1080..][..2].copy_from_slice(&[0x53, 0xef]);
        std::fs::write(&path, &image).unwrap();
        let mut file = File::open(&path).unwrap();
        for (start, line) in [
            (0, ""),
            (256 << 10, "a contains a ext2 file system at byte 262144\n"),
            (2 << 20, ""),
        ] {
            let mut out = Vec::new();
            let known = contents(&mut out, &mut file, start, "a".as_ref()).unwrap();
            assert_eq!(String::from_utf8(out).unwrap(), line);
            assert_eq!(known, !line.is_empty());
        }
        std::fs::remove_file(path).unwrap();
    }
}
