//! What a volume without a type still shows: the signature of anything but ext2, ext3, and
//! ext4, whatever else is wrong with it.
use std::{
    fs::File,
    io::{self, Result},
    os::unix::fs::FileExt,
};

/// Signatures at fixed places. `bu_probe`, `bu_ext2::unread`, `bu_magic`, and cfdisk name the
/// descriptions that these come from. The first two also ask that the rest of a header makes
/// sense, which that of a damaged volume need not.
const SIGNS: &[(&str, &[u64], &[u8])] = &[
    ("xfs", &[0], b"XFSB"),
    ("DM_verity_hash", &[0], b"verity\0\0"),
    ("squashfs", &[0], b"sqsh"),
    ("cramfs", &[16], b"Compressed ROMFS"),
    ("romfs", &[0], b"-rom1fs-"),
    ("jffs2", &[0], b"\x85\x19"),
    ("jffs2", &[0], b"\x19\x85"),
    ("ubi", &[0], b"UBI#"),
    ("ubifs", &[0], b"\x31\x18\x10\x06"),
    ("linux_raid_member", &[0, 4096], b"\xfc\x4e\x2b\xa9"),
    ("LVM2_member", &[0, 512, 1024, 1536], b"LABELONE"),
    ("LVM2_member", &[24, 536, 1048, 1560], b"LVM2 001"),
    ("ntfs", &[3], b"NTFS    "),
    ("exfat", &[3], b"EXFAT   "),
    ("vfat", &[54, 82], b"FAT12   "),
    ("vfat", &[54, 82], b"FAT16   "),
    ("vfat", &[54, 82], b"FAT32   "),
    ("hfsplus", &[1024], b"H+"),
    ("hfsplus", &[1024], b"HX"),
    ("f2fs", &[1024], b"\x10\x20\xf5\xf2"),
    ("erofs", &[1024], b"\xe2\xe1\xf5\xe0"),
    ("minix", &[1040], b"\x7f\x13"),
    ("minix", &[1040], b"\x8f\x13"),
    ("minix", &[1040], b"\x68\x24"),
    ("minix", &[1040], b"\x78\x24"),
    ("minix", &[1040], b"\x13\x7f"),
    ("minix", &[1040], b"\x13\x8f"),
    ("swap", &[4086, 8182, 16374, 32758, 65526], b"SWAPSPACE2"),
    ("swap", &[4086, 8182, 16374, 32758, 65526], b"SWAP-SPACE"),
    ("ufs", &[9564], b"\x54\x19\x01\x00"),
    ("ufs", &[9564], b"\x00\x01\x19\x54"),
    ("ufs", &[66908], b"\x19\x01\x54\x19"),
    ("ufs", &[66908], b"\x19\x54\x01\x19"),
    ("iso9660", &[32769, 34817, 36865, 37633], b"CD001"),
    ("iso9660", &[32777], b"CDROM"),
    ("bcachefs", &[0x1018], b"\xc6\x85\x73\xf6\x66\xce\x90\xa9\xd9\x6a\x60\xcf\x80\x3d\xf7\xef"),
    // The btrfs documentation, "On-disk Format": the superblock and its copies.
    ("btrfs", &[0x1_0040, 0x400_0040, 0x40_0000_0040], b"_BHRfS_M"),
];
/// The second header of LUKS2, at one of the powers of two from 16 KiB to 4 MiB.
const LUKS: &[u8] = b"SKUL\xba\xbe";
/// The labels of a disk of PC, SGI, Sun, and an old Mac. The first also ends a boot sector.
const TABLES: &[(u64, &[u8])] = &[
    (510, b"\x55\xaa"),
    (0, b"\x0b\xe5\xa9\x41"),
    (508, b"\xda\xbe"),
    (0, b"ER\x02\0"),
];

/// What there is, in words, or `None` when nothing is known of the volume, or only that it
/// was ext2, ext3, or ext4.
pub fn other(file: &mut File) -> Result<Option<String>> {
    // Those that do not count for `identify` are here too: damaged ones, and several that
    // contradict each other.
    let found = bu_probe::probe(file)?;
    let mut table = found.iter().any(|s| s.partition) || bu_probe::is_divided(file)?;
    for &(at, sign) in TABLES {
        table = table || holds(file, at, sign)?;
    }
    if table {
        return Ok(Some("a partition table or a boot sector".into()));
    }
    let signature = |kind: &str| Ok(Some(format!("a signature of {kind}")));
    let ext = |kind| matches!(kind, "ext2" | "ext3" | "ext4");
    if let Some(s) = found.iter().find(|s| !ext(s.kind)) {
        return signature(s.kind);
    }
    if let Some(kind) = bu_ext2::unread(file, 0)? {
        return signature(kind);
    }
    for &(kind, places, sign) in SIGNS {
        for &at in places {
            if holds(file, at, sign)? {
                return signature(kind);
            }
        }
    }
    for power in 14..=22 {
        if holds(file, 1 << power, LUKS)? {
            return signature("crypto_LUKS");
        }
    }
    // The formats of an array that keep their header at the end, or near it.
    let size = bu_probe::size(file)?;
    if size >= 512 && holds(file, size - 512, b"\xde\x11\xde\x11")? {
        return signature("ddf_raid_member");
    }
    let ends = [
        (size / 512).checked_sub(16).map(|sector| (sector & !7) * 512),
        (size & !0xffff).checked_sub(0x1_0000),
    ];
    for at in ends.into_iter().flatten() {
        if holds(file, at, b"\xfc\x4e\x2b\xa9")? || holds(file, at, b"\xa9\x2b\x4e\xfc")? {
            return signature("linux_raid_member");
        }
    }
    Ok(None)
}

/// Whether these bytes are at this place. After the end there is nothing.
fn holds(file: &File, at: u64, sign: &[u8]) -> Result<bool> {
    let mut bytes = [0; 16];
    let bytes = &mut bytes[..sign.len()];
    match file.read_exact_at(bytes, at) {
        Ok(()) => Ok(bytes == sign),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}
